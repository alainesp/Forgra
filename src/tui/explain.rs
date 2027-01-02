use super::*;
use crate::artifacts::{
    AuxiliaryTranscript, ExplanationUsage, RequestUsageRecord, StepUsageMetrics, TranscriptEvent,
    TranscriptRequest, TranscriptStatus,
};
use crate::harness_adapters::HarnessStreamEvent;
use crate::log_redaction::redact_secrets;
use crate::user_questions::{self, ExplainIdentity};
use serde_json::json;
use time::OffsetDateTime;

const LIMIT: Duration = Duration::from_secs(120);

pub(super) enum Outcome {
    Text { text: String, cost: String },
    Error(&'static str),
    TimedOut,
    Unavailable,
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub button: Rect,
    pub body: Rect,
    pub offset: usize,
    pub max: usize,
    pub viewport: usize,
    pub(super) anchor: (usize, usize),
    pub(super) cached_width: Option<usize>,
    running: Option<(Uuid, CancellationToken)>,
    result: Option<Outcome>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.close();
    }
}

impl Panel {
    pub fn close(&mut self) {
        self.open = false;
        self.body = Rect::default();
        if let Some((_, token)) = self.running.take() {
            token.cancel();
        }
    }

    pub(super) fn reset_reading(&mut self) {
        self.offset = 0;
        self.max = 0;
        self.viewport = 0;
        self.anchor = (0, 0);
        self.cached_width = None;
    }

    pub fn finish(&mut self, request: Uuid, result: Outcome) {
        if self.running.as_ref().is_some_and(|(id, _)| *id == request) {
            self.running = None;
            self.result = Some(result);
        }
    }

    #[cfg(test)]
    pub(super) fn with_text_for_test(text: &str) -> Self {
        let mut panel = Self::default();
        panel.open = true;
        panel.result = Some(Outcome::Text {
            text: text.to_owned(),
            cost: "$0.01".to_owned(),
        });
        panel
    }

    #[cfg(test)]
    pub(super) fn with_error_for_test(text: &'static str) -> Self {
        let mut panel = Self::default();
        panel.open = true;
        panel.result = Some(Outcome::Error(text));
        panel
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
            Some(Outcome::Text { .. }) => "Hide",
            Some(Outcome::Error(_) | Outcome::TimedOut) => "Retry",
            Some(Outcome::Unavailable) => "Retry with provider defaults",
        }
    }

    pub fn cost(&self) -> Option<&str> {
        match &self.result {
            Some(Outcome::Text { cost, .. }) if self.open => Some(cost),
            _ => None,
        }
    }

    pub fn text(&self) -> &str {
        match &self.result {
            None => "Generating explanation…",
            Some(Outcome::Error(e)) => e,
            Some(Outcome::TimedOut) => "Explanation timed out.",
            Some(Outcome::Unavailable) => "The model or effort is unavailable.",
            Some(Outcome::Text { text, .. }) => text,
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        let offset = self.offset.saturating_add_signed(delta).min(self.max);
        if offset == self.offset {
            // A clamp while the whole explanation fits or the view is at an
            // edge must not replace the saved passage with the visible top.
            return;
        }
        self.offset = offset;
        self.sync_anchor();
    }

    pub fn scroll_page(&mut self, direction: isize) {
        let page = self.viewport.max(1) as isize;
        self.scroll(direction.signum() * page);
    }

    pub(super) fn apply_viewport(
        &mut self,
        rows: &[PanelWrappedRow],
        viewport: usize,
        width: usize,
    ) {
        let max = rows.len().saturating_sub(viewport);
        let anchor_row = panel_row_for_anchor(rows, self.anchor);
        self.offset = anchor_row.min(max);
        // Keep the original passage when it is merely clamped into viewport range;
        // a later resize can then return it to the top.
        if self.offset == anchor_row
            && let Some(row) = rows.get(self.offset)
        {
            self.anchor = row.anchor;
        }
        self.max = max;
        self.viewport = viewport;
        self.cached_width = Some(width);
    }

    fn sync_anchor(&mut self) {
        let Some(width) = self.cached_width else {
            if self.offset == 0 {
                self.anchor = (0, 0);
            }
            return;
        };
        let rows = wrap_panel_text(self.text(), width);
        if let Some(row) = rows.get(self.offset) {
            self.anchor = row.anchor;
        } else if self.offset == 0 {
            self.anchor = (0, 0);
        }
    }
}

pub(super) struct PanelWrappedRow {
    pub text: String,
    pub anchor: (usize, usize),
}

pub(super) fn wrap_panel_text(text: &str, width: usize) -> Vec<PanelWrappedRow> {
    let mut rows = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        let graphemes = question_wrap_graphemes(line);
        dialog_wrap_line(line, &graphemes, width, |start, row| {
            rows.push(PanelWrappedRow {
                text: row,
                anchor: (line_index, start),
            });
        });
    }
    if rows.is_empty() {
        rows.push(PanelWrappedRow {
            text: String::new(),
            anchor: (0, 0),
        });
    }
    rows
}

pub(super) fn panel_row_for_anchor(rows: &[PanelWrappedRow], anchor: (usize, usize)) -> usize {
    if rows.is_empty() {
        return 0;
    }
    let (line, character) = anchor;
    let mut last_same_line = None;
    for (index, row) in rows.iter().enumerate() {
        if row.anchor.0 > line {
            return last_same_line.unwrap_or(index);
        }
        if row.anchor.0 == line {
            last_same_line = Some(index);
            if row.anchor.1 > character {
                return if index > 0 && rows[index - 1].anchor.0 == line {
                    index - 1
                } else {
                    index
                };
            }
        }
    }
    last_same_line.unwrap_or(rows.len() - 1)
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
                        | HarnessQuestionKind::AcpOpenCodeQuestion { .. }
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
        let cached = matches!(panel.result, Some(Outcome::Text { .. }));
        if panel.open && (panel.running.is_some() || cached) {
            panel.close();
            return;
        }
        if !panel.open && cached {
            panel.open = true;
            return;
        }
        if !self.ensure_workspace_owner("explain questions") {
            return;
        }
        // A published page can belong to an older turn when the user has scrolled back.
        let at_tail = |history: &&tasks::SemanticTranscriptSource| {
            if history.window.as_ref().is_some_and(|w| w.next.is_some()) {
                return false;
            }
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
                    config_root: self.state_dir.clone(),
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
        panel.reset_reading();
        panel.result = None;
        panel.body = Rect::default();
        panel.running = Some((request, token.clone()));
        let tx = tx.clone();
        let base = self.state_dir.clone();
        let q = q.clone();
        let (updates, receiver) = mpsc::unbounded_channel();
        let (activity, mut events) = mpsc::unbounded_channel();
        let notify = tx.clone();
        let writer = tokio::task::spawn_blocking(move || {
            record_activity(
                || events.blocking_recv(),
                || {
                    let _ = notify.send(TuiMessage::ExplanationTranscript);
                },
            )
        });
        self.explanation_jobs.push(Job {
            receiver,
            writer: Some(writer),
            pending: None,
            saving: None,
            retry_at: None,
            session,
            task: q.task_id,
            step: q.step_id.clone(),
        });
        tokio::spawn(async move {
            let cancel = token.clone();
            let stream = activity.clone();
            let job = async move {
                let events = chat.is_none().then(|| stream.clone());
                let prepared = tokio::task::spawn_blocking(move || {
                    let workflow = chat.is_none();
                    let prepared = prepare(&base, q.clone(), chat, assistant, defaults, cancel)?;
                    if workflow {
                        let mut question = redact_secrets(question_text(&q.question));
                        for (label, option) in prepared.1.iter().zip(&q.options) {
                            question.push_str(&format!(
                                "\n- {label}: {}",
                                redact_secrets(
                                    &user_questions::sanitized_user_question_option_description(
                                        &option.description
                                    )
                                )
                            ));
                        }
                        let recording = ArtifactStore::open(&base, q.task_id)
                            .and_then(|store| {
                                Recording::start(store, &q.step_id, prepared.2, request, question)
                            })
                            .inspect_err(|error| {
                                let _ = stream.send(Activity::StartFailed(format!("{error:#}")));
                            })?;
                        let _ = stream.send(Activity::Start(Box::new(recording)));
                    }
                    Ok::<_, anyhow::Error>(prepared)
                })
                .await??;
                generate(
                    HarnessAdapterMap::real(),
                    prepared,
                    request,
                    updates,
                    events,
                )
                .await
            };
            let mut outcome = (TranscriptStatus::Cancelled, None);
            bounded(&token, job, |result| {
                outcome = match &result {
                    Outcome::Text { text, .. } => (TranscriptStatus::Completed, Some(text.clone())),
                    Outcome::TimedOut => (TranscriptStatus::TimedOut, None),
                    _ => (TranscriptStatus::Failed, None),
                };
                let _ = tx.send(TuiMessage::Explanation(id, request, result));
            })
            .await;
            let _ = activity.send(Activity::Finish(outcome.0, outcome.1));
        });
    }
}

async fn bounded(
    token: &CancellationToken,
    job: impl Future<Output = Result<Outcome>>,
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
            publish(Outcome::TimedOut);
        }
        result = &mut job => {
            publish(match result {
                Ok(outcome) => outcome,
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
        if matches!(event, TranscriptEvent::ToolCall { method, status: Some(status), .. } if method == crate::user_questions::EXCHANGE && status == "answered")
            || transcript::native_prompt_text(event).is_some()
            || matches!(event, TranscriptEvent::ToolOutput {method: Some(method), ..}
                if matches!(method.as_str(), transcript::CODEX_SESSION_ANSWER_METHOD | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD | "forgra/steer"))
            || transcript::is_muse_steered_prompt_event(event)
            || transcript::is_opencode_injected_background_event(event)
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
    config_root: Utf8PathBuf,
    mode: String,
    prompt: String,
}

fn workflow(
    base: &Utf8Path,
    q: &UserQuestionDialog,
    identity: &ExplainIdentity,
    assistant: &mut String,
) -> Result<Source> {
    let (cwd, _) = identity.origin.clone().context("missing origin")?;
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
        && let Some(destination) = question_execution(&metadata, &q.step_id, step.attempts)
        && let Ok(execution) = store.step_execution(&destination.step_id, destination.attempt)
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
        config_root: repo.root,
        mode: q.step_id.clone(),
        prompt: metadata.prompt,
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

pub(super) fn question_text(question: &str) -> &str {
    crate::acp::strip_question_request_token(question)
        .split("\nForm validation failed:")
        .next()
        .unwrap_or_default()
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
        config_root,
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
    let free_text = is_text_only_question(&q);
    let options_to_explain = if free_text { &[][..] } else { &q.options[..] };
    for (index, option) in options_to_explain.iter().enumerate() {
        let label = redact_secrets(&user_questions::sanitized_user_question_option_label(
            &option.label,
        ));
        let description =
            user_questions::sanitized_user_question_option_description(&option.description);
        let custom = if q.question_kind.is_some_and(HarnessQuestionKind::is_acp) {
            q.question_kind
                .and_then(HarnessQuestionKind::other_option_index)
                == Some(index)
        } else {
            user_questions::is_none_of_the_above_option(option)
        };
        choices.push(json!({
            "custom_answer": custom,
            "label": label,
            "description": redact_secrets(&description),
            "recommended": !custom && user_questions::user_question_option_is_recommended(option),
        }));
        labels.push(label);
    }
    let question = question_text(&q.question);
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
    let config = crate::runtime_config::load_validated_forgra_config(&config_root)?;
    let (catalog, _) = crate::harness_catalog::load_tui_model_catalog(&config_root);
    let profile = effective_profile_for_role(&config, &catalog, HarnessRole::Explain);
    let harness = profile.harness;
    let mut options = profile.harness_options();
    if defaults {
        options.model = None;
        options.effort = None;
    }
    options.force_codex_read_only_without_full_access();
    options.approval_policy = None;
    let env =
        crate::project_environment::resolve_project_environment(&cwd, &config.project_environment)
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
    workspace.catalog_root = Some(config_root);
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
            harness_role: Some(HarnessRole::Explain),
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

enum Activity {
    Start(Box<Recording>),
    StartFailed(String),
    Event(TranscriptEvent),
    Finish(TranscriptStatus, Option<String>),
}

struct Recording {
    store: ArtifactStore,
    execution: crate::artifacts::StepExecutionRecord,
    request: TranscriptRequest,
}

fn question_execution<'a>(
    metadata: &'a crate::artifacts::TaskMetadata,
    step: &str,
    attempt: u32,
) -> Option<&'a crate::artifacts::StepExecutionRecord> {
    let owner = metadata.step_execution(step, attempt)?;
    let invocation = metadata.step(step)?.latest_harness_invocation.as_ref();
    Some(match invocation.filter(|i| i.attempt == attempt) {
        Some(i) => metadata.transcript_destination(owner, i.invocation_index, i.role, i.started_at),
        None => owner,
    })
}

impl Recording {
    fn start(
        store: ArtifactStore,
        step: &str,
        attempt: u32,
        request_id: Uuid,
        question: String,
    ) -> Result<Self> {
        let mut recording = None;
        store.mutate_current_metadata(|metadata| {
            let sequence = question_execution(metadata, step, attempt)
                .context("missing question execution")?
                .sequence;
            let execution = metadata
                .step_executions
                .iter_mut()
                .find(|e| e.sequence == sequence)
                .context("missing question execution")?;
            let mut number = execution
                .transcripts
                .iter()
                .filter_map(|t| match t.request {
                    TranscriptRequest::Explain { number, .. } => Some(number),
                    _ => None,
                })
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .context("too many explanations")?;
            // An interrupted metadata commit can leave an unreferenced file.
            while store
                .root()
                .join(&execution.execution_dir)
                .join(TranscriptRequest::Explain { number, request_id }.filename())
                .try_exists()?
            {
                number = number.checked_add(1).context("too many explanations")?;
            }
            let request = TranscriptRequest::Explain { number, request_id };
            store.append_auxiliary_event(
                execution,
                request,
                &TranscriptEvent::agent(format!("{question}\n")),
            )?;
            execution.transcripts.push(AuxiliaryTranscript {
                request,
                status: TranscriptStatus::Running,
            });
            recording = Some((execution.clone(), request));
            Ok(true)
        })?;
        let (execution, request) = recording.context("missing explanation")?;
        Ok(Self {
            store,
            execution,
            request,
        })
    }
}

fn record_activity(mut next: impl FnMut() -> Option<Activity>, notify: impl Fn()) -> Result<()> {
    let mut recording = None;
    let mut capture = crate::artifacts::TranscriptStreamCapture::default();
    let mut outcome = (TranscriptStatus::Interrupted, None);
    let mut saved = Ok(());
    while let Some(activity) = next() {
        match activity {
            Activity::StartFailed(error) => anyhow::bail!("starting transcript: {error}"),
            Activity::Start(start) => {
                recording = Some(*start);
                notify();
            }
            Activity::Event(event) => {
                if let Some(Recording {
                    store,
                    execution,
                    request,
                }) = &recording
                {
                    // Keep the first failure, but still process later activity and the outcome.
                    saved =
                        saved.and(capture.auxiliary_activity(store, execution, *request, event));
                }
            }
            Activity::Finish(status, result) => outcome = (status, result),
        }
    }
    let Some(Recording {
        store,
        execution,
        request,
    }) = recording
    else {
        return Ok(());
    };
    saved = saved.and(capture.flush_auxiliary(&store, &execution, request));
    let (status, result) = outcome;
    let text =
        result.unwrap_or_else(|| format!("Explanation {}.", status.notice().unwrap_or("failed")));
    let terminal = store.append_auxiliary_event(
        &execution,
        request,
        &TranscriptEvent::agent(format!("\n{text}\n")),
    );
    store.mutate_current_metadata(|metadata| {
        let record = metadata
            .step_executions
            .iter_mut()
            .find(|e| e.sequence == execution.sequence)
            .and_then(|e| e.transcripts.iter_mut().find(|t| t.request == request))
            .context("missing explanation transcript")?;
        record.status = status;
        Ok(true)
    })?;
    notify();
    saved.and(terminal)
}

struct Tracker {
    activity: Option<mpsc::UnboundedSender<Activity>>,
    events: mpsc::UnboundedReceiver<HarnessStreamEvent>,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
    snapshot: ExplanationUsage,
}

impl Tracker {
    fn event(&mut self, event: HarnessStreamEvent) {
        match (event, &self.activity) {
            (HarnessStreamEvent::Selection { evidence, .. }, Some(_)) => {
                self.snapshot.evidence = Some(evidence);
                self.publish_usage();
            }
            (
                HarnessStreamEvent::Usage {
                    usage,
                    request_usage,
                    ..
                },
                _,
            ) => {
                self.report(usage, request_usage);
            }
            (HarnessStreamEvent::SemanticTranscript { event, .. }, Some(activity)) => {
                let _ = activity.send(Activity::Event(event));
            }
            _ => {}
        }
    }

    fn report(&mut self, usage: StepUsageMetrics, records: Vec<RequestUsageRecord>) {
        let has_records = records.iter().any(|record| {
            !record.usage().is_empty()
                || record.reported_turn_usd.is_some()
                || record.reported_turn_usd_partial.is_some()
        });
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
        self.publish_usage();
    }

    fn publish_usage(&mut self) {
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
    writer: Option<tokio::task::JoinHandle<Result<()>>>,
    pending: Option<ExplanationUsage>,
    saving: Option<tokio::task::JoinHandle<Result<()>>>,
    retry_at: Option<Instant>,
    session: Option<Uuid>,
    task: Uuid,
    step: String,
}

impl Job {
    async fn finish_recording(&mut self) -> Result<()> {
        if let Some(writer) = self.writer.take() {
            writer
                .await
                .context("joining explanation transcript writer")?
                .context("saving explanation transcript")?;
        }
        Ok(())
    }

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
            let session = record.id;
            app.invalidate_session_usage(session);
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
            if job
                .writer
                .as_ref()
                .is_some_and(|writer| writer.is_finished())
                && let Err(error) = job.finish_recording().await
            {
                self.error_message = Some(format!("{error:#}"));
                changed = true;
            }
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
            if job.writer.is_some()
                || job.pending.is_some()
                || !job.receiver.is_closed()
                || !job.receiver.is_empty()
            {
                self.explanation_jobs.push(job);
            }
        }
        changed
    }

    pub(super) async fn drain_explanations(&mut self) -> Result<()> {
        self.explanations.clear();
        let mut recorded = Ok(());
        for job in &mut self.explanation_jobs {
            recorded = recorded.and(job.finish_recording().await);
        }
        self.service_explanations(true).await;
        self.service_explanations(true).await;
        anyhow::ensure!(
            self.explanation_jobs.is_empty(),
            "could not save explanation usage"
        );
        recorded
    }
}

async fn generate(
    adapters: HarnessAdapterMap,
    (mut request, labels, origin_index): (HarnessRequest, Vec<String>, u32),
    request_id: Uuid,
    updates: mpsc::UnboundedSender<ExplanationUsage>,
    activity: Option<mpsc::UnboundedSender<Activity>>,
) -> Result<Outcome> {
    let schema = request.output_schema.clone();
    anyhow::ensure!(
        !request.execution.control.cancellation_token.is_cancelled(),
        "cancelled"
    );
    let (sender, events) = mpsc::unbounded_channel();
    request.execution.output.event_sender = Some(sender);
    let started_at = OffsetDateTime::now_utc();
    let mut tracker = Tracker {
        activity,
        events,
        updates,
        snapshot: ExplanationUsage {
            request_id,
            evidence: None,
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
    let cost = task_cost::explanation_cost(&tracker.snapshot, task_cost::PricingPeriod::current())
        .and_then(|cost| cost.text())
        .unwrap_or_else(|| "$--".into());
    Ok(Outcome::Text {
        text: redact_secrets(&text),
        cost,
    })
}

fn failure(error: &anyhow::Error) -> Outcome {
    let message = format!("{error:#}").to_lowercase();
    if message.contains("timed out") || message.contains("timeout") {
        return Outcome::TimedOut;
    }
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
        evidence: None,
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
    use crate::harness_adapters::HarnessUserQuestion;

    fn question() -> UserQuestionDialog {
        let mut question = "Which database?\nForm validation failed: supplied-secret".to_owned();
        crate::acp::tag_question_request(&mut question);
        UserQuestionDialog {
            failed_git: false,
            failed_plan: false,
            finish_without_patch: false,
            explain: Some(ExplainIdentity::new(true)),
            key: UserQuestionKey::codex_session(1, 1),
            task_id: Uuid::nil(),
            step_id: "plan".into(),
            question_path: None,
            question,
            presentation: UserQuestionPresentation::Question,
            question_kind: Some(HarnessQuestionKind::AcpQuestion {
                other_index: Some(1),
                multi: false,
            }),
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
            ui_preview_summary: None,
            restored_indices: Vec::new(),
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
            HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(0),
                multi: false,
            },
            HarnessQuestionKind::CodexAppServerApproval,
        ] {
            q.question_kind = Some(kind);
            assert_eq!(q.explain_id(), None);
        }
        q.question_kind = Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        });
        assert!(q.explain_id().is_some());
        let legacy: HarnessUserQuestion = serde_json::from_value(
            json!({"question":"?","kind":"codex_app_server_user_input","options":[]}),
        )
        .unwrap();
        assert!(legacy.explain.is_none());
        assert_eq!(excerpt(&"界".repeat(4100)).chars().count(), 4000);
    }

    #[test]
    fn explain_codex_free_text_has_no_recommended_choice() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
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
                config_root: base.into(),
                mode: "chat".into(),
                prompt: "user".into(),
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

    fn start_test_recording(root: &Utf8Path) -> (Recording, Utf8PathBuf) {
        use crate::artifacts::StepTaskMetadata;
        use crate::workflows::types::GateResult;

        let mut task = TaskMetadata::new("plan", root.to_owned(), None, TaskKind::Workflow, 1);
        let step = Step::ask_user::<GateResult>("plan", "Question", vec![]).unwrap();
        task.steps.push(StepTaskMetadata::pending(&step));
        task.record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        let store = ArtifactStore::create(root, &task).unwrap();
        let recording =
            Recording::start(store, "plan", 1, Uuid::new_v4(), "Question".into()).unwrap();
        let path = recording
            .store
            .root()
            .join(&recording.execution.execution_dir)
            .join(recording.request.filename());
        (recording, path)
    }

    #[test]
    fn explain_records_later_activity_and_outcome_after_a_write_error() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (recording, path) = start_test_recording(&root);
        let store = recording.store.clone();
        let original = std::fs::read(&path).unwrap();
        let mut events = [
            Activity::Start(Box::new(recording)),
            Activity::Event(TranscriptEvent::agent("first\n")),
            Activity::Event(TranscriptEvent::agent("recovered\n")),
            Activity::Finish(TranscriptStatus::Completed, Some("Answer".into())),
        ]
        .into_iter()
        .enumerate();
        let error = record_activity(
            || {
                let (index, event) = events.next()?;
                match index {
                    1 => std::fs::write(&path, "<!-- forgra:transcript-v2 00 -->").unwrap(),
                    2 => std::fs::write(&path, &original).unwrap(),
                    _ => {}
                }
                Some(event)
            },
            || {},
        )
        .unwrap_err();
        assert!(error.is::<crate::artifacts::UnsupportedRecord>());
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains("recovered"));
        assert_eq!(saved.matches("Answer").count(), 1);
        assert_eq!(
            store.read_metadata().unwrap().step_executions[0].transcripts[0].status,
            TranscriptStatus::Completed
        );
    }

    #[test]
    fn explain_cancel_drains_reported_usage() {
        let (tx, events) = mpsc::unbounded_channel();
        let (updates, mut rx) = mpsc::unbounded_channel();
        let mut snapshot = sample_usage(1, OffsetDateTime::UNIX_EPOCH);
        snapshot.usage = Default::default();
        tx.send(HarnessStreamEvent::Selection {
            step_id: "explain".into(),
            evidence: Box::new(crate::artifacts::SelectionEvidence {
                model: Some("confirmed".into()),
                ..Default::default()
            }),
        })
        .unwrap();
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
            activity: Some(mpsc::unbounded_channel().0),
            events,
            updates,
            snapshot,
        });
        let saved = rx.try_recv().unwrap();
        assert_eq!(saved.evidence.unwrap().model.as_deref(), Some("confirmed"));
        assert_eq!(saved.usage.tokens_written, 12);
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
        let muse_steer = TranscriptEvent::tool_output(
            Some(codex_session::MUSE_STEERED_PROMPT_METHOD.into()),
            None,
            "redirect",
        );
        assert!(recent(Some(&history), &[muse_steer], usize::MAX, "Choose?").is_empty());
        let opencode_injected = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some(crate::acp::chat_host::OPENCODE_BACKGROUND_INJECTED_NAME.into()),
            "redirect",
        );
        assert!(recent(Some(&history), &[opencode_injected], usize::MAX, "Choose?").is_empty());
        let legacy_injected = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some("Background".into()),
            "You (injected): redirect",
        );
        assert!(recent(Some(&history), &[legacy_injected], usize::MAX, "Choose?").is_empty());
        let opencode_notice = TranscriptEvent::tool_output(
            Some("opencode/background".into()),
            Some("Background".into()),
            "background notice",
        );
        assert_eq!(
            recent(Some(&history), &[opencode_notice], usize::MAX, "Choose?"),
            "current"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn explain_deadline_cancels_pending_work() {
        let token = CancellationToken::new();
        let start = tokio::time::Instant::now();
        let mut published = false;
        bounded(&token, std::future::pending(), |outcome| {
            assert!(matches!(outcome, Outcome::TimedOut));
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
                activity: None,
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
                assert!(matches!(outcome, Outcome::TimedOut));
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
    fn explain_recognizes_provider_timeouts_before_the_outer_deadline() {
        for message in [
            "Codex app-server turn timed out after 5s",
            "Antigravity ACP step timed out",
            "provider timeout",
        ] {
            let error = anyhow!("{message}").context("request failed");
            assert!(matches!(failure(&error), Outcome::TimedOut));
        }
        assert!(matches!(
            failure(&anyhow!("invalid response")),
            Outcome::Error(_)
        ));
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
        let mut p = Panel::default();
        p.running = Some((stale, token.clone()));
        p.close();
        assert!(token.is_cancelled());
        let fresh = Uuid::new_v4();
        p.open = true;
        p.running = Some((fresh, CancellationToken::new()));
        p.finish(
            stale,
            Outcome::Text {
                text: "old".into(),
                cost: "$1.00".into(),
            },
        );
        assert_eq!(p.cost(), None);
        assert_eq!(p.action(), "Cancel");
        p.finish(fresh, failure(&anyhow!("unknown model")));
        assert_eq!(p.action(), "Retry with provider defaults");
    }
}
