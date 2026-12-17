use super::*;
use crate::artifacts::{ExplanationUsage, RequestUsageRecord, StepUsageMetrics, TranscriptEvent};
use crate::harness_adapters::HarnessStreamEvent;
use crate::log_redaction::redact_secrets;
use crate::user_questions::{self, ExplainIdentity};
use serde_json::json;
use time::OffsetDateTime;

const LIMIT: Duration = Duration::from_secs(120);

pub(super) enum Outcome {
    Text(String),
    Error(&'static str),
    Unavailable,
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub compact: bool,
    pub button: Rect,
    pub body: Rect,
    pub offset: usize,
    pub max: usize,
    running: Option<(Uuid, CancellationToken)>,
    result: Option<Outcome>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.close();
    }
}

impl Panel {
    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(super) fn request_id(&self) -> Uuid {
        self.running.as_ref().unwrap().0
    }

    pub fn close(&mut self) {
        self.open = false;
        self.body = Rect::default();
        if let Some((_, token)) = self.running.take() {
            token.cancel();
        }
    }

    pub fn finish(&mut self, request: Uuid, result: Outcome) {
        if self.running.as_ref().is_some_and(|(id, _)| *id == request) {
            self.running = None;
            self.result = Some(result);
        }
    }

    pub fn loading(&self) -> bool {
        self.open && self.result.is_none()
    }

    pub fn action(&self) -> &'static str {
        if !self.open {
            return "Explain";
        }
        match self.result {
            None => "Cancel",
            Some(Outcome::Text(_)) => "Hide",
            Some(Outcome::Error(_)) => "Retry",
            Some(Outcome::Unavailable) => "Retry with provider defaults",
        }
    }

    pub fn text(&self) -> &str {
        match &self.result {
            None => "Generating explanation…",
            Some(Outcome::Error(e)) => e,
            Some(Outcome::Unavailable) => "The model or effort is unavailable.",
            Some(Outcome::Text(text)) => text,
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        self.offset = self.offset.saturating_add_signed(delta).min(self.max);
    }
}

impl UserQuestionDialog {
    pub(super) fn explain_id(&self) -> Option<Uuid> {
        let identity = self.explain.as_ref()?;
        (!identity.secret
            && matches!(self.presentation, UserQuestionPresentation::Question)
            && matches!(
                self.question_kind,
                Some(
                    HarnessQuestionKind::CodexAppServerUserInput
                        | HarnessQuestionKind::AcpQuestion { .. }
                )
            )
            && (self.key.workflow_task_id().is_none() || identity.origin.is_some()))
        .then_some(identity.id)
    }
}

impl TuiApp {
    pub(super) fn prune_explanations(&mut self) {
        if self.explanations.is_empty() {
            return;
        }
        self.explanations.retain(|id, p| {
            p.button = Rect::default();
            p.body = Rect::default();
            let matches = |e: &ExplainIdentity| e.id == *id;
            let live = self.active_tasks.values().any(|task| {
                task.pending_live_question
                    .as_ref()
                    .and_then(|q| q.explain.as_deref())
                    .is_some_and(matches)
            });
            let chat = self.tabs.iter().any(|tab| {
                let MainTabKind::CodexSession(session) = &tab.kind else {
                    return false;
                };
                session
                    .pending_question
                    .as_ref()
                    .and_then(|q| q.explain.as_deref())
                    .is_some_and(matches)
            });
            live || chat
                || self
                    .dashboard_task_projections
                    .values()
                    .any(|task| task.questions.values().any(|q| q.explain_id() == Some(*id)))
        });
    }

    pub(super) fn explain_action(
        &mut self,
        q: &UserQuestionDialog,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(id) = q.explain_id() else {
            return;
        };
        let panel = self.explanations.entry(id).or_default();
        if panel.open && (panel.running.is_some() || matches!(panel.result, Some(Outcome::Text(_))))
        {
            panel.close();
            return;
        }
        if !panel.open && matches!(panel.result, Some(Outcome::Text(_))) {
            panel.open = true;
            return;
        }
        if !self.ensure_workspace_owner("explain questions") {
            return;
        }
        // A published page can belong to an older turn when the user has scrolled back.
        let at_tail = |history: &&tasks::SemanticTranscriptSource| {
            self.tabs.iter().all(|tab| {
                let owns_history = match q.key {
                    UserQuestionKey::CodexSession { tab_id, .. } => tab.id == tab_id,
                    _ => matches!(&tab.kind, MainTabKind::ActiveTask(run) if run.task_key == q.live_task_key),
                };
                !owns_history || self.transcript_fold_states.get(&tab.id)
                    .is_none_or(|folds| folds.at_tail(&history.page_counts))
            })
        };
        let mut assistant = String::new();
        let mut session = None;
        let chat = match q.key {
            UserQuestionKey::CodexSession { tab_id, .. } => {
                let Some(MainTabKind::CodexSession(tab)) = self.tab_by_id(tab_id).map(|t| &t.kind)
                else {
                    return;
                };
                let Some(opts) = &tab.active_options else {
                    return;
                };
                assistant = recent(
                    tab.history
                        .as_ref()
                        .map(|(_, history)| history)
                        .filter(at_tail),
                    &tab.semantic_transcript,
                    tab.turn_body_bytes,
                    &q.question,
                );
                let mut options = opts.harness_options.clone();
                if tab.harness == InteractiveHarness::Codex {
                    if let Some((_, resolved)) = q.explain.as_ref().and_then(|e| e.origin.as_ref())
                    {
                        options.clone_from(resolved);
                    }
                    options.effort = Some(codex_session::codex_session_effort(opts).to_owned());
                } else if let Some(settings) = &tab.acp_settings {
                    let (model, effort) = settings.current_model_selection();
                    options.model = model.or(options.model);
                    options.effort = effort.or(options.effort);
                }
                session = Some(tab.session_id);
                Some(Source {
                    index: match tab.active_turn_index.or_else(|| {
                        self.interactive_sessions
                            .iter()
                            .find(|s| s.id == tab.session_id)?
                            .turns
                            .iter()
                            .rev()
                            .find(|turn| turn.status.is_running())
                            .map(|turn| turn.index)
                    }) {
                        Some(index) => index,
                        None => return,
                    },
                    cwd: tab.cwd.clone(),
                    harness: tab.harness.harness_kind(),
                    options,
                    mode: format!("{:?}", opts.preset),
                    prompt: opts
                        .display_prompt
                        .clone()
                        .unwrap_or_else(|| opts.prompt.clone()),
                })
            }
            _ => {
                if let Some(active) = q.live_task_key.and_then(|k| self.active_tasks.get(&k))
                    && active.semantic_transcript.accepts_step(&q.step_id)
                {
                    assistant = recent(
                        active.semantic_transcript.history.as_ref().filter(at_tail),
                        active.semantic_transcript.events(),
                        usize::MAX,
                        &q.question,
                    );
                }
                None
            }
        };
        let panel = self.explanations.entry(id).or_default();
        let defaults = panel.open && matches!(panel.result, Some(Outcome::Unavailable));
        let token = CancellationToken::new();
        let request = Uuid::new_v4();
        panel.open = true;
        panel.offset = 0;
        panel.result = None;
        panel.compact = false;
        panel.body = Rect::default();
        panel.running = Some((request, token.clone()));
        let tx = tx.clone();
        let base = self.state_dir.clone();
        let q = q.clone();
        let (updates, receiver) = mpsc::unbounded_channel();
        self.explanation_jobs.push(Job {
            receiver,
            pending: None,
            saving: None,
            retry_at: None,
            session,
            task: q.task_id,
            step: q.step_id.clone(),
        });
        tokio::spawn(async move {
            let cancel = token.clone();
            let job = async move {
                let prepared = tokio::task::spawn_blocking(move || {
                    prepare(&base, q, chat, assistant, defaults, cancel)
                })
                .await??;
                generate(HarnessAdapterMap::real(), prepared, request, updates).await
            };
            bounded(&token, job, |result| {
                let _ = tx.send(TuiMessage::Explanation(id, request, result));
            })
            .await;
        });
    }
}

async fn bounded(
    token: &CancellationToken,
    job: impl Future<Output = Result<String>>,
    publish: impl FnOnce(Outcome),
) {
    if token.is_cancelled() {
        return;
    }
    tokio::pin!(job);
    tokio::select! {
        biased;
        _ = token.cancelled() => {}
        _ = tokio::time::sleep(LIMIT) => {
            token.cancel();
            publish(Outcome::Error("Explanation timed out."));
        }
        result = &mut job => {
            publish(match result {
                Ok(text) => Outcome::Text(text),
                Err(error) => failure(&error),
            });
            return;
        }
    }
    // ACP can spend one second sending cancel and two collecting final usage.
    // Keep polling for accounting only, without delaying the timeout panel.
    let _ = tokio::time::timeout(Duration::from_secs(5), job).await;
}

fn recent(
    history: Option<&tasks::SemanticTranscriptSource>,
    events: &[TranscriptEvent],
    mut bytes: usize,
    question: &str,
) -> String {
    let published = history
        .filter(|source| source.warning.is_none() && !source.continues)
        .map_or(&[][..], |source| source.events.as_slice());
    for event in published.iter().chain(events).rev() {
        let Some(left) = bytes.checked_sub(event.body().len()) else {
            break;
        };
        bytes = left;
        if transcript::native_prompt_text(event).is_some()
            || matches!(event, TranscriptEvent::ToolOutput {method: Some(method), ..}
                if matches!(method.as_str(), transcript::CODEX_SESSION_ANSWER_METHOD | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD | "forgra/steer"))
        {
            break;
        }
        if let TranscriptEvent::Agent { body } = event
            && !body.trim().is_empty()
            && !question.contains(body.trim())
        {
            return body.clone();
        }
    }
    String::new()
}

struct Source {
    index: u32,
    cwd: Utf8PathBuf,
    harness: HarnessKind,
    options: HarnessOptions,
    mode: String,
    prompt: String,
}

fn workflow(
    base: &Utf8Path,
    q: &UserQuestionDialog,
    identity: &ExplainIdentity,
    assistant: &mut String,
) -> Result<Source> {
    let (cwd, options) = identity.origin.clone().context("missing origin")?;
    let store = ArtifactStore::open(base, q.task_id)?;
    let metadata = store.read_metadata()?;
    let step = metadata.step(&q.step_id).context("missing question step")?;
    if let Some(path) = &q.question_path {
        let queued = user_questions::read_queued_user_question(&store, &q.step_id)?;
        anyhow::ensure!(
            step.pending_question.as_ref() == Some(path)
                && queued.task_id == metadata.id
                && queued.step_id == q.step_id
                && queued.question_kind == q.question_kind
                && queued.question == q.question
                && queued.options == q.options
                && queued.explain.as_deref() == Some(identity),
            "question replaced"
        );
    }
    let root = step.worktree.as_deref().context("missing worktree")?;
    let repo = GitRepo::require(&metadata.target)?;
    crate::task_runner::retained_worktree_owner(&metadata, &repo, root)?;
    let expected = root.join(metadata.target.strip_prefix(&repo.root)?);
    anyhow::ensure!(
        cwd == expected
            && cwd.is_dir()
            && cwd
                .canonicalize_utf8()?
                .starts_with(root.canonicalize_utf8()?),
        "invalid task directory"
    );
    if !identity.batch
        && assistant.is_empty()
        && q.question_path.is_some()
        && let Ok(execution) = store.step_execution(&q.step_id, step.attempts)
        && let Ok(read) =
            tasks::read_transcript_aware_tail(&execution.transcript_path(), 64 * 1024, 4096)
        && let tasks::TranscriptAwareContent::Semantic(source) = read.content
        && source.warning.is_none()
    {
        *assistant = recent(None, &source.events, usize::MAX, &q.question);
    }
    Ok(Source {
        index: step.attempts,
        cwd,
        options,
        mode: q.step_id.clone(),
        prompt: metadata.prompt,
        harness: match q.question_kind {
            Some(HarnessQuestionKind::AcpQuestion { .. }) => HarnessKind::Antigravity,
            _ => HarnessKind::Codex,
        },
    })
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Explanation {
    overview: String,
    options: Vec<Choice>,
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Choice {
    label: String,
    explanation: String,
}

fn excerpt(s: &str) -> String {
    redact_secrets(s).chars().take(4000).collect()
}

fn prepare(
    base: &Utf8Path,
    q: UserQuestionDialog,
    chat: Option<Source>,
    mut assistant: String,
    defaults: bool,
    token: CancellationToken,
) -> Result<(HarnessRequest, Vec<String>, u32)> {
    anyhow::ensure!(q.explain_id().is_some(), "question is ineligible");
    let identity = q.explain.as_deref().context("missing identity")?;
    let Source {
        index,
        cwd,
        harness,
        mut options,
        mode,
        prompt,
    } = match chat {
        Some(source) => source,
        None => workflow(base, &q, identity, &mut assistant)?,
    };
    anyhow::ensure!(
        cwd.is_dir() && !token.is_cancelled(),
        "directory unavailable"
    );
    let mut labels = Vec::with_capacity(q.options.len());
    let mut choices = Vec::with_capacity(q.options.len());
    let free_text = matches!(
        q.question_kind,
        Some(HarnessQuestionKind::CodexAppServerUserInput)
    ) && matches!(q.options.as_slice(), [option] if option.recommended
            && option.label == "Answer"
            && option.description == user_questions::USER_QUESTION_NOTES_DESCRIPTION);
    let options_to_explain = if free_text { &[][..] } else { &q.options[..] };
    for (index, option) in options_to_explain.iter().enumerate() {
        let label = redact_secrets(&user_questions::sanitized_user_question_option_label(
            &option.label,
        ));
        let description =
            user_questions::sanitized_user_question_option_description(&option.description);
        let custom = user_questions::is_none_of_the_above_option(option)
            || matches!(q.question_kind, Some(HarnessQuestionKind::AcpQuestion {other_index}) if other_index == index);
        choices.push(json!({
            "custom_answer": custom,
            "label": label,
            "description": redact_secrets(&description),
            "recommended": !custom && user_questions::user_question_option_is_recommended(option),
        }));
        labels.push(label);
    }
    let question = crate::acp::strip_question_request_token(&q.question)
        .split("\nForm validation failed:")
        .next()
        .unwrap_or_default();
    let mut context = json!({
        "mode": mode,
        "question": redact_secrets(question),
        "options": choices,
        "free_text_only": free_text,
        "user_prompt": excerpt(&prompt),
    });
    if !identity.batch
        && !assistant.is_empty()
        && !assistant.contains("Form validation failed:")
        && !question.contains(assistant.trim())
    {
        context["assistant"] = json!(excerpt(crate::acp::strip_question_request_token(
            &assistant
        )));
    }
    let prompt = PromptCatalog::load_from_owner(base)?.render(
        "tui.question.explain",
        None,
        &crate::prompt_catalog::PromptValues::new().with("question_context", context.to_string()),
    )?;
    if defaults {
        options.model = None;
        options.effort = None;
    }
    options.force_codex_read_only_without_full_access();
    options.approval_policy = None;
    let config = crate::harness_config::load_validated_forgra_config(base)?;
    let env =
        crate::project_environment::resolve_project_environment(base, &config.project_environment)
            .environment;
    let owner = if harness == HarnessKind::Codex {
        Some(
            crate::codex_process_pool::CodexProcessPool::new()
                .acquire_owner_with_environment(&cwd, env.clone())?,
        )
    } else {
        None
    };
    let mut workspace = HarnessExecutionWorkspace::new(owner, None, env);
    workspace.catalog_root = Some(base.to_owned());
    workspace.explanation = true;
    workspace.provider_defaults = defaults;
    let mut execution = HarnessExecution::new(
        HarnessExecutionControl::new(token, 1),
        HarnessExecutionOutput::default(),
        workspace,
    );
    execution.idle_recovery.policy.max_recoveries = 0;
    Ok((
        HarnessRequest {
            harness,
            harness_role: None,
            step_id: "tui_question_explain".into(),
            skill: None,
            skill_source: None,
            prompt,
            image_attachments: Vec::new(),
            cwd,
            output_schema: crate::structured_output::normalize_schema(serde_json::to_value(
                schemars::schema_for!(Explanation),
            )?)?,
            output_format: StepArtifactFormat::Json,
            timeout: LIMIT,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options,
            execution,
        },
        labels,
        index,
    ))
}

struct Tracker {
    events: mpsc::UnboundedReceiver<HarnessStreamEvent>,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
    snapshot: ExplanationUsage,
}

impl Tracker {
    fn event(&mut self, event: HarnessStreamEvent) {
        if let HarnessStreamEvent::Usage {
            usage,
            request_usage,
            ..
        } = event
        {
            self.report(usage, request_usage);
        }
    }

    fn report(&mut self, usage: StepUsageMetrics, records: Vec<RequestUsageRecord>) {
        let has_records = records
            .iter()
            .any(|record| !record.usage().is_empty() || record.reported_turn_usd.is_some());
        if has_records {
            self.snapshot.request_usage = records;
        }
        if task_cost::token_usage_present(usage) {
            self.snapshot.usage = usage;
        } else if has_records {
            let mut total = StepUsageMetrics::default();
            for record in &self.snapshot.request_usage {
                total.saturating_add_assign(record.usage());
            }
            self.snapshot.usage = total;
        }
        if task_cost::token_usage_present(self.snapshot.usage)
            || !self.snapshot.request_usage.is_empty()
        {
            self.snapshot.updated_at = OffsetDateTime::now_utc();
            let _ = self.updates.send(self.snapshot.clone());
        }
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.event(event);
        }
    }
}

// A forced drop after the cancellation grace period can leave events queued.
impl Drop for Tracker {
    fn drop(&mut self) {
        self.drain();
    }
}

pub(super) struct Job {
    receiver: mpsc::UnboundedReceiver<ExplanationUsage>,
    pending: Option<ExplanationUsage>,
    saving: Option<tokio::task::JoinHandle<Result<()>>>,
    retry_at: Option<Instant>,
    session: Option<Uuid>,
    task: Uuid,
    step: String,
}

impl Job {
    fn start_save(&mut self, app: &mut TuiApp, snapshot: ExplanationUsage) -> Result<()> {
        let base = app.state_dir.clone();
        let task = self.task;
        let step = self.step.clone();
        let session = if let Some(id) = self.session {
            let record = app
                .interactive_sessions
                .iter_mut()
                .find(|r| r.id == id)
                .context("missing explanation session")?;
            record.publish_explanation(&snapshot)?;
            let ask = record.ask.as_ref().map(|a| a.key);
            if ask.is_some() {
                app.refresh_ask_chart_cache();
            }
            Some((id, ask))
        } else {
            None
        };
        self.saving = Some(tokio::task::spawn_blocking(move || {
            if let Some((id, ask)) = session {
                return interactive_sessions::save_explanation(&base, id, ask, &snapshot);
            }
            ArtifactStore::open(&base, task)?.mutate_current_metadata(|metadata| {
                snapshot.publish(&mut metadata.step_mut(&step)?.explanation_usage);
                Ok(true)
            })?;
            Ok(())
        }));
        Ok(())
    }

    async fn finish_save(&mut self) -> Result<()> {
        if let Some(save) = self.saving.take() {
            save.await??;
            self.pending = None;
        }
        Ok(())
    }

    async fn service(&mut self, app: &mut TuiApp, shutdown: bool) -> Result<bool> {
        // Leave newer cumulative snapshots queued until the previous save finishes.
        let completed = self.saving.is_some();
        if !shutdown && self.saving.as_ref().is_some_and(|save| !save.is_finished()) {
            return Ok(false);
        }
        self.finish_save().await?;
        if shutdown {
            while let Some(snapshot) = self.receiver.recv().await {
                self.pending = Some(snapshot);
            }
        } else {
            while let Ok(snapshot) = self.receiver.try_recv() {
                self.pending = Some(snapshot);
            }
        }
        if let Some(snapshot) = &self.pending
            && (shutdown || self.retry_at.is_none_or(|at| Instant::now() >= at))
        {
            self.start_save(app, snapshot.clone())?;
            if shutdown {
                self.finish_save().await?;
            }
            return Ok(true);
        }
        Ok(completed)
    }
}

impl TuiApp {
    pub(super) async fn service_explanations(&mut self, shutdown: bool) -> bool {
        let mut changed = false;
        for mut job in std::mem::take(&mut self.explanation_jobs) {
            match job.service(self, shutdown).await {
                Ok(update) => changed |= update,
                Err(error) => {
                    changed = true;
                    self.status_message = Some(format!(
                        "Saving explanation usage failed, retrying: {error:#}"
                    ));
                    job.retry_at = Some(Instant::now() + Duration::from_secs(2));
                }
            }
            if job.pending.is_some() || !job.receiver.is_closed() || !job.receiver.is_empty() {
                self.explanation_jobs.push(job);
            }
        }
        changed
    }

    pub(super) async fn drain_explanations(&mut self) -> Result<()> {
        self.explanations.clear();
        self.service_explanations(true).await;
        self.service_explanations(true).await;
        anyhow::ensure!(
            self.explanation_jobs.is_empty(),
            "could not save explanation usage"
        );
        Ok(())
    }
}

async fn generate(
    adapters: HarnessAdapterMap,
    (mut request, labels, origin_index): (HarnessRequest, Vec<String>, u32),
    request_id: Uuid,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
) -> Result<String> {
    let schema = request.output_schema.clone();
    anyhow::ensure!(
        !request.execution.control.cancellation_token.is_cancelled(),
        "cancelled"
    );
    let (sender, events) = mpsc::unbounded_channel();
    request.execution.output.event_sender = Some(sender);
    let started_at = OffsetDateTime::now_utc();
    let mut tracker = Tracker {
        events,
        updates,
        snapshot: ExplanationUsage {
            request_id,
            origin_index,
            started_at,
            updated_at: started_at,
            harness: request.harness,
            provider: None,
            model_requested: true,
            model: request.options.model.clone(),
            service_tier: (request.harness == HarnessKind::Codex)
                .then(|| request.options.codex_speed().requested_label().to_owned()),
            usage: Default::default(),
            request_usage: Vec::new(),
        },
    };
    let execute = adapters.execute(request);
    tokio::pin!(execute);
    let response = loop {
        tokio::select! {
            response = &mut execute => break response,
            Some(event) = tracker.events.recv() => tracker.event(event),
        }
    };
    tracker.drain();
    let response = response?;
    if let Some(actual) = &response.actual_invocation {
        tracker.snapshot.provider.clone_from(&actual.provider);
        if actual.model.is_some() {
            tracker.snapshot.model_requested = false;
            tracker.snapshot.model.clone_from(&actual.model);
        }
        if actual.service_tier.is_some() {
            tracker
                .snapshot
                .service_tier
                .clone_from(&actual.service_tier);
        }
    }
    tracker.report(response.usage, response.request_usage.clone());
    anyhow::ensure!(response.user_question.is_none(), "recursive question");
    let result: Explanation = crate::structured_output::validate_direct_response(
        &response,
        &schema,
        &|output: &Explanation| {
            anyhow::ensure!(
                !output.overview.trim().is_empty()
                    && output.options.len() == labels.len()
                    && output
                        .options
                        .iter()
                        .zip(&labels)
                        .all(|(option, label)| &option.label == label
                            && !option.explanation.trim().is_empty()),
                "incomplete explanation"
            );
            Ok(())
        },
    )?;
    let mut text = result.overview;
    for option in result.options {
        text.push_str(&format!("\n\n{} — {}", option.label, option.explanation));
    }
    Ok(redact_secrets(&text))
}

fn failure(error: &anyhow::Error) -> Outcome {
    let message = format!("{error:#}").to_lowercase();
    if ["model", "effort", "thought_level"]
        .iter()
        .any(|s| message.contains(s))
        && [
            "unsupported",
            "unavailable",
            "not available",
            "not supported",
            "does not offer",
            "does not support",
            "does not exist",
            "unknown",
            "not found",
        ]
        .iter()
        .any(|s| message.contains(s))
    {
        Outcome::Unavailable
    } else {
        Outcome::Error("Could not generate a complete explanation.")
    }
}

#[cfg(test)]
pub(super) fn sample_usage(index: u32, at: OffsetDateTime) -> ExplanationUsage {
    ExplanationUsage {
        request_id: Uuid::new_v4(),
        origin_index: index,
        started_at: at,
        updated_at: at,
        harness: HarnessKind::Codex,
        provider: None,
        model: Some("gpt-6.3-astra".into()),
        model_requested: false,
        service_tier: Some("standard".into()),
        usage: StepUsageMetrics {
            tokens_written: 25_000,
            ..Default::default()
        },
        request_usage: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::{
        ApprovalPolicy, FakeAction, FakeHarnessAdapter, HarnessUserQuestion,
    };

    fn question() -> UserQuestionDialog {
        let mut question = "Which database?\nForm validation failed: supplied-secret".to_owned();
        crate::acp::tag_question_request(&mut question);
        UserQuestionDialog {
            explain: Some(ExplainIdentity::new(true)),
            key: UserQuestionKey::codex_session(1, 1),
            task_id: Uuid::nil(),
            step_id: "plan".into(),
            question_path: None,
            question,
            presentation: UserQuestionPresentation::Question,
            question_kind: Some(HarnessQuestionKind::AcpQuestion { other_index: 1 }),
            options: vec![
                UserQuestionOption {
                    label: "SQL (Recommended)".into(),
                    ..Default::default()
                },
                UserQuestionOption {
                    label: "Other".into(),
                    ..Default::default()
                },
            ],
            live_task_key: None,
            checkpoint_body: None,
        }
    }

    #[test]
    fn explain_identity_is_unique_and_fails_closed() {
        let mut q = question();
        let id = q.explain_id().unwrap();
        q.explain = Some(ExplainIdentity::codex(&json!({"isSecret":true}), true));
        assert_eq!(q.explain_id(), None);
        q.explain = Some(ExplainIdentity::codex(&json!({}), true));
        assert_ne!(q.explain_id(), Some(id));
        for kind in [
            HarnessQuestionKind::AcpPermission,
            HarnessQuestionKind::AcpForm,
            HarnessQuestionKind::CodexAppServerApproval,
        ] {
            q.question_kind = Some(kind);
            assert_eq!(q.explain_id(), None);
        }
        let legacy: HarnessUserQuestion = serde_json::from_value(
            json!({"question":"?","kind":"codex_app_server_user_input","options":[]}),
        )
        .unwrap();
        assert!(legacy.explain.is_none());
        assert_eq!(excerpt(&"界".repeat(4100)).chars().count(), 4000);
    }

    #[test]
    fn explain_codex_free_text_has_no_recommended_choice() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utf8Path::from_path(dir.path()).unwrap();
        for free in [true, false] {
            let mut q = question();
            q.question_kind = Some(HarnessQuestionKind::CodexAppServerUserInput);
            let raw = if free {
                json!({})
            } else {
                json!({"options":[{"label":"Answer"}]})
            };
            q.options = crate::harness_adapters::codex_user_question_options(&raw);
            let source = Source {
                index: 1,
                cwd: base.into(),
                harness: HarnessKind::Codex,
                mode: "chat".into(),
                prompt: "user".into(),
                options: HarnessOptions::default(),
            };
            let (request, labels, _) = prepare(
                base,
                q,
                Some(source),
                String::new(),
                false,
                CancellationToken::new(),
            )
            .unwrap();
            assert_eq!(labels.is_empty(), free);
            assert_eq!(request.prompt.contains(r#""free_text_only":true"#), free);
        }
    }

    #[tokio::test]
    async fn explain_one_attempt_is_isolated_for_both_providers() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utf8Path::from_path(dir.path()).unwrap();
        for harness in [HarnessKind::Codex, HarnessKind::Antigravity] {
            let fake = Arc::new(FakeHarnessAdapter::with_actions([
                ("occupied".into(), vec![FakeAction::wait_until_cancelled()]),
                (
                    "tui_question_explain".into(),
                    vec![
                        FakeAction::json(json!({"overview":"Missing options","options":[]})).with_usage(3, 5),
                        FakeAction::ask_user(HarnessUserQuestion {
                            explain: None,
                            kind: HarnessQuestionKind::AcpPermission,
                            question: "Allow?".into(),
                            options: vec![],
                        }),
                        FakeAction::json(
                            json!({"overview":"Storage","options":[{"label":"SQL","explanation":"Tables"},{"label":"Other","explanation":"Specify another store"}]}),
                        ).with_usage(7, 9),
                    ],
                ),
            ]));
            let mut adapters = HarnessAdapterMap::new();
            adapters.insert(harness, fake.clone());
            let occupied = CancellationToken::new();
            let mut original = None;
            for attempt in 0..3 {
                let q = question();
                let acp_token = q.acp_request_token().unwrap().to_owned();
                let source = Source {
                    index: 1,
                    cwd: base.into(),
                    harness,
                    mode: "Plan".into(),
                    prompt: "user".into(),
                    options: HarnessOptions {
                        model: Some("chosen".into()),
                        effort: Some("high".into()),
                        approval_policy: Some(ApprovalPolicy::FullAccess),
                        ..Default::default()
                    },
                };
                let prepared = prepare(
                    base,
                    q,
                    Some(source),
                    "sibling".into(),
                    attempt == 2,
                    CancellationToken::new(),
                )
                .unwrap();
                let request = &prepared.0;
                assert_eq!(request.execution.workspace.provider_defaults, attempt == 2);
                assert_eq!(request.options.model.is_none(), attempt == 2);
                assert_eq!(request.options.effort.is_none(), attempt == 2);
                assert_eq!(request.permission, PermissionPosture::ReadOnly);
                assert!(!request.options.full_access_requested());
                assert!(!request.execution.workspace.retain_thread);
                assert_eq!(
                    request.execution.workspace.codex_process_owner.is_some(),
                    harness == HarnessKind::Codex
                );
                assert!(request.execution.control.live_answer_receiver.is_none());
                assert!(
                    !request.prompt.contains("sibling")
                        && !request.prompt.contains("supplied-secret")
                        && !request.prompt.contains(&acp_token)
                );
                if attempt == 0 {
                    let mut busy = request.clone();
                    busy.step_id = "occupied".into();
                    busy.execution.control.cancellation_token = occupied.clone();
                    busy.execution.workspace.codex_process_owner = None;
                    let provider = adapters.clone();
                    original = Some(tokio::spawn(async move { provider.execute(busy).await }));
                    while fake.calls().is_empty() {
                        tokio::task::yield_now().await;
                    }
                }
                let (tx, mut rx) = mpsc::unbounded_channel();
                let id = Uuid::new_v4();
                let result = generate(adapters.clone(), prepared, id, tx).await;
                let mut records = Vec::new();
                while let Some(snapshot) = rx.recv().await {
                    assert_eq!(snapshot.request_id, id);
                    assert_eq!(snapshot.harness, harness);
                    if records.is_empty() {
                        assert_eq!(
                            snapshot.usage.tokens_written,
                            if attempt == 0 { 3 } else { 7 }
                        );
                    }
                    snapshot.publish(&mut records);
                }
                if attempt == 1 {
                    assert!(records.is_empty());
                } else {
                    assert_eq!(records.len(), 1);
                    assert_eq!(
                        records[0].usage.tokens_written,
                        if attempt == 0 { 5 } else { 9 }
                    );
                }
                assert!(!original.as_ref().unwrap().is_finished());
                assert_eq!(fake.calls().len(), attempt + 2);
                assert_eq!(result.is_ok(), attempt == 2, "{result:?}");
            }
            occupied.cancel();
            let _ = original.unwrap().await.unwrap();
        }
    }

    #[cfg(feature = "tui-harness-tests")]
    #[test]
    fn explain_workflow_requires_owned_mapped_directory_and_current_question() {
        let (_temp, root) = crate::test_support::temp_git_repo();
        let run = crate::tui::tests::waiting_question_task_with_id(
            &root,
            None,
            "ask",
            "confirm",
            "Choose",
            UserQuestionPresentation::Question,
            time::OffsetDateTime::UNIX_EPOCH,
        );
        let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
        let repo = GitRepo::require(&root).unwrap();
        let worktree = repo.create_worktree(run.metadata.id, "run").unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.step_mut("confirm").unwrap().worktree = Some(worktree.clone());
        store.replace_metadata(&metadata).unwrap();
        let mut stale = metadata.clone();
        let snapshot = sample_usage(1, OffsetDateTime::now_utc());
        let mut app = crate::tui::tests::test_app(root.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (tx, receiver) = mpsc::unbounded_channel();
        app.explanation_jobs.push(Job {
            receiver,
            pending: None,
            saving: None,
            retry_at: None,
            session: None,
            task: run.metadata.id,
            step: "confirm".into(),
        });
        tx.send(snapshot.clone()).unwrap();
        store
            .mutate_current_metadata(|_| {
                assert!(runtime.block_on(app.service_explanations(false)));
                assert!(!runtime.block_on(app.service_explanations(false)));
                Ok(false)
            })
            .unwrap();
        drop(tx);
        runtime.block_on(app.drain_explanations()).unwrap();
        stale.step_mut("confirm").unwrap().usage.tokens_written = 123;
        store
            .write_runtime_metadata_preserving_user_fields(&mut stale)
            .unwrap();
        let mut saved = store.read_metadata().unwrap();
        let step = saved.step_mut("confirm").unwrap();
        step.reset_for_resume();
        assert_eq!(step.usage.tokens_written, 123);
        assert_eq!(step.explanation_usage[0].request_id, snapshot.request_id);
        let path = store.root().join(
            metadata
                .step("confirm")
                .unwrap()
                .pending_question
                .as_ref()
                .unwrap(),
        );
        let mut value: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
        value["question_kind"] = json!(HarnessQuestionKind::CodexAppServerUserInput);
        for cwd in [&worktree, &root] {
            let mut identity = ExplainIdentity::new(false);
            identity.origin = Some((cwd.clone(), Default::default()));
            value["explain"] = json!(identity);
            crate::artifacts::write_json(&path, &value).unwrap();
            let q = TuiApp::prepare_question_dialog(&run, "confirm", None).unwrap();
            let result = workflow(&root, &q, &identity, &mut String::new());
            if cwd == &worktree {
                assert_eq!(result.unwrap().cwd, worktree);
                value["explain"] = json!(ExplainIdentity::new(false));
                crate::artifacts::write_json(&path, &value).unwrap();
                assert!(workflow(&root, &q, &identity, &mut String::new()).is_err());
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[cfg(feature = "tui-harness-tests")]
    #[tokio::test]
    async fn explain_shutdown_retries_pending_snapshots_after_chat_completion() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut app = crate::tui::tests::test_app(root.clone());
        let mut session = InteractiveSessionRecord::new(
            InteractiveHarness::Codex,
            "Chat".into(),
            root.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        let index = session.push_pending_turn(Some("gpt-5.3-codex".into()), None);
        session.mark_turn_running(Some(index), 1);
        let (tx, receiver) = mpsc::unbounded_channel();
        let mut snapshot = sample_usage(index, OffsetDateTime::now_utc());
        tx.send(snapshot.clone()).unwrap();
        app.explanation_jobs.push(Job {
            receiver,
            pending: None,
            saving: None,
            retry_at: None,
            session: Some(session.id),
            task: Uuid::nil(),
            step: String::new(),
        });
        assert!(app.service_explanations(false).await);
        assert!(app.status_message.as_deref().unwrap().contains("retrying"));
        session.update_turn_usage(
            Some(index),
            StepUsageMetrics {
                tokens_written: 51,
                ..Default::default()
            },
            vec![],
        );
        session.mark_terminal(InteractiveSessionStatus::Completed);
        interactive_sessions::save_interactive_session(&root, &session).unwrap();
        let id = session.id;
        app.interactive_sessions.push(session);
        app.explanation_jobs[0].retry_at = None;
        assert!(app.service_explanations(false).await);
        assert!(app.explanation_jobs[0].saving.is_some());
        app.update_interactive_session(id, |record| {
            record.turns[0].usage.tokens_written = 52;
        })
        .unwrap()
        .persistence
        .unwrap();
        snapshot.usage.tokens_written = 77;
        tx.send(snapshot).unwrap();
        drop(tx);
        app.drain_explanations().await.unwrap();
        let saved = interactive_sessions::load_interactive_sessions(&root).unwrap();
        let turn = &saved[0].turns[0];
        assert_eq!(turn.usage.tokens_written, 52);
        assert_eq!(turn.explanation_usage.len(), 1);
        assert_eq!(turn_tokens(turn).tokens_written, 129);
    }

    #[test]
    fn explain_cancel_drains_reported_usage() {
        let (tx, events) = mpsc::unbounded_channel();
        let (updates, mut rx) = mpsc::unbounded_channel();
        let snapshot = sample_usage(1, OffsetDateTime::UNIX_EPOCH);
        tx.send(HarnessStreamEvent::Usage {
            step_id: "explain".into(),
            usage: StepUsageMetrics {
                tokens_written: 12,
                ..Default::default()
            },
            request_usage: vec![],
        })
        .unwrap();
        drop(Tracker {
            events,
            updates,
            snapshot,
        });
        assert_eq!(rx.try_recv().unwrap().usage.tokens_written, 12);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn explain_assistant_stops_at_answers_and_excludes_tools() {
        let mut events = vec![
            TranscriptEvent::agent("previous"),
            transcript::codex_session_answer_marker_event(1, "answer").unwrap(),
            TranscriptEvent::tool_output(None, None, "tool secret"),
        ];
        assert!(recent(None, &events, usize::MAX, "Choose?").is_empty());
        events.push(TranscriptEvent::agent("current"));
        assert_eq!(recent(None, &events, usize::MAX, "Choose?"), "current");
        assert!(recent(None, &events, 1, "Choose?").is_empty());
        let history = tasks::SemanticTranscriptSource::from_replay(events);
        assert_eq!(recent(Some(&history), &[], 7, "Choose?"), "current");
        assert!(recent(Some(&history), &[], 6, "Choose?").is_empty());
        let marker = TranscriptEvent::agent("\n\nChoose?\n\n");
        assert_eq!(
            recent(Some(&history), &[marker], usize::MAX, "Header\nChoose?"),
            "current"
        );
        let answer = transcript::codex_session_answer_marker_event(2, "answer").unwrap();
        assert!(recent(Some(&history), &[answer], usize::MAX, "Choose?").is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn explain_deadline_cancels_pending_work() {
        let token = CancellationToken::new();
        let start = tokio::time::Instant::now();
        let mut published = false;
        bounded(&token, std::future::pending(), |outcome| {
            assert!(matches!(outcome, Outcome::Error(_)));
            assert_eq!(start.elapsed(), LIMIT);
            published = true;
        })
        .await;
        assert!(published && token.is_cancelled());
        bounded(
            &token,
            async { panic!("cancelled generation started") },
            |_| unreachable!(),
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn explain_collects_usage_after_cancel_and_timeout() {
        for timeout in [false, true] {
            let token = CancellationToken::new();
            let (updates, mut rx) = mpsc::unbounded_channel();
            let mut tracker = Tracker {
                events: mpsc::unbounded_channel().1,
                updates,
                snapshot: sample_usage(1, OffsetDateTime::UNIX_EPOCH),
            };
            tracker.snapshot.usage = Default::default();
            let placeholder = RequestUsageRecord {
                incomplete_reasons: vec!["input_tokens_missing".into()],
                ..Default::default()
            };
            tracker.report(Default::default(), vec![placeholder.clone()]);
            assert!(rx.try_recv().is_err());
            let job = async {
                if !timeout {
                    token.cancel();
                }
                token.cancelled().await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                tracker.report(
                    Default::default(),
                    vec![RequestUsageRecord {
                        reported_turn_usd: Some(1.into()),
                        ..placeholder
                    }],
                );
                anyhow::bail!("cancelled")
            };
            let mut published = false;
            bounded(&token, job, |outcome| {
                assert!(matches!(outcome, Outcome::Error("Explanation timed out.")));
                published = true;
            })
            .await;
            assert_eq!(published, timeout);
            assert_eq!(
                rx.try_recv().unwrap().request_usage[0].reported_turn_usd,
                Some(1.into())
            );
        }
    }

    #[test]
    fn explain_cancel_rejects_stale_results() {
        for error in [
            "ACP model does not offer effort",
            "ACP thought_level selection is unavailable",
        ] {
            assert!(matches!(failure(&anyhow!("{error}")), Outcome::Unavailable));
        }
        let token = CancellationToken::new();
        let stale = Uuid::new_v4();
        let mut p = Panel {
            running: Some((stale, token.clone())),
            result: None,
            ..Default::default()
        };
        p.close();
        assert!(token.is_cancelled());
        let fresh = Uuid::new_v4();
        p.open = true;
        p.running = Some((fresh, CancellationToken::new()));
        p.finish(stale, Outcome::Text("old".into()));
        assert_eq!(p.action(), "Cancel");
        p.finish(fresh, failure(&anyhow!("unknown model")));
        assert_eq!(p.action(), "Retry with provider defaults");
    }
}
