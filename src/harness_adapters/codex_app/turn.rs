use std::collections::VecDeque;

use super::super::common::{
    append_harness_stderr_note, harness_idle_recovery_continuation, harness_idle_recovery_note,
    harness_idle_recovery_prompt, harness_idle_stall_error,
};
use super::super::deps::*;
use super::super::*;
use super::messages::{
    CodexFinalMessageTracker, append_stderr, drain_codex_app_server_raw_jsonl,
    emit_semantic_transcript_event, ensure_turn_succeeded, handle_codex_notification,
    reject_stale_codex_notification,
};
use super::params::prompt_for_codex_app_server_log;
use super::requests::{
    AsyncQuestions, CodexServerRequestOutcome, answer_async_questions, handle_codex_server_request,
};
use super::usage::{CodexUsageTracker, emit_usage_snapshot};
use super::{codex_thread_start_params, codex_turn_input, codex_turn_start_params};
use crate::artifacts::{HarnessInvocationActual, RequestUsageRecord, StepUsageMetrics};
use crate::codex_app_server::{CodexAppServerInterleavedError, CodexAppServerMessage};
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

pub(super) async fn run_codex_app_server_turn(
    request: &mut HarnessRequest,
    original_prompt: &mut String,
    stdout: &mut BoundedTextTail,
    stderr: &mut BoundedTextTail,
    idle_recoveries: &mut u32,
    deadline: Option<tokio::time::Instant>,
    retained_usage: (StepUsageMetrics, Vec<RequestUsageRecord>),
) -> Result<CodexAppServerTurnResult> {
    let CodexStartedTurn {
        mut client,
        thread_id,
        mut turn_id,
        mut actual_invocation,
    } = start_codex_app_server_turn(request, stderr).await?;
    let mut final_message = CodexFinalMessageTracker::default();
    let mut usage_tracker = CodexUsageTracker::continuing(retained_usage.0, retained_usage.1);
    usage_tracker.set_context(
        actual_invocation.model.as_deref(),
        actual_invocation.service_tier.as_deref(),
        request.options.model.as_deref(),
        request
            .options
            .codex_service_tier
            .map(|tier| tier.requested_label()),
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
            stdout,
            stderr,
            final_message: &mut final_message,
            usage_tracker: &mut usage_tracker,
            compaction_notice_tracker: &mut compaction_notice_tracker,
            idle_recoveries,
            deadline,
            last_activity: tokio::time::Instant::now(),
            pending_messages: VecDeque::new(),
            questions: AsyncQuestions::default(),
            question_interrupt: None,
        };
        wait_for_codex_turn(&mut runtime).await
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
}

async fn start_codex_app_server_turn(
    request: &mut HarnessRequest,
    stderr: &mut BoundedTextTail,
) -> Result<CodexStartedTurn> {
    let pool_owner = match request.execution.workspace.codex_process_owner.clone() {
        Some(owner) => owner,
        None => CodexProcessPool::global().acquire_owner_with_environment(
            &request.cwd,
            request.execution.workspace.project_environment.clone(),
        )?,
    };
    let pool = pool_owner.pool()?;
    let mut client = pool.checkout_owned(pool_owner).await?;
    let initialize = client.initialize().await?;
    let process_info = client.process_info().await?;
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
        &codex_process_log_line(client.checkout_kind(), &process_info),
    )
    .await?;
    append_stderr(
        request,
        stderr,
        &format!("Codex app-server initialized: {}\n", initialize.user_agent),
    )
    .await?;

    let thread = client
        .thread_start(
            codex_thread_start_params(request),
            CODEX_APP_SERVER_METHOD_TIMEOUT,
        )
        .await
        .context("starting Codex app-server thread")?;
    let thread_id = thread_id_from_start_response(&thread)?;
    let mut actual_invocation = actual_invocation_from_thread_start(&thread);
    actual_invocation.thread_id = Some(thread_id.clone());
    actual_invocation.merge_missing(actual_invocation_from_process_info(&process_info));

    let input = codex_turn_input(request)?;
    request.prompt = prompt_for_codex_app_server_log(request)?;
    let started = client
        .turn_start(
            codex_turn_start_params(request, &thread_id, input),
            CODEX_APP_SERVER_METHOD_TIMEOUT,
        )
        .await
        .context("starting Codex app-server turn")?;
    let turn_id = turn_id_from_start_response(&started)?;
    actual_invocation.turn_id = Some(turn_id.clone());
    actual_invocation.merge_missing(actual_invocation_from_turn_start(&started));

    Ok(CodexStartedTurn {
        client,
        thread_id,
        turn_id,
        actual_invocation,
    })
}

struct PendingCodexTurnMessage {
    message: CodexAppServerMessage,
    deferred_heartbeat_timeout: bool,
}

struct CodexTurnRuntime<'a> {
    client: &'a mut CodexPooledClient,
    request: &'a mut HarnessRequest,
    original_prompt: &'a mut String,
    thread_id: &'a str,
    turn_id: &'a mut String,
    actual_invocation: &'a mut HarnessInvocationActual,
    stdout: &'a mut BoundedTextTail,
    stderr: &'a mut BoundedTextTail,
    final_message: &'a mut CodexFinalMessageTracker,
    usage_tracker: &'a mut CodexUsageTracker,
    compaction_notice_tracker: &'a mut CodexContextCompactionTracker,
    idle_recoveries: &'a mut u32,
    deadline: Option<tokio::time::Instant>,
    last_activity: tokio::time::Instant,
    pending_messages: VecDeque<PendingCodexTurnMessage>,
    questions: AsyncQuestions,
    question_interrupt: Option<(u64, tokio::time::Instant)>,
}

impl CodexTurnRuntime<'_> {
    fn abandon_turn_with_questions(&mut self) -> Result<HarnessQuestionBatch> {
        // Never start another turn on a thread that might still be running.
        self.client.evict();
        std::mem::take(&mut self.questions)
            .into_batch()
            .context("missing interrupted question")
    }

    fn resume_after_input(&mut self, paused_at: tokio::time::Instant) {
        self.last_activity = tokio::time::Instant::now();
        let paused_for = self.last_activity.saturating_duration_since(paused_at);
        if let Some(current) = &mut self.deadline
            && let Some(adjusted) = current.checked_add(paused_for)
        {
            *current = adjusted;
        }
    }
}

async fn wait_for_codex_turn(runtime: &mut CodexTurnRuntime<'_>) -> Result<CodexTurnOutcome> {
    let policy = runtime.request.execution.idle_recovery.policy;
    loop {
        if runtime
            .request
            .execution
            .control
            .cancellation_token
            .is_cancelled()
        {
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
            bail!(
                "Codex app-server turn timed out after {}s{}",
                runtime.request.timeout.as_secs(),
                tail
            );
        }
        let pending = if let Some(pending) = runtime.pending_messages.pop_front() {
            pending
        } else {
            let wall_remaining = codex_wall_remaining(runtime.deadline, now);
            let idle_remaining =
                (runtime.question_interrupt.is_none() && policy.enabled()).then(|| {
                    (runtime.last_activity + policy.idle_timeout).saturating_duration_since(now)
                });
            let read_timeout = wall_remaining
                .unwrap_or(Duration::MAX)
                .min(idle_remaining.unwrap_or(Duration::MAX))
                .min(Duration::from_millis(250));
            match runtime.client.read_message(read_timeout).await {
                Err(_) if runtime.question_interrupt.is_some() => {
                    return Ok(CodexTurnOutcome::UserQuestion(
                        runtime.abandon_turn_with_questions()?,
                    ));
                }
                Err(error) => return Err(error),
                Ok(Some(message)) => PendingCodexTurnMessage {
                    message,
                    deferred_heartbeat_timeout: false,
                },
                Ok(None) => {
                    let now = tokio::time::Instant::now();
                    if runtime.question_interrupt.is_none()
                        && policy.enabled()
                        && now.saturating_duration_since(runtime.last_activity)
                            >= policy.idle_timeout
                    {
                        let heartbeat_timeout = codex_wall_remaining(runtime.deadline, now)
                            .unwrap_or(policy.idle_timeout)
                            .min(policy.idle_timeout)
                            .min(CODEX_APP_SERVER_METHOD_TIMEOUT);
                        let heartbeat = codex_thread_heartbeat(
                            runtime.client,
                            runtime.thread_id,
                            heartbeat_timeout,
                        )
                        .await;
                        if !heartbeat.interleaved.is_empty() {
                            let deferred_heartbeat_timeout =
                                heartbeat.deferred_timeout_with_request;
                            runtime
                                .pending_messages
                                .extend(heartbeat.interleaved.into_iter().map(|message| {
                                    PendingCodexTurnMessage {
                                        message,
                                        deferred_heartbeat_timeout,
                                    }
                                }));
                            runtime.last_activity = tokio::time::Instant::now();
                            continue;
                        }
                        match heartbeat.status {
                            CodexThreadHeartbeatStatus::Active => {
                                runtime.last_activity = tokio::time::Instant::now();
                            }
                            CodexThreadHeartbeatStatus::Idle => {
                                let action = "thread/read reported idle; starting a continuation turn on the same thread";
                                if let Some(outcome) = recover_codex_after_idle(
                                    runtime,
                                    policy,
                                    action,
                                    CodexTurnRecoveryMode::StartContinuation,
                                )
                                .await?
                                {
                                    return Ok(outcome);
                                }
                                runtime.last_activity = tokio::time::Instant::now();
                            }
                            CodexThreadHeartbeatStatus::NeedsRecovery(reason) => {
                                let action = format!(
                                    "thread/read {reason}; interrupting the stalled Codex turn and starting a continuation turn"
                                );
                                if let Some(outcome) = recover_codex_after_idle(
                                    runtime,
                                    policy,
                                    &action,
                                    CodexTurnRecoveryMode::InterruptThenStartContinuation,
                                )
                                .await?
                                {
                                    return Ok(outcome);
                                }
                                runtime.last_activity = tokio::time::Instant::now();
                            }
                        }
                    }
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
        match handle_codex_turn_message(
            runtime,
            pending.message,
            pending.deferred_heartbeat_timeout,
        )
        .await?
        {
            CodexTurnMessageOutcome::Continue => {}
            CodexTurnMessageOutcome::Completed(turn) => {
                if let Some(batch) = std::mem::take(&mut runtime.questions).into_batch() {
                    runtime.question_interrupt = None;
                    if runtime
                        .request
                        .execution
                        .control
                        .live_answer_receiver
                        .is_none()
                    {
                        return Ok(CodexTurnOutcome::UserQuestion(batch));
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
                    start_continuation(runtime, input).await?;
                    *runtime.original_prompt = follow_up;
                    runtime.request.prompt.clone_from(runtime.original_prompt);
                    continue;
                }
                let native_plan = runtime.request.harness_role == Some(HarnessRole::WorkflowPlan)
                    && runtime.request.output_format == StepArtifactFormat::Markdown;
                let text = runtime.final_message.finish(&turn, native_plan);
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
    message: CodexAppServerMessage,
    deferred_heartbeat_timeout: bool,
) -> Result<CodexTurnMessageOutcome> {
    let received_at = tokio::time::Instant::now();
    match message {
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
            runtime.last_activity = received_at;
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
                emit_semantic_transcript_event(runtime.request, key.into_transcript_notice());
            }
            if method == "thread/settings/updated" {
                let model = effective_model_from_settings(&params);
                if model.is_some() {
                    runtime.actual_invocation.model = model.clone();
                }
                let service_tier = effective_service_tier_from_settings(&params);
                if service_tier.is_some() {
                    runtime.actual_invocation.service_tier = service_tier.clone();
                }
                runtime.usage_tracker.set_context(
                    model.as_deref(),
                    service_tier.as_deref(),
                    runtime.request.options.model.as_deref(),
                    runtime
                        .request
                        .options
                        .codex_service_tier
                        .map(|tier| tier.requested_label()),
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
            runtime
                .questions
                .observe(runtime.request, &method, &params)?;
            if method == "turn/completed"
                && let Some(turn) = params.get("turn")
            {
                if runtime.question_interrupt.is_none() || turn["status"] != "interrupted" {
                    ensure_turn_succeeded(turn)?;
                }
                return Ok(CodexTurnMessageOutcome::Completed(turn.clone()));
            }
            if runtime.questions.pending() && runtime.question_interrupt.is_none() {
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
            runtime.last_activity = received_at;
            emit_semantic_transcript_event(
                runtime.request,
                codex_request_transcript_event(&method, &params),
            );
            let paused_at = tokio::time::Instant::now();
            let result = handle_codex_server_request(
                runtime.client,
                runtime.request,
                runtime.stderr,
                &id,
                &method,
                &params,
            )
            .await;
            runtime.resume_after_input(paused_at);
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
                    return Ok(CodexTurnMessageOutcome::UserQuestion(user_question.into()));
                }
                Err(error) => {
                    if deferred_heartbeat_timeout {
                        runtime.client.evict();
                    }
                    return Err(error);
                }
            }
        }
        CodexAppServerMessage::Response { raw, .. } | CodexAppServerMessage::Invalid { raw } => {
            runtime.last_activity = received_at;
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

async fn recover_codex_after_idle(
    runtime: &mut CodexTurnRuntime<'_>,
    policy: HarnessIdleRecoveryPolicy,
    action: &str,
    recovery_mode: CodexTurnRecoveryMode,
) -> Result<Option<CodexTurnOutcome>> {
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
                policy.idle_timeout,
                *runtime.idle_recoveries
            ),
            format_harness_error_tail(runtime.stderr.as_str())
        );
    }
    *runtime.idle_recoveries += 1;
    let note = harness_idle_recovery_note(
        runtime.request.harness,
        policy.idle_timeout,
        *runtime.idle_recoveries,
        policy.max_recoveries,
        action,
    );
    runtime.stderr.push(&note);
    append_harness_stderr_note(runtime.request, &note).await?;
    match recover_codex_app_server_turn(runtime, recovery_mode).await {
        Ok(()) => Ok(None),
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

struct CodexThreadHeartbeat {
    status: CodexThreadHeartbeatStatus,
    interleaved: Vec<CodexAppServerMessage>,
    deferred_timeout_with_request: bool,
}

enum CodexThreadHeartbeatStatus {
    Active,
    Idle,
    NeedsRecovery(String),
}

async fn codex_thread_heartbeat(
    client: &mut CodexPooledClient,
    thread_id: &str,
    timeout: Duration,
) -> CodexThreadHeartbeat {
    match client.thread_read(thread_id, timeout).await {
        Ok(response) => CodexThreadHeartbeat {
            status: codex_thread_heartbeat_status(&response.result),
            interleaved: response.interleaved.into_replay_messages(),
            deferred_timeout_with_request: false,
        },
        Err(error) => {
            let deferred_timeout_with_request = error
                .downcast_ref::<CodexAppServerInterleavedError>()
                .is_some_and(
                    CodexAppServerInterleavedError::timed_out_thread_read_with_recoverable_request,
                );
            let interleaved = error
                .downcast_ref::<CodexAppServerInterleavedError>()
                .map(CodexAppServerInterleavedError::replay_interleaved)
                .unwrap_or_default();
            let reason = error
                .downcast_ref::<CodexAppServerInterleavedError>()
                .map(codex_thread_read_error_reason)
                .unwrap_or_else(|| format!("request failed: {error:#}"));
            CodexThreadHeartbeat {
                status: CodexThreadHeartbeatStatus::NeedsRecovery(reason),
                interleaved,
                deferred_timeout_with_request,
            }
        }
    }
}

fn codex_thread_read_error_reason(error: &CodexAppServerInterleavedError) -> String {
    if error.timed_out_request() {
        "request timed out".to_owned()
    } else {
        format!("request failed: {error}")
    }
}

fn codex_thread_heartbeat_status(response: &Value) -> CodexThreadHeartbeatStatus {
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
    start_continuation(runtime, input).await
}

async fn start_continuation(runtime: &mut CodexTurnRuntime<'_>, input: Vec<Value>) -> Result<()> {
    let started = runtime
        .client
        .turn_start(
            codex_turn_start_params(runtime.request, runtime.thread_id, input),
            CODEX_APP_SERVER_METHOD_TIMEOUT,
        )
        .await
        .context("starting Codex app-server continuation turn")?;
    let next_turn_id = turn_id_from_start_response(&started)?;
    if next_turn_id == *runtime.turn_id {
        bail!("Codex continuation reused the previous turn id");
    }
    *runtime.final_message = CodexFinalMessageTracker::default();
    runtime.last_activity = tokio::time::Instant::now();
    *runtime.turn_id = next_turn_id.clone();
    runtime.actual_invocation.turn_id = Some(next_turn_id);
    runtime
        .actual_invocation
        .merge_missing(actual_invocation_from_turn_start(&started));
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
        thread_id: thread
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        turn_id: None,
        model: string_field(value, "model").or_else(|| nested_string_field(thread, "model")),
        effort: string_field(value, "reasoningEffort")
            .or_else(|| string_field(value, "effort"))
            .or_else(|| nested_string_field(thread, "reasoningEffort"))
            .or_else(|| nested_string_field(thread, "effort")),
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
        thread_id: string_field(value, "threadId")
            .or_else(|| nested_string_field(turn, "threadId")),
        turn_id: turn
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        model: string_field(value, "model").or_else(|| nested_string_field(turn, "model")),
        effort: string_field(value, "reasoningEffort")
            .or_else(|| string_field(value, "effort"))
            .or_else(|| nested_string_field(turn, "reasoningEffort"))
            .or_else(|| nested_string_field(turn, "effort")),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_tier_telemetry_preserves_unknown_strings_and_maps_null() {
        let fast = actual_invocation_from_thread_start(&serde_json::json!({
            "thread": {"id": "thread"},
            "serviceTier": "future-fast"
        }));
        let standard = actual_invocation_from_turn_start(&serde_json::json!({
            "turn": {"id": "turn"},
            "serviceTier": null
        }));

        assert_eq!(fast.service_tier.as_deref(), Some("future-fast"));
        assert_eq!(standard.service_tier.as_deref(), Some("standard"));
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
