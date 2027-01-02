use super::idle::Idle;
use std::collections::VecDeque;

use super::super::common::{
    append_harness_stderr_note, harness_idle_recovery_continuation, harness_idle_recovery_note,
    harness_idle_recovery_prompt, harness_idle_stall_error,
};
use super::super::deps::*;
use super::super::*;
use super::messages::{
    CodexFinalMessageTracker, append_stderr, drain_codex_app_server_raw_jsonl,
    emit_semantic_transcript_event, ends_rate_limit_wait, ensure_turn_succeeded,
    handle_codex_notification, is_rate_limit_retry, reject_stale_codex_notification,
};
use super::params::prompt_for_codex_app_server_log;
use super::requests::{
    CodexServerRequestOutcome, answer_async_questions, codex_batch_all_auto_answerable,
    handle_codex_server_request, record_denial,
};
use super::usage::{CodexUsageTracker, emit_usage_snapshot};
use super::{codex_thread_start_params, codex_turn_input, codex_turn_start_params};
use crate::agent_progress::Update;
use crate::artifacts::{HarnessInvocationActual, RequestUsageRecord, StepUsageMetrics};
use crate::codex_app_server::effort::{self, Evidence};
use crate::codex_app_server::{
    CodexAppServerInterleavedError, CodexAppServerMessage, PendingThreadRead,
};
use crate::codex_process_pool::{
    CodexPooledClient, CodexProcessInfo, CodexProcessPool, codex_process_log_line,
};
use crate::codex_semantic::{
    CodexContextCompactionTracker, codex_request_transcript_event, codex_tool_output_event,
};
use crate::harness_output::{BoundedTextTail, format_harness_error_tail};

const CODEX_APP_SERVER_METHOD_TIMEOUT: Duration = Duration::from_secs(20);

pub(super) struct CodexAppServerTurnResult {
    pub(super) outcome: CodexTurnOutcome,
    pub(super) actual_invocation: Option<HarnessInvocationActual>,
    pub(super) usage: StepUsageMetrics,
    pub(super) request_usage: Vec<RequestUsageRecord>,
}

pub(super) enum CodexTurnOutcome {
    Completed(String),
    UserQuestion(HarnessQuestionBatch),
    RestartAppServer,
}

async fn report_effort_warning(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    note: String,
) -> Result<()> {
    if request.execution.workspace.explanation {
        return Err(crate::harness_adapters::EffortUnavailableError::new(
            request.harness,
            request.options.model.clone(),
            request.options.effort.clone().unwrap_or_default(),
            "requested effort unavailable",
        )
        .into());
    }
    emit_semantic_transcript_event(request, codex_tool_output_event("warning", "codex", &note));
    if let Some(sender) = &request.execution.output.effort_warnings {
        let _ = sender.send(note.trim().to_owned());
    }
    append_stderr(request, stderr, &note).await
}

fn emit_selection(request: &HarnessRequest, actual: &HarnessInvocationActual, evidence: &Evidence) {
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Selection {
            step_id: request.step_id.clone(),
            evidence: Box::new(crate::artifacts::SelectionEvidence {
                provider: Some(crate::workflows::types::HarnessKind::Codex),
                turn: actual.turn_id.clone(),
                thread_default: evidence.thread_default.clone(),
                backend: evidence.backend(),
                model: evidence.confirmed_model(),
                effort: evidence.effective(),
                ..Default::default()
            }),
        });
    }
}

fn emit_progress(request: &HarnessRequest, update: Update) {
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Progress {
            step_id: request.step_id.clone(),
            update,
        });
    }
}

pub(super) async fn run_codex_app_server_turn(
    request: &mut HarnessRequest,
    original_prompt: &mut String,
    stdout: &mut BoundedTextTail,
    stderr: &mut BoundedTextTail,
    idle_recoveries: &mut u32,
    deadline: Option<tokio::time::Instant>,
    retained_usage: (StepUsageMetrics, Vec<RequestUsageRecord>),
) -> Result<CodexAppServerTurnResult> {
    emit_progress(request, Update::Reset);
    let CodexStartedTurn {
        mut client,
        thread_id,
        mut turn_id,
        mut actual_invocation,
        progress_model,
        mut evidence,
    } = start_codex_app_server_turn(request, stderr).await?;
    let mut final_message = CodexFinalMessageTracker::default();
    final_message
        .messages
        .direct
        .bind(&thread_id, &turn_id, client.codex_home.clone());
    let mut usage_tracker = CodexUsageTracker::continuing(retained_usage.0, retained_usage.1);
    usage_tracker.set_context(
        actual_invocation.model.as_deref(),
        actual_invocation.service_tier.as_deref(),
        request.options.model.as_deref(),
        Some(request.options.codex_speed().requested_label()),
        actual_invocation.provider.as_deref(),
        Some("openai"),
    );
    let mut compaction_notice_tracker = CodexContextCompactionTracker::default();
    let wait_result = {
        let mut runtime = CodexTurnRuntime {
            client: &mut client,
            request,
            original_prompt,
            thread_id: &thread_id,
            turn_id: &mut turn_id,
            actual_invocation: &mut actual_invocation,
            progress_model,
            evidence: &mut evidence,
            stdout,
            stderr,
            final_message: &mut final_message,
            usage_tracker: &mut usage_tracker,
            compaction_notice_tracker: &mut compaction_notice_tracker,
            idle_recoveries,
            deadline,
            idle: Idle::new(),
            heartbeat: None,
            obsolete_read: false,
            rate_limited: false,
            pending_read: None,
            pending_messages: VecDeque::new(),
            reviews: Default::default(),
            questions: CodexAsyncQuestions::default(),
            question_interrupt: None,
        };
        let result = wait_for_codex_turn(&mut runtime).await;
        // Also cover transport failures and early exits, before unsubscribe can block.
        runtime.set_rate_limit(None);
        result
    };

    let _ = client
        .thread_unsubscribe(&thread_id, Duration::from_secs(2))
        .await;
    drain_codex_app_server_raw_jsonl(
        request,
        stderr,
        &thread_id,
        turn_id.as_str(),
        client.take_raw_jsonl().await.unwrap_or_default(),
    )
    .await?;
    let app_stderr = client.take_stderr().await.unwrap_or_default();
    if !app_stderr.is_empty() {
        let app_stderr = app_stderr.to_log_text();
        append_stderr(request, stderr, &app_stderr).await?;
        if !app_stderr.ends_with('\n') {
            append_stderr(request, stderr, "\n").await?;
        }
    }

    actual_invocation.effort = evidence.effective();
    if wait_result.is_ok()
        && !request.execution.workspace.provider_defaults
        && let Some(note) =
            evidence.mismatch(request.options.model.as_deref(), request.codex_effort())
    {
        report_effort_warning(request, stderr, note).await?;
    }
    let actual_invocation = (!actual_invocation.is_empty()).then_some(actual_invocation);
    let usage = usage_tracker.snapshot();
    let request_usage = usage_tracker.request_usage();
    let outcome = wait_result?;
    if matches!(outcome, CodexTurnOutcome::RestartAppServer) {
        client.evict();
    }
    Ok(CodexAppServerTurnResult {
        outcome,
        actual_invocation,
        usage,
        request_usage,
    })
}

struct CodexStartedTurn {
    client: CodexPooledClient,
    thread_id: String,
    turn_id: String,
    actual_invocation: HarnessInvocationActual,
    progress_model: ProgressModel,
    evidence: Evidence,
}

async fn start_codex_app_server_turn(
    request: &mut HarnessRequest,
    stderr: &mut BoundedTextTail,
) -> Result<CodexStartedTurn> {
    let pool_owner = match request.execution.workspace.codex_process_owner.clone() {
        Some(owner) => owner,
        None => CodexProcessPool::global().acquire_owner_with_environment_and_temp_root(
            &request.cwd,
            request.execution.workspace.project_environment.clone(),
            request.execution.workspace.catalog_root.clone(),
        )?,
    };
    let mut client = pool_owner.checkout().await?;
    let initialize = client.initialize().await?;
    emit_semantic_transcript_event(
        request,
        codex_tool_output_event(
            "initialize",
            "codex",
            format!("Codex app-server initialized: {}\n", initialize.user_agent),
        ),
    );
    append_stderr(
        request,
        stderr,
        &format!("Codex app-server initialized: {}\n", initialize.user_agent),
    )
    .await?;

    let mut approval = crate::harness_adapters::approval::Resolution::workflow(request);
    let thread = crate::harness_adapters::approval::open_codex(
        &mut client,
        codex_thread_start_params(request, &approval),
        super::params::codex_workspace_root(request),
        &mut approval,
        CODEX_APP_SERVER_METHOD_TIMEOUT,
    )
    .await
    .map_err(|error| {
        effort::failure(
            error,
            request.options.model.as_deref(),
            request.codex_effort(),
        )
    })
    .context("starting Codex app-server thread")?;
    let process_info = client.process_info().await?;
    append_stderr(
        request,
        stderr,
        &codex_process_log_line(client.checkout_kind(), &process_info),
    )
    .await?;
    request.execution.output.record_approval(&approval);
    let thread_id = thread_id_from_start_response(&thread)?;
    let mut actual_invocation = actual_invocation_from_thread_start(&thread);
    if approval.effective.is_provider_auto() || approval.reason.is_some() {
        let note = approval.notice(false);
        emit_semantic_transcript_event(
            request,
            codex_tool_output_event("approval", "codex", &note),
        );
        append_stderr(request, stderr, &format!("{note}\n")).await?;
    }
    actual_invocation.approval = Some(approval.clone());
    actual_invocation.thread_id = Some(thread_id.clone());
    actual_invocation.merge_missing(actual_invocation_from_process_info(&process_info));

    let base = request
        .execution
        .workspace
        .catalog_root
        .as_deref()
        .unwrap_or(&request.cwd);
    let model = request
        .options
        .model
        .as_deref()
        .or(actual_invocation.model.as_deref());
    if let Some(note) = effort::unsupported(base, model, request.options.effort.as_deref()) {
        report_effort_warning(request, stderr, note).await?;
    }
    let input = codex_turn_input(request)?;
    request.prompt = prompt_for_codex_app_server_log(request)?;
    let mut params = codex_turn_start_params(request, &thread_id, input, &approval);
    if request.execution.workspace.provider_defaults {
        if let Some(default) = thread["reasoningEffort"].as_str() {
            effort::configure(&mut params, model, default, "default");
        }
    } else {
        effort::use_thread_model(&mut params, actual_invocation.model.as_deref());
    }
    let started = client
        .turn_start(params, CODEX_APP_SERVER_METHOD_TIMEOUT)
        .await
        .map_err(|error| effort::failure(error, model, request.codex_effort()))
        .context("starting Codex app-server turn")?;
    let turn_id = turn_id_from_start_response(&started)?;
    actual_invocation.turn_id = Some(turn_id.clone());
    let turn_selection = actual_invocation_from_turn_start(&started);
    let progress_model = ProgressModel(
        turn_selection
            .model
            .clone()
            .or_else(|| actual_invocation.model.clone()),
    );
    let mut evidence = Evidence::started(&started, &thread_id);
    evidence.thread_default = actual_invocation.model.clone();
    evidence.thread_backend = actual_invocation.provider.clone();
    merge_turn_selection(&mut actual_invocation, turn_selection);
    emit_selection(request, &actual_invocation, &evidence);

    Ok(CodexStartedTurn {
        evidence,
        client,
        thread_id,
        turn_id,
        actual_invocation,
        progress_model,
    })
}

fn merge_turn_selection(actual: &mut HarnessInvocationActual, turn: HarnessInvocationActual) {
    if turn.service_tier.is_some() {
        actual.service_tier.clone_from(&turn.service_tier);
    }
    actual.merge_missing(turn);
}

struct PendingCodexTurnMessage {
    message: CodexAppServerMessage,
    received_at: std::time::Instant,
    deferred_heartbeat_timeout: bool,
}

struct CodexTurnRuntime<'a> {
    client: &'a mut CodexPooledClient,
    request: &'a mut HarnessRequest,
    original_prompt: &'a mut String,
    thread_id: &'a str,
    turn_id: &'a mut String,
    actual_invocation: &'a mut HarnessInvocationActual,
    progress_model: ProgressModel,
    evidence: &'a mut Evidence,
    stdout: &'a mut BoundedTextTail,
    stderr: &'a mut BoundedTextTail,
    final_message: &'a mut CodexFinalMessageTracker,
    usage_tracker: &'a mut CodexUsageTracker,
    compaction_notice_tracker: &'a mut CodexContextCompactionTracker,
    idle_recoveries: &'a mut u32,
    deadline: Option<tokio::time::Instant>,
    idle: Idle,
    heartbeat: Option<CodexThreadHeartbeatStatus>,
    obsolete_read: bool,
    rate_limited: bool,
    pending_read: Option<PendingThreadRead>,
    pending_messages: VecDeque<PendingCodexTurnMessage>,
    reviews: crate::codex_semantic::ReviewDecisions,
    questions: CodexAsyncQuestions,
    question_interrupt: Option<(u64, tokio::time::Instant)>,
}

impl CodexTurnRuntime<'_> {
    fn set_rate_limit(&mut self, started_at: Option<std::time::Instant>) {
        let limited = started_at.is_some();
        if self.rate_limited == limited {
            return;
        }
        self.rate_limited = limited;
        if let Some(sender) = &self.request.execution.output.event_sender {
            let _ = sender.send(HarnessStreamEvent::RateLimit {
                step_id: self.request.step_id.clone(),
                started_at,
            });
        }
    }

    fn apply_question_selection(&self, options: &mut HarnessOptions) {
        self.usage_tracker.apply_question_selection(options);
        if let Some(model) = &self.progress_model.0 {
            options.model = Some(model.clone());
        }
    }

    fn take_questions(&mut self) -> Option<HarnessQuestionBatch> {
        let mut batch = std::mem::take(&mut self.questions).into_batch()?;
        for question in std::iter::once(&mut batch.first).chain(&mut batch.remaining) {
            question.explain = question.explain.take().map(|e| e.workflow(self.request));
            if let Some((_, options)) = question.explain.as_mut().and_then(|e| e.origin.as_mut()) {
                self.apply_question_selection(options);
            }
        }
        Some(batch)
    }

    fn abandon_turn_with_questions(&mut self) -> Result<HarnessQuestionBatch> {
        // Never start another turn on a thread that might still be running.
        self.client.evict();
        self.take_questions()
            .context("missing interrupted question")
    }

    fn progress(&mut self) {
        self.idle.progress();
        *self.idle_recoveries = 0;
        // Progress supersedes a stale status, but cannot revive an evicted worker.
        if !self.client.is_poisoned() {
            self.heartbeat = None;
        }
        self.obsolete_read = self.pending_read.is_some();
    }

    fn resume_after_input(&mut self, paused_at: tokio::time::Instant) {
        // The original read deadline may have passed during human input.
        self.pending_read = None;
        self.progress();
        let paused_for = paused_at.elapsed();
        if let Some(current) = &mut self.deadline
            && let Some(adjusted) = current.checked_add(paused_for)
        {
            *current = adjusted;
        }
    }
}

struct CodexSteering {
    turn: crate::workflow_steering::Turn,
    submissions: BTreeMap<u64, uuid::Uuid>,
}

impl CodexSteering {
    async fn dispatch_next(&mut self, runtime: &mut CodexTurnRuntime<'_>) {
        let Some(correction) = self.turn.try_recv() else {
            return;
        };
        let mut input = Vec::new();
        let text = (!correction.prompt.is_empty()).then_some(correction.prompt.as_str());
        super::params::append_user_input(&mut input, text, &correction.images);
        if !self.turn.dispatch(correction.id) {
            return;
        }
        match runtime
            .client
            .begin_turn_steer(runtime.thread_id, runtime.turn_id, input)
            .await
        {
            Ok(id) => {
                self.submissions.insert(id, correction.id);
            }
            Err(_) => self
                .turn
                .finish(correction.id, crate::acp::Delivery::Unconfirmed),
        }
    }

    fn handle_reply(&mut self, message: &CodexAppServerMessage, turn_id: &str) -> bool {
        if let CodexAppServerMessage::Response {
            id, result, error, ..
        } = message
            && let Some(id) = id.as_u64().and_then(|id| self.submissions.remove(&id))
        {
            let status = crate::acp::Delivery::codex(turn_id, result.as_ref(), error.as_ref());
            self.turn.finish(id, status);
            return true;
        }
        false
    }

    async fn complete(mut self, runtime: &mut CodexTurnRuntime<'_>) {
        self.turn.close_input();
        if self.submissions.is_empty() {
            return;
        }
        // Replies may already be buffered by a heartbeat. Only consume
        // matching receipts here, leaving other buffered messages intact.
        runtime
            .pending_messages
            .retain(|pending| !self.handle_reply(&pending.message, runtime.turn_id));
        let end = crate::workflow_steering::receipt_deadline(runtime.deadline);
        while !self.submissions.is_empty()
            && !runtime
                .request
                .execution
                .control
                .cancellation_token
                .is_cancelled()
        {
            let remaining = end.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            // Never abandon an in-flight pooled read. Keep the completed
            // handoff if the provider disconnects without confirming a steer.
            let Ok(Some(message)) = runtime.client.read_message(remaining).await else {
                break;
            };
            if let CodexAppServerMessage::Request { id, method, .. } = &message {
                let _ = runtime.client.respond_unsupported(id, method).await;
            } else {
                self.handle_reply(&message, runtime.turn_id);
            }
        }
    }
}

async fn wait_for_codex_turn(runtime: &mut CodexTurnRuntime<'_>) -> Result<CodexTurnOutcome> {
    let policy = runtime.request.execution.idle_recovery.policy;
    let mut steering: Option<CodexSteering> = None;
    loop {
        if steering
            .as_ref()
            .is_some_and(|s| !s.turn.matches(runtime.thread_id, runtime.turn_id))
        {
            steering = None;
        }
        if runtime.question_interrupt.is_none() && steering.is_none() {
            steering = crate::workflow_steering::Turn::open(
                runtime.request,
                runtime.thread_id,
                runtime.turn_id,
                runtime.progress_model.0.as_deref(),
                true,
            )
            .map(|turn| CodexSteering {
                turn,
                submissions: BTreeMap::new(),
            });
        }
        if let Some(active) = steering.as_mut() {
            active
                .turn
                .update_model(runtime.progress_model.0.as_deref());
            active.turn.pause(runtime.question_interrupt.is_some());
        }
        if runtime
            .request
            .execution
            .control
            .cancellation_token
            .is_cancelled()
        {
            runtime.set_rate_limit(None);
            let _ = runtime
                .client
                .turn_interrupt(
                    runtime.thread_id,
                    runtime.turn_id.as_str(),
                    Duration::from_secs(2),
                )
                .await;
            bail!("aborted by user");
        }
        let now = tokio::time::Instant::now();
        let wall_expired = runtime.deadline.is_some_and(|deadline| now >= deadline);
        if let Some((_, expires)) = runtime.question_interrupt
            && (now >= expires || wall_expired)
        {
            return Ok(CodexTurnOutcome::UserQuestion(
                runtime.abandon_turn_with_questions()?,
            ));
        }
        if wall_expired {
            runtime.set_rate_limit(None);
            let _ = runtime
                .client
                .turn_interrupt(
                    runtime.thread_id,
                    runtime.turn_id.as_str(),
                    Duration::from_secs(2),
                )
                .await;
            let tail = format_harness_error_tail(&format!(
                "{}\n{}",
                runtime.stderr.as_str(),
                runtime.stdout.as_str()
            ));
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "Codex app-server turn timed out after {}s{}",
                    runtime.request.timeout.as_secs(),
                    tail
                ),
            )
            .into());
        }
        let pending = if let Some(pending) = runtime.pending_messages.pop_front() {
            pending
        } else {
            let wall_remaining = codex_wall_remaining(runtime.deadline, now);
            let idle_remaining = (runtime.question_interrupt.is_none() && policy.enabled())
                .then(|| runtime.idle.remaining(policy.idle_timeout));
            let read_timeout = wall_remaining
                .unwrap_or(Duration::MAX)
                .min(idle_remaining.unwrap_or(Duration::MAX))
                .min(Duration::from_millis(250));
            // A heartbeat can yield live events before its reply. Drain them
            // through the normal turn handler, then resume the same request.
            if let Some(status) = runtime.heartbeat.take() {
                if let Some(outcome) = act_on_heartbeat(runtime, policy, status).await? {
                    return Ok(outcome);
                }
                continue;
            }
            if runtime.pending_read.is_some() || idle_remaining == Some(Duration::ZERO) {
                if policy.max_recoveries == 0 {
                    runtime.heartbeat = Some(CodexThreadHeartbeatStatus::NeedsRecovery(
                        "idle timeout".into(),
                    ));
                } else {
                    let timeout = wall_remaining
                        .unwrap_or(policy.idle_timeout)
                        .min(policy.idle_timeout)
                        .min(CODEX_APP_SERVER_METHOD_TIMEOUT);
                    codex_thread_heartbeat(runtime, timeout).await;
                }
                continue;
            }
            // Keep reading the same turn while independent steer RPCs are in flight.
            if let Some(active) = steering.as_mut()
                && runtime.question_interrupt.is_none()
            {
                active.dispatch_next(runtime).await;
            }
            let incoming = runtime.client.read_message(read_timeout).await;
            match incoming {
                Err(_) if runtime.question_interrupt.is_some() => {
                    return Ok(CodexTurnOutcome::UserQuestion(
                        runtime.abandon_turn_with_questions()?,
                    ));
                }
                Err(error) => return Err(error),
                Ok(Some(message)) => PendingCodexTurnMessage {
                    message,
                    received_at: std::time::Instant::now(),
                    deferred_heartbeat_timeout: false,
                },
                Ok(None) => {
                    continue;
                }
            }
        };

        if let Some((id, _)) = runtime.question_interrupt
            && pending.message.matches_response_id(id)
        {
            // Even a rejected interrupt may race a completed turn. Wait for
            // the matching terminal event before deciding how to continue.
            if let CodexAppServerMessage::Response {
                error: Some(_),
                raw,
                ..
            } = pending.message
            {
                append_stderr(runtime.request, runtime.stderr, &format!("{raw}\n")).await?;
            }
            continue;
        }
        if let Some(active) = steering.as_mut()
            && active.handle_reply(&pending.message, runtime.turn_id)
        {
            continue;
        }
        if matches!(pending.message, CodexAppServerMessage::Request { .. })
            && let Some(active) = steering.as_mut()
        {
            active.turn.pause(true);
        }
        match handle_codex_turn_message(runtime, pending).await? {
            CodexTurnMessageOutcome::Continue => {}
            CodexTurnMessageOutcome::Completed(turn) => {
                if let Some(active) = steering.take() {
                    active.complete(runtime).await;
                }
                if let Some(batch) = runtime.take_questions() {
                    // Summary-only questions never pass through the interrupt path.
                    runtime.question_interrupt = None;
                    if runtime
                        .request
                        .execution
                        .control
                        .live_answer_receiver
                        .is_none()
                        && !codex_batch_all_auto_answerable(runtime.request, &batch)
                    {
                        return Ok(CodexTurnOutcome::UserQuestion(batch));
                    }
                    if let Some(note) = runtime.evidence.mismatch(
                        runtime.request.options.model.as_deref(),
                        runtime.request.codex_effort(),
                    ) {
                        report_effort_warning(runtime.request, runtime.stderr, note).await?;
                    }
                    let paused_at = tokio::time::Instant::now();
                    let follow_up =
                        answer_async_questions(runtime.request, runtime.original_prompt, batch)
                            .await?;
                    runtime.resume_after_input(paused_at);
                    if runtime
                        .request
                        .execution
                        .control
                        .cancellation_token
                        .is_cancelled()
                    {
                        bail!("aborted by user");
                    }
                    let input = vec![
                        serde_json::json!({"type": "text", "text": follow_up, "text_elements": []}),
                    ];
                    start_continuation(runtime, input, Update::AnswerContinuation).await?;
                    *runtime.original_prompt = follow_up;
                    runtime.request.prompt.clone_from(runtime.original_prompt);
                    continue;
                }
                let native_plan = matches!(
                    runtime.request.harness_role,
                    Some(HarnessRole::WorkflowPlan | HarnessRole::Replan)
                ) && runtime.request.output_format
                    == StepArtifactFormat::Markdown;
                let mut text = runtime.final_message.finish(&turn, native_plan);
                if runtime.request.harness_role == Some(HarnessRole::WorkflowAsk)
                    && runtime.request.output_format == StepArtifactFormat::Markdown
                    && let Some(answer) = runtime.final_message.messages.image_answer()
                {
                    text = answer;
                    emit_semantic_transcript_event(
                        runtime.request,
                        crate::artifacts::TranscriptEvent::agent(&text),
                    );
                    if let Some(store) = &runtime.request.execution.output.images {
                        store.mark_prepared();
                    }
                }
                return Ok(CodexTurnOutcome::Completed(text));
            }
            CodexTurnMessageOutcome::UserQuestion(user_question) => {
                return Ok(CodexTurnOutcome::UserQuestion(user_question));
            }
        }
    }
}

async fn handle_codex_turn_message(
    runtime: &mut CodexTurnRuntime<'_>,
    pending: PendingCodexTurnMessage,
) -> Result<CodexTurnMessageOutcome> {
    match pending.message {
        CodexAppServerMessage::Notification {
            method,
            params,
            raw,
        } => {
            if reject_stale_codex_notification(
                runtime.request,
                runtime.stderr,
                &method,
                &params,
                runtime.thread_id,
                runtime.turn_id.as_str(),
            )
            .await?
            {
                return Ok(CodexTurnMessageOutcome::Continue);
            }
            if runtime.request.execution.idle_recovery.policy.enabled()
                && runtime
                    .idle
                    .observe(&method, &params, runtime.thread_id, runtime.turn_id)
            {
                runtime.progress();
            }
            if runtime.question_interrupt.is_none() && is_rate_limit_retry(&method, &params) {
                runtime.set_rate_limit(Some(pending.received_at));
            } else if runtime.rate_limited && ends_rate_limit_wait(&method, &params) {
                runtime.set_rate_limit(None);
            }
            if let Some(update) = runtime.progress_model.notification(
                &method,
                &params,
                runtime.thread_id,
                runtime.turn_id,
            ) {
                emit_progress(runtime.request, update);
            }
            if let Some(usage) = runtime.usage_tracker.observe_notification(&method, &params) {
                emit_usage_snapshot(
                    runtime.request,
                    usage,
                    runtime.usage_tracker.request_usage(),
                );
            }
            if let Some(key) = runtime
                .compaction_notice_tracker
                .observe_notification(&method, &params)
            {
                if key.matches(runtime.thread_id, runtime.turn_id) {
                    emit_progress(runtime.request, Update::Context(None));
                }
                emit_semantic_transcript_event(runtime.request, key.into_transcript_notice());
            }
            if runtime
                .evidence
                .observe(&method, &params, runtime.thread_id, runtime.turn_id)
            {
                emit_selection(runtime.request, runtime.actual_invocation, runtime.evidence);
            }
            if runtime.reviews.observe(&method, &params) {
                record_denial(runtime.request, runtime.actual_invocation.approval.as_mut());
            }
            if method == "thread/settings/updated" {
                let model = effective_model_from_settings(&params);
                if runtime.progress_model.update(model.as_deref()) {
                    emit_progress(runtime.request, Update::Context(None));
                }
                if model.is_some() {
                    runtime.actual_invocation.model = model.clone();
                }
                let service_tier = effective_service_tier_from_settings(&params);
                if service_tier.is_some() {
                    runtime.actual_invocation.service_tier = service_tier.clone();
                }
                let provider = effective_provider_from_settings(&params);
                if provider.is_some() {
                    runtime.actual_invocation.provider = provider.clone();
                }
                runtime.usage_tracker.set_context(
                    model.as_deref(),
                    service_tier.as_deref(),
                    runtime.request.options.model.as_deref(),
                    Some(runtime.request.options.codex_speed().requested_label()),
                    provider.as_deref(),
                    Some("openai"),
                );
            }
            handle_codex_notification(
                runtime.request,
                runtime.stdout,
                runtime.stderr,
                runtime.final_message,
                &method,
                &params,
                &raw,
            )
            .await?;
            runtime.questions.observe(&method, &params, |_| {})?;
            if method == "turn/completed"
                && let Some(turn) = params.get("turn")
            {
                if runtime.question_interrupt.is_none() || turn["status"] != "interrupted" {
                    ensure_turn_succeeded(turn).map_err(|error| {
                        effort::failure(
                            error,
                            runtime.request.options.model.as_deref(),
                            runtime.request.codex_effort(),
                        )
                    })?;
                }
                return Ok(CodexTurnMessageOutcome::Completed(turn.clone()));
            }
            if runtime.questions.pending() && runtime.question_interrupt.is_none() {
                runtime.pending_read = None;
                runtime.progress();
                let Ok(id) = runtime
                    .client
                    .begin_turn_interrupt(runtime.thread_id, runtime.turn_id)
                    .await
                else {
                    // A timed-out heartbeat can replay the question after eviction.
                    return Ok(CodexTurnMessageOutcome::UserQuestion(
                        runtime.abandon_turn_with_questions()?,
                    ));
                };
                runtime.question_interrupt = Some((
                    id,
                    tokio::time::Instant::now() + CODEX_APP_SERVER_METHOD_TIMEOUT,
                ));
            }
        }
        CodexAppServerMessage::Request {
            id, method, params, ..
        } => {
            if runtime.question_interrupt.is_some()
                || reject_stale_codex_notification(
                    runtime.request,
                    runtime.stderr,
                    &method,
                    &params,
                    runtime.thread_id,
                    runtime.turn_id,
                )
                .await?
            {
                runtime.client.respond_unsupported(&id, &method).await?;
                return Ok(CodexTurnMessageOutcome::Continue);
            }
            if request_ends_rate_limit_wait(&method) {
                runtime.set_rate_limit(None);
            }
            if method != "item/tool/requestUserInput" {
                emit_semantic_transcript_event(
                    runtime.request,
                    codex_request_transcript_event(&method, &params),
                );
            }
            let paused_at = tokio::time::Instant::now();
            let mut resolved;
            let request = if method == "item/tool/requestUserInput" {
                resolved = runtime.request.clone();
                runtime.apply_question_selection(&mut resolved.options);
                &resolved
            } else {
                &*runtime.request
            };
            if let Some(denial) = runtime.reviews.denial(&method, &params) {
                runtime.client.respond_result(&id, denial).await?;
                return Ok(CodexTurnMessageOutcome::Continue);
            }
            let result = handle_codex_server_request(
                runtime.client,
                request,
                runtime.actual_invocation.approval.as_mut(),
                runtime.stderr,
                &id,
                &method,
                &params,
            )
            .await;
            if request_ends_rate_limit_wait(&method)
                && method != "item/tool/call"
                && params.is_object()
                && runtime.idle.request(&id)
            {
                runtime.resume_after_input(paused_at);
            }
            match result {
                Ok(CodexServerRequestOutcome::Responded) => {}
                Ok(CodexServerRequestOutcome::UserQuestion(user_question)) => {
                    let _ = runtime
                        .client
                        .turn_interrupt(
                            runtime.thread_id,
                            runtime.turn_id.as_str(),
                            Duration::from_secs(2),
                        )
                        .await;
                    return Ok(CodexTurnMessageOutcome::UserQuestion(user_question));
                }
                Err(error) => {
                    if pending.deferred_heartbeat_timeout {
                        runtime.client.evict();
                    }
                    return Err(error);
                }
            }
        }
        CodexAppServerMessage::Response { raw, .. } | CodexAppServerMessage::Invalid { raw } => {
            append_stderr(runtime.request, runtime.stderr, &format!("{raw}\n")).await?;
        }
    }
    Ok(CodexTurnMessageOutcome::Continue)
}

pub(super) fn codex_wall_deadline(timeout: Duration) -> Option<tokio::time::Instant> {
    (!timeout.is_zero()).then(|| tokio::time::Instant::now() + timeout)
}

fn codex_wall_remaining(
    deadline: Option<tokio::time::Instant>,
    now: tokio::time::Instant,
) -> Option<Duration> {
    deadline.map(|deadline| deadline.saturating_duration_since(now))
}

enum CodexTurnMessageOutcome {
    Continue,
    Completed(Value),
    UserQuestion(HarnessQuestionBatch),
}

async fn act_on_heartbeat(
    runtime: &mut CodexTurnRuntime<'_>,
    policy: HarnessIdleRecoveryPolicy,
    status: CodexThreadHeartbeatStatus,
) -> Result<Option<CodexTurnOutcome>> {
    use CodexThreadHeartbeatStatus::*;
    let reason = match status {
        Active if !runtime.idle.grace => {
            runtime.idle.grace = true;
            let note = format!(
                "[forgra] Codex thread/read reported active after {}s without meaningful progress. Next check in {}s.\n",
                runtime.idle.elapsed().as_secs(),
                runtime.idle.remaining(policy.idle_timeout).as_secs()
            );
            append_stderr(runtime.request, runtime.stderr, &note).await?;
            return Ok(None);
        }
        Active => "still reported active".to_owned(),
        Idle => {
            return recover_codex_after_idle(
                runtime,
                policy,
                "thread/read reported idle; starting a continuation turn on the same thread",
                CodexTurnRecoveryMode::StartContinuation,
            )
            .await;
        }
        NeedsRecovery(reason) => reason,
    };
    recover_codex_after_idle(runtime,policy,&format!("thread/read {reason}; interrupting the stalled Codex turn and starting a continuation turn"),CodexTurnRecoveryMode::InterruptThenStartContinuation).await
}

async fn recover_codex_after_idle(
    runtime: &mut CodexTurnRuntime<'_>,
    policy: HarnessIdleRecoveryPolicy,
    action: &str,
    recovery_mode: CodexTurnRecoveryMode,
) -> Result<Option<CodexTurnOutcome>> {
    runtime.set_rate_limit(None);
    if runtime
        .actual_invocation
        .approval
        .as_ref()
        .is_some_and(|a| a.review_blocked)
    {
        bail!("Codex approval declined. Inspect the transcript before continuing");
    }
    if *runtime.idle_recoveries >= policy.max_recoveries {
        let _ = runtime
            .client
            .turn_interrupt(
                runtime.thread_id,
                runtime.turn_id.as_str(),
                Duration::from_secs(2),
            )
            .await;
        bail!(
            "{}{}",
            harness_idle_stall_error(
                runtime.request.harness,
                runtime.idle.elapsed(),
                *runtime.idle_recoveries
            ),
            format_harness_error_tail(runtime.stderr.as_str())
        );
    }
    *runtime.idle_recoveries += 1;
    let note = harness_idle_recovery_note(
        runtime.request.harness,
        runtime.idle.elapsed(),
        *runtime.idle_recoveries,
        policy.max_recoveries,
        action,
    );
    runtime.stderr.push(&note);
    append_harness_stderr_note(runtime.request, &note).await?;
    match recover_codex_app_server_turn(runtime, recovery_mode).await {
        Ok(()) => Ok(None),
        Err(error)
            if runtime
                .actual_invocation
                .approval
                .as_ref()
                .is_some_and(|a| a.effective.is_provider_auto()) =>
        {
            Err(error.context(
                "Codex continuation delivery uncertain. Inspect retained work before retrying",
            ))
        }
        Err(error) => {
            append_stderr(
                runtime.request,
                runtime.stderr,
                &format!(
                    "Codex app-server protocol idle recovery failed: {error:#}; restarting app-server with a continuation prompt.\n"
                ),
            )
            .await?;
            runtime.request.prompt =
                harness_idle_recovery_prompt(runtime.request, runtime.original_prompt)?;
            Ok(Some(CodexTurnOutcome::RestartAppServer))
        }
    }
}

enum CodexThreadHeartbeatStatus {
    Active,
    Idle,
    NeedsRecovery(String),
}

fn request_ends_rate_limit_wait(method: &str) -> bool {
    matches!(
        method,
        "item/tool/requestUserInput"
            | "item/tool/call"
            | "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
            | "mcpServer/elicitation/request"
    )
}

fn starts_retry(message: &CodexAppServerMessage) -> bool {
    matches!(
        message,
        CodexAppServerMessage::Notification { method, params, .. }
            if is_rate_limit_retry(method, params)
    )
}

fn ends_retry(message: &CodexAppServerMessage) -> bool {
    match message {
        CodexAppServerMessage::Notification { method, params, .. } => {
            ends_rate_limit_wait(method, params)
        }
        CodexAppServerMessage::Request { method, .. } => request_ends_rate_limit_wait(method),
        _ => false,
    }
}

async fn codex_thread_heartbeat(runtime: &mut CodexTurnRuntime<'_>, timeout: Duration) {
    let yield_on = if runtime.rate_limited {
        ends_retry
    } else {
        starts_retry
    };
    let pending = runtime.pending_read.take();
    let response = runtime
        .client
        .thread_read(runtime.thread_id, timeout, pending, yield_on)
        .await;
    // Hold the actual decision until the bounded prefix and any live event
    // have passed through the turn handler. Progress invalidates this read.
    let (messages, deferred_heartbeat_timeout, live, status) = match response {
        Ok(response) => (
            response.interleaved.into_replay_messages(),
            false,
            response.live,
            codex_thread_heartbeat_status(&response.result, runtime.thread_id),
        ),
        Err(error) => {
            let interleaved = error.downcast_ref::<CodexAppServerInterleavedError>();
            let messages = interleaved
                .map(CodexAppServerInterleavedError::replay_interleaved)
                .unwrap_or_default();
            let reason = interleaved
                .map(codex_thread_read_error_reason)
                .unwrap_or_else(|| format!("request failed: {error:#}"));
            let deferred = interleaved.is_some_and(
                CodexAppServerInterleavedError::timed_out_thread_read_with_recoverable_request,
            );
            (
                messages,
                deferred,
                None,
                CodexThreadHeartbeatStatus::NeedsRecovery(reason),
            )
        }
    };
    let received_at = std::time::Instant::now();
    runtime
        .pending_messages
        .extend(messages.into_iter().map(|message| PendingCodexTurnMessage {
            message,
            received_at,
            deferred_heartbeat_timeout,
        }));
    if let Some(live) = live {
        runtime.pending_read = Some(live.pending_read);
        runtime.pending_messages.push_back(PendingCodexTurnMessage {
            message: live.message,
            received_at: live.received_at,
            deferred_heartbeat_timeout: false,
        });
    } else if !std::mem::take(&mut runtime.obsolete_read) || runtime.client.is_poisoned() {
        runtime.heartbeat = Some(status);
    }
}

fn codex_thread_read_error_reason(error: &CodexAppServerInterleavedError) -> String {
    if error.timed_out_request() {
        "request timed out".to_owned()
    } else {
        format!("request failed: {error}")
    }
}

fn codex_thread_heartbeat_status(response: &Value, thread: &str) -> CodexThreadHeartbeatStatus {
    if response["thread"].get("id").is_some_and(|id| id != thread) {
        return CodexThreadHeartbeatStatus::NeedsRecovery("returned a different thread".into());
    }
    let Some(status) = response
        .get("thread")
        .and_then(|thread| thread.get("status"))
        .or_else(|| response.get("status"))
    else {
        return CodexThreadHeartbeatStatus::NeedsRecovery("returned no thread.status".to_owned());
    };
    let Some(status_type) = status
        .as_str()
        .or_else(|| status.get("type").and_then(Value::as_str))
    else {
        return CodexThreadHeartbeatStatus::NeedsRecovery(format!(
            "returned malformed thread.status {status}"
        ));
    };
    match status_type {
        "active" => CodexThreadHeartbeatStatus::Active,
        "idle" => CodexThreadHeartbeatStatus::Idle,
        "systemError" | "system_error" => {
            CodexThreadHeartbeatStatus::NeedsRecovery("reported status systemError".to_owned())
        }
        "notLoaded" | "not_loaded" => {
            CodexThreadHeartbeatStatus::NeedsRecovery("reported status notLoaded".to_owned())
        }
        other => CodexThreadHeartbeatStatus::NeedsRecovery(format!(
            "returned unrecognized thread.status {other}"
        )),
    }
}

#[derive(Clone, Copy)]
enum CodexTurnRecoveryMode {
    StartContinuation,
    InterruptThenStartContinuation,
}

async fn recover_codex_app_server_turn(
    runtime: &mut CodexTurnRuntime<'_>,
    recovery_mode: CodexTurnRecoveryMode,
) -> Result<()> {
    if matches!(
        recovery_mode,
        CodexTurnRecoveryMode::InterruptThenStartContinuation
    ) {
        runtime
            .client
            .turn_interrupt(
                runtime.thread_id,
                runtime.turn_id.as_str(),
                CODEX_APP_SERVER_METHOD_TIMEOUT,
            )
            .await
            .context("interrupting stalled Codex app-server turn")?;
    }
    runtime.request.prompt = harness_idle_recovery_continuation(runtime.request)?;
    let input = codex_turn_input(runtime.request)?;
    runtime.request.prompt = prompt_for_codex_app_server_log(runtime.request)?;
    start_continuation(runtime, input, Update::Reset).await
}

// A turn override or reroute changes the context window without changing
// the thread model used to request the next turn.
struct ProgressModel(Option<String>);

impl ProgressModel {
    fn update(&mut self, reported: Option<&str>) -> bool {
        let Some(model) = reported.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if self.0.as_deref() == Some(model) {
            return false;
        }
        self.0 = Some(model.to_owned());
        true
    }

    fn continuation(&mut self, update: Update, reported: Option<&str>) -> Update {
        if self.update(reported) {
            Update::Reset
        } else {
            update
        }
    }

    fn notification(
        &mut self,
        method: &str,
        params: &Value,
        thread: &str,
        turn: &str,
    ) -> Option<Update> {
        let update = crate::agent_progress::codex(method, params, thread, turn)?;
        if method == "model/rerouted" {
            self.update(params["toModel"].as_str());
        }
        Some(update)
    }
}

async fn start_continuation(
    runtime: &mut CodexTurnRuntime<'_>,
    input: Vec<Value>,
    progress: Update,
) -> Result<()> {
    let approval = runtime
        .actual_invocation
        .approval
        .clone()
        .unwrap_or_else(|| {
            crate::harness_adapters::approval::Resolution::workflow(runtime.request)
        });
    let mut params = codex_turn_start_params(runtime.request, runtime.thread_id, input, &approval);
    effort::use_thread_model(&mut params, runtime.actual_invocation.model.as_deref());
    let started = runtime
        .client
        .turn_start(params, CODEX_APP_SERVER_METHOD_TIMEOUT)
        .await
        .map_err(|error| {
            effort::failure(
                error,
                runtime.request.options.model.as_deref(),
                runtime.request.codex_effort(),
            )
        })
        .context("starting Codex app-server continuation turn")?;
    let next_turn_id = turn_id_from_start_response(&started)?;
    if next_turn_id == *runtime.turn_id {
        bail!("Codex continuation reused the previous turn id");
    }
    *runtime.final_message = CodexFinalMessageTracker::default();
    runtime.final_message.messages.direct.bind(
        runtime.thread_id,
        &next_turn_id,
        runtime.client.codex_home.clone(),
    );
    runtime.idle = Idle::new();
    runtime.heartbeat = None;
    runtime.pending_read = None;
    runtime.obsolete_read = false;
    runtime.evidence.continue_with(&started, runtime.thread_id);
    let selection = actual_invocation_from_turn_start(&started);
    emit_progress(
        runtime.request,
        runtime
            .progress_model
            .continuation(progress, selection.model.as_deref()),
    );
    runtime.reviews = Default::default();
    *runtime.turn_id = next_turn_id.clone();
    runtime.actual_invocation.turn_id = Some(next_turn_id);
    merge_turn_selection(runtime.actual_invocation, selection);
    emit_selection(runtime.request, runtime.actual_invocation, runtime.evidence);
    runtime.usage_tracker.set_context(
        runtime.actual_invocation.model.as_deref(),
        runtime.actual_invocation.service_tier.as_deref(),
        runtime.request.options.model.as_deref(),
        Some(runtime.request.options.codex_speed().requested_label()),
        runtime.actual_invocation.provider.as_deref(),
        Some("openai"),
    );
    Ok(())
}

fn thread_id_from_start_response(value: &Value) -> Result<String> {
    value
        .get("thread")
        .and_then(|thread| thread.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("Codex app-server thread/start response missing thread.id"))
}

fn turn_id_from_start_response(value: &Value) -> Result<String> {
    value
        .get("turn")
        .and_then(|turn| turn.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("Codex app-server turn/start response missing turn.id"))
}

fn actual_invocation_from_thread_start(value: &Value) -> HarnessInvocationActual {
    let thread = value.get("thread");
    HarnessInvocationActual {
        approval: None,
        thread_id: thread
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        turn_id: None,
        model: string_field(value, "model").or_else(|| nested_string_field(thread, "model")),
        effort: None,
        service_tier: service_tier_field(value).or_else(|| thread.and_then(service_tier_field)),
        provider: string_field(value, "modelProvider")
            .or_else(|| string_field(value, "provider"))
            .or_else(|| nested_string_field(thread, "modelProvider"))
            .or_else(|| nested_string_field(thread, "provider")),
        codex_process_key: None,
        codex_process_cwd: None,
        codex_process_pid: None,
        codex_pool_instance_id: None,
    }
}

fn actual_invocation_from_turn_start(value: &Value) -> HarnessInvocationActual {
    let turn = value.get("turn");
    HarnessInvocationActual {
        approval: None,
        thread_id: string_field(value, "threadId")
            .or_else(|| nested_string_field(turn, "threadId")),
        turn_id: turn
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        model: string_field(value, "model").or_else(|| nested_string_field(turn, "model")),
        effort: None,
        service_tier: service_tier_field(value).or_else(|| turn.and_then(service_tier_field)),
        provider: string_field(value, "modelProvider")
            .or_else(|| string_field(value, "provider"))
            .or_else(|| nested_string_field(turn, "modelProvider"))
            .or_else(|| nested_string_field(turn, "provider")),
        codex_process_key: None,
        codex_process_cwd: None,
        codex_process_pid: None,
        codex_pool_instance_id: None,
    }
}

fn actual_invocation_from_process_info(info: &CodexProcessInfo) -> HarnessInvocationActual {
    HarnessInvocationActual {
        approval: None,
        thread_id: None,
        turn_id: None,
        model: None,
        effort: None,
        service_tier: None,
        provider: None,
        codex_process_key: Some(info.key.clone()),
        codex_process_cwd: Some(info.cwd.clone()),
        codex_process_pid: info.pid,
        codex_pool_instance_id: Some(info.pool_instance_id),
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn nested_string_field(value: Option<&Value>, key: &str) -> Option<String> {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn service_tier_field(value: &Value) -> Option<String> {
    match value.get("serviceTier")? {
        Value::String(value) => Some(value.clone()),
        Value::Null => Some("standard".to_owned()),
        _ => None,
    }
}

fn effective_service_tier_from_settings(params: &Value) -> Option<String> {
    params
        .get("threadSettings")
        .and_then(service_tier_field)
        .or_else(|| service_tier_field(params))
}

fn effective_model_from_settings(params: &Value) -> Option<String> {
    let settings = params.get("threadSettings").unwrap_or(params);
    nested_string_field(Some(settings), "model")
        .or_else(|| nested_string_field(Some(settings), "modelId"))
        .or_else(|| nested_string_field(Some(settings), "model_id"))
}

fn effective_provider_from_settings(params: &Value) -> Option<String> {
    let settings = params.get("threadSettings").unwrap_or(params);
    ["modelProvider", "provider", "model_provider"]
        .into_iter()
        .find_map(|key| {
            nested_string_field(Some(settings), key)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_idle_malformed_heartbeats_never_grant_grace() {
        for response in [
            serde_json::json!({}),
            serde_json::json!({"thread":{"status":true}}),
            serde_json::json!({"thread":{"id":"wrong","status":{"type":"active"}}}),
        ] {
            assert!(matches!(
                codex_thread_heartbeat_status(&response, "t"),
                CodexThreadHeartbeatStatus::NeedsRecovery(_)
            ));
        }
    }

    #[test]
    fn answer_continuation_resets_on_a_reported_model_change() {
        use Update::{AnswerContinuation, Reset};
        let mut model = ProgressModel(Some("a".into()));
        for (reported, expected) in [
            (None, AnswerContinuation),
            (Some("b"), Reset),
            (Some("b"), AnswerContinuation),
            (None, AnswerContinuation),
            (Some("a"), Reset),
        ] {
            assert_eq!(model.continuation(AnswerContinuation, reported), expected);
        }
    }

    #[test]
    fn answer_continuation_tracks_settings_and_only_current_reroutes() {
        use Update::{AnswerContinuation, Reset};
        let mut model = ProgressModel(Some("a".into()));
        let settings = serde_json::json!({"threadSettings":{"model":"b"}});
        assert!(model.update(effective_model_from_settings(&settings).as_deref()));
        assert!(!model.update(effective_model_from_settings(&settings).as_deref()));
        assert_eq!(
            model.continuation(AnswerContinuation, None),
            AnswerContinuation
        );
        let params = serde_json::json!({"threadId":"t","turnId":"2","fromModel":"b","toModel":"c"});
        assert_eq!(
            model.notification("model/rerouted", &params, "t", "1"),
            None
        );
        assert_eq!(
            model.continuation(AnswerContinuation, Some("b")),
            AnswerContinuation
        );
        assert_eq!(
            model.notification("model/rerouted", &params, "t", "2"),
            Some(Update::Context(None))
        );
        assert_eq!(model.continuation(AnswerContinuation, Some("b")), Reset);
    }

    #[test]
    fn service_tier_telemetry_preserves_unknown_strings_and_maps_null() {
        let mut fast = actual_invocation_from_thread_start(&serde_json::json!({
            "thread": {"id": "thread"},
            "serviceTier": "future-fast"
        }));
        let standard = actual_invocation_from_turn_start(&serde_json::json!({
            "turn": {"id": "turn"},
            "serviceTier": null
        }));

        assert_eq!(fast.service_tier.as_deref(), Some("future-fast"));
        assert_eq!(standard.service_tier.as_deref(), Some("standard"));
        merge_turn_selection(&mut fast, standard);
        assert_eq!(fast.service_tier.as_deref(), Some("standard"));
        merge_turn_selection(&mut fast, HarnessInvocationActual::default());
        assert_eq!(fast.service_tier.as_deref(), Some("standard"));
        assert_eq!(
            effective_service_tier_from_settings(&serde_json::json!({
                "threadSettings": {"serviceTier": "flex"}
            }))
            .as_deref(),
            Some("flex")
        );
        assert_eq!(
            effective_service_tier_from_settings(&serde_json::json!({
                "threadSettings": {}
            })),
            None
        );
        assert_eq!(
            effective_model_from_settings(&serde_json::json!({
                "threadSettings": {"model": "gpt-6-astra"}
            }))
            .as_deref(),
            Some("gpt-6-astra")
        );
    }
}
