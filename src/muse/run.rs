use super::dialog::{ask, dialog};
use super::{
    recovery::{Pending, State},
    *,
};
use crate::harness_adapters::HarnessStreamEvent;
use crate::log_redaction::redact_secrets;
use crate::{
    artifacts::{HarnessInvocationActual, StepUsageMetrics, TranscriptEvent},
    harness_adapters::{HarnessLiveAnswer, HarnessRequest, HarnessUserQuestion},
    muse_trust::{Consent, Policy, resolve},
    workflows::types::HarnessRole,
};
use anyhow::bail;
use camino::Utf8Path;
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::mpsc;
pub(super) type Rpc = Connection<BufReader<ChildStdout>, ChildStdin>;

#[async_trait::async_trait]
pub(crate) trait Chat: Send {
    fn stream(&mut self, event: HarnessStreamEvent) -> Result<()>;
    fn approval(&mut self, audit: crate::harness_adapters::approval::Resolution) -> Result<()>;
    fn verify_permissions(&self) -> Result<()>;
    fn verify_consent(&self) -> Result<()> {
        self.verify_permissions()
    }
    async fn opened(&mut self, id: &str) -> Result<()>;
    async fn sent(&mut self) -> Result<()>;
    async fn question(&mut self, question: HarnessUserQuestion) -> Result<HarnessLiveAnswer>;
    async fn delivery(&mut self, id: Uuid, status: crate::acp::Delivery) -> Result<()>;
    fn steer(&mut self) -> Option<&mut mpsc::UnboundedReceiver<crate::acp::Steer>>;
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    #[serde(skip)]
    pub stderr: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Uuid>,
    #[serde(skip)]
    pub streamed_reply: Option<(String, usize)>,
    pub question: Option<HarnessUserQuestion>,
    pub actual: HarnessInvocationActual,
    pub usage: StepUsageMetrics,
    pub records: Vec<crate::artifacts::RequestUsageRecord>,
}

pub(super) fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Missing MSP {key}"))
}

pub(crate) fn validate_workspace(req: &HarnessRequest) -> Result<()> {
    ensure!(
        req.image_attachments.is_empty(),
        "Muse image support is unverified. Remove images before submission."
    );
    let ws = &req.execution.workspace;
    let root = ws.workspace_writable_root.as_deref().unwrap_or(&req.cwd);
    ensure!(
        root.is_absolute()
            && root.is_dir()
            && req.cwd.is_dir()
            && req.cwd.canonicalize()?.starts_with(root.canonicalize()?),
        "Invalid Muse workspace"
    );
    crate::harness_adapters::approval::verify_workspace(root, &req.cwd)?;
    Ok(())
}

pub(crate) fn consent_approved(
    response: HarnessLiveAnswer,
    token: &str,
    action: &str,
) -> Result<bool> {
    let index = response.selected_index;
    let label = [action, "Cancel"]
        .get(index)
        .copied()
        .context("Invalid Muse permission choice")?;
    let answer = response.answer;
    ensure!(
        response.selected_indices.is_empty()
            && response.notes.is_none()
            && answer["index"] == index + 1
            && answer["acpRequest"] == token
            && answer.get("answer").is_none_or(|a| a == label)
            && answer.get("description").is_none_or(|d| d == "")
            && answer
                .as_object()
                .is_some_and(|obj| obj.keys().all(|key| matches!(
                    key.as_str(),
                    "index" | "answer" | "description" | "acpRequest"
                ))),
        "Invalid Muse permission response"
    );
    Ok(index == 0)
}

pub(crate) async fn consent(req: &HarnessRequest, host: Option<&mut dyn Chat>) -> Result<bool> {
    validate_workspace(req)?;
    let chat = host.is_some();
    let Some(request) = crate::muse_trust::missing(req, chat)? else {
        return Ok(true);
    };
    if !confirm(req, host, request.question()).await? {
        return Ok(false);
    }
    request.grant(req)?;
    Ok(true)
}

async fn confirm(
    req: &HarnessRequest,
    mut host: Option<&mut dyn Chat>,
    question: HarnessUserQuestion,
) -> Result<bool> {
    let action = question
        .options
        .first()
        .context("Missing Muse action")?
        .label
        .clone();
    let token = crate::acp::question_request_token(&question.question)
        .context("Missing Muse token")?
        .to_owned();
    let cancel = &req.execution.control.cancellation_token;
    let ask = async {
        if let Some(host) = host.as_mut() {
            return host.question(question).await;
        }
        super::dialog::workflow_question(req, question, &token).await
    };
    let answer = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(false),
        answer = ask => answer?,
    };
    if !consent_approved(answer, &token, &action)? || cancel.is_cancelled() {
        return Ok(false);
    }
    validate_workspace(req)?;
    // The chat directory may have acquired a different Git owner while the
    // question was open. Check it before granting access to the catalog root.
    if let Some(host) = host {
        host.verify_consent()?;
    }
    Ok(true)
}

async fn confirm_retry(req: &HarnessRequest, saved: &State, policy: &Policy) -> Result<()> {
    // A new sandbox grant can only apply to a fresh session with the same profile.
    let previous = Policy {
        unsandboxed: policy.unsandboxed,
        ..saved.policy.clone()
    };
    ensure!(
        previous == *policy
            && saved.model == req.options.model
            && saved.effort == req.options.effort,
        "Muse permissions or selection changed. Restore the original settings or retry the step explicitly."
    );
    let sandbox = if policy.unsandboxed {
        "Shell commands will run as your Windows account without Muse filesystem or network isolation."
    } else {
        "The Muse shell sandbox will be enabled."
    };
    let question = Consent::confirmation(
        format!(
            "Retry interrupted Muse step {}?\nThe previous turn may have made changes. Inspect the retained worktree before retrying.\nA fresh session will receive the step prompt again and keep existing edits. {sandbox}",
            redact_secrets(&req.step_id)
        ),
        "Retry in fresh session",
    );
    ensure!(confirm(req, None, question).await?, "Muse retry cancelled");
    ensure!(
        resolve(req, false)? == *policy,
        "Muse authorization changed"
    );
    Ok(())
}

pub(crate) async fn execute(
    req: &HarnessRequest,
    prompt: &str,
    plan: bool,
    mut chat: Option<&mut dyn Chat>,
) -> Result<Outcome> {
    let ws = &req.execution.workspace;
    let root = ws.workspace_writable_root.as_deref().unwrap_or(&req.cwd);
    if chat.is_none()
        && req.execution.control.muse_consent
        && req.execution.live_question_channels().is_some()
    {
        ensure!(consent(req, None).await?, "Muse permission cancelled");
    } else {
        validate_workspace(req)?;
    }
    ensure!(
        !req.execution.control.cancellation_token.is_cancelled(),
        "Muse launch cancelled"
    );
    let policy = resolve(req, chat.is_some())?;
    #[cfg(not(test))]
    let mut cmd = muse_command(&resolve_muse()?);
    #[cfg(test)]
    let fixture = crate::test_support::muse_fixture()?;
    #[cfg(test)]
    let mut cmd = muse_command(&fixture.1);
    ws.project_environment.apply_to_tokio_command(&mut cmd);
    cmd.env("MUSE_NO_AUTO_UPDATE", "1")
        .env("MUSE_LOGIN", "0")
        .current_dir(&req.cwd)
        .arg("serve");
    if policy.unsandboxed {
        cmd.arg("--disable-sandbox");
    }
    if !policy.write {
        cmd.arg("--disable-write");
    }
    if !policy.shell {
        cmd.arg("--disable-shell");
    }
    if policy.trusted {
        cmd.arg("--trust-workspace");
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_async_process_group(&mut cmd, ProcessTermination::ProcessTree);
    if let Some(host) = chat.as_ref() {
        host.verify_permissions()?;
    }
    let mut child = cmd.spawn().context("Muse launcher failed")?;
    let mut tree =
        AsyncProcessTree::attach(&child, "Muse execution", ProcessTermination::ProcessTree);
    let mut stderr = child.stderr.take().unwrap();
    let mut drain = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut retained = Vec::new();
        let mut buf = [0; 4096];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            retained.extend_from_slice(&buf[..n.min(65536 - retained.len())]);
        }
        let mut objects = crate::log_redaction::StderrObjects::default();
        let mut safe = objects.filter(&String::from_utf8_lossy(&retained));
        safe.push_str(objects.finish());
        redact_secrets(&safe)
    });
    let mut rpc = Connection::new(
        BufReader::new(child.stdout.take().unwrap()),
        child.stdin.take().unwrap(),
    );
    rpc.execution = true;
    let mut active = None;
    let result = tokio::select! {
        biased;
        _ = req.execution.control.cancellation_token.cancelled() => Err(anyhow::anyhow!("Muse cancelled")),
        _ = tokio::time::sleep(req.timeout), if !req.timeout.is_zero() => Err(anyhow::anyhow!("Muse turn timed out")),
        result = run(&mut rpc, req, root, policy, prompt, plan, &mut chat, &mut active) => result,
    };
    if let Some((id, turn)) = active {
        let _ = timeout(
            Duration::from_secs(2),
            rpc.call(
                "turn/interrupt",
                json!({"sessionId":id,"turnId":turn,"commandId":Uuid::now_v7()}),
            ),
        )
        .await;
    }
    let _ = timeout(Duration::from_secs(1), rpc.finish()).await;
    if matches!(
        timeout(Duration::from_secs(3), child.wait()).await,
        Ok(Ok(_))
    ) {
        tree.root_exited()?;
    } else {
        let _ = tree.terminate(&mut child, "Muse execution");
        let _ = timeout(Duration::from_secs(1), child.wait()).await;
    }
    let diagnostic = timeout(Duration::from_secs(1), &mut drain)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    drain.abort();
    match result {
        Ok(mut out) => {
            out.stderr = diagnostic;
            Ok(out)
        }
        Err(err) if !diagnostic.is_empty() => {
            // Failed executions have no HarnessResponse for the runner to flush.
            if let Some(path) = &req.execution.output.stderr_log_path {
                crate::harness_output::append_bytes_lossless(path, diagnostic.as_bytes())
                    .await
                    .with_context(|| format!("Saving Muse stderr after {err:#}"))?;
            }
            if let Some(tx) = &req.execution.output.event_sender {
                let _ = tx.send(HarnessStreamEvent::Stderr {
                    step_id: req.step_id.clone(),
                    chunk: diagnostic.clone(),
                });
            }
            Err(err.context(format!("Muse diagnostics: {diagnostic}")))
        }
        Err(err) => Err(err),
    }
}

async fn confirm_mode(rpc: &mut Rpc, session: &Value, mode_name: &str) -> Result<()> {
    let id = &session["sessionId"];
    let command = Uuid::now_v7();
    let response = rpc
        .call(
            "session/setApprovalMode",
            json!({"sessionId":id,"commandId":command,"mode":mode_name}),
        )
        .await?;
    let mode = &response["effectiveMode"];
    ensure!(
        response["commandId"] == json!(command)
            && response["status"] == "accepted"
            && mode["mode"] == mode_name
            && ((response["applyOutcome"] == "completed"
                && mode["source"] == "approvalReconfigure"
                && mode["lastCommandId"] == json!(command))
                || (response["applyOutcome"] == "noop"
                    && mode["mode"] == session["approvalMode"]["mode"]
                    && matches!(
                        mode["source"].as_str(),
                        Some("startup" | "replay" | "approvalReconfigure")
                    )
                    && mode["lastCommandId"] == session["approvalMode"]["lastCommandId"])),
        "Muse approval policy not confirmed"
    );
    Ok(())
}

async fn configure(
    rpc: &mut Rpc,
    session: &Value,
    req: &HarnessRequest,
    clear_effort: bool,
) -> Result<()> {
    let id = &session["sessionId"];
    if req.options.model.is_some() || req.options.effort.is_some() {
        let list = rpc.call("model/list", json!({"sessionId":id})).await?;
        let catalog = parse_catalog(&list, session)?;
        if let Some(effort) = &req.options.effort {
            let model = req
                .options
                .model
                .as_deref()
                .or(session["modelId"].as_str())
                .context("Unknown active Muse model")?;
            let entry = catalog
                .models
                .iter()
                .find(|m| m.value == model)
                .context("Missing Muse model")?;
            ensure!(
                entry.efforts.contains(effort),
                "Muse effort unavailable for {model}. Available: {:?}",
                entry.efforts
            );
        }
        if let Some(model) = &req.options.model {
            ensure!(
                catalog.models.iter().any(|m| m.value == *model),
                "Muse model {model} not available"
            );
            let command = Uuid::now_v7();
            let params = json!({
            "sessionId":id,"commandId":command,
            "model":{"modelId":model,"providerId":list["providerId"],"profileId":list["profileId"]}
            });
            let response = rpc.call("session/setModel", params).await?;
            let current = rpc.call("session/read", json!({"sessionId":id})).await?;
            ensure!(
                response["commandId"] == json!(command)
                    && response["status"] == "accepted"
                    && current["session"]["sessionId"] == *id
                    && current["session"]["modelId"] == *model,
                "Muse model not confirmed"
            );
        }
    }
    if req.options.effort.is_some() || clear_effort {
        let effort = &req.options.effort;
        let command = Uuid::now_v7();
        let response = rpc
            .call(
                "session/setReasoningEffort",
                json!({"sessionId":id,"commandId":command,"reasoningEffort":effort}),
            )
            .await?;
        ensure!(
            response["commandId"] == json!(command) && response["status"] == "accepted",
            "Muse effort not accepted"
        );
        rpc.call("session/read", json!({"sessionId":id})).await?;
        ensure!(
            rpc.events
                .iter()
                .rev()
                .find(|e| e["method"] == "session/reasoningEffortChanged"
                    && e["params"]["sessionId"] == *id)
                .is_some_and(|e| e["params"].get("reasoningEffort") == Some(&json!(effort))),
            "Muse effort not confirmed"
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run(
    rpc: &mut Rpc,
    req: &HarnessRequest,
    root: &Utf8Path,
    policy: Policy,
    prompt: &str,
    plan: bool,
    chat: &mut Option<&mut dyn Chat>,
    active: &mut Option<(String, String)>,
) -> Result<Outcome> {
    initialize(rpc).await?;
    let ws = &req.execution.workspace;
    let recovery = ws.muse_recovery.as_ref();
    let prompt_sha256 = crate::trust_store::sha256_hex(prompt.as_bytes());
    let mut old = None;
    let mut retry = None;
    if let Some(r) = recovery
        && r.path.try_exists()?
    {
        let mut saved = Recovery::load(&r.path)?;
        if !r.fresh
            && (!saved.complete
                || chat.is_some()
                || saved.attempt == req.execution.control.attempt
                || saved.result.is_none())
        {
            if chat.is_some()
                && req.harness_role != Some(HarnessRole::WorkflowAsk)
                && let Some(target) = &ws.catalog_root
            {
                saved.bind_chat_target(target);
            }
            ensure!(
                saved.workspace == root
                    && saved.cwd == req.cwd
                    && saved.target == ws.catalog_root
                    && saved.invocation == req.step_id,
                "Muse workspace or invocation changed. Retry explicitly or use /fresh."
            );
            // An interrupted turn without a pending question cannot be resumed safely.
            // Only the owning TUI can authorize a new submission here.
            if !saved.complete
                && saved.pending.is_none()
                && chat.is_none()
                && policy.write
                && req.execution.control.muse_consent
                && req.execution.live_question_channels().is_some()
            {
                confirm_retry(req, &saved, &policy).await?;
                retry = Some(saved);
            } else if saved.policy != policy {
                bail!("Muse restrictions changed. Retry explicitly or use /fresh.");
            } else if saved.complete && chat.is_none() {
                ensure!(
                    saved.model == req.options.model && saved.effort == req.options.effort,
                    "Muse selection changed. Retry explicitly."
                );
                let previous = saved
                    .prompt_sha256
                    .as_deref()
                    .context("Missing Muse prompt identity. Retry explicitly.")?;
                if policy.write {
                    saved.verify_snapshot()?;
                }
                let result = saved.result.context(
                    "Missing durable Muse result. Inspect the workspace and retry explicitly.",
                )?;
                // Structured repairs and queue clarifications can share the attempt.
                if previous == prompt_sha256 {
                    if let Some(audit) = &result.actual.approval {
                        req.execution.output.record_approval(audit);
                    }
                    return Ok(result);
                }
            } else {
                ensure!(
                    saved.complete || saved.pending.is_some(),
                    "Muse delivery uncertain. Inspect the workspace and retry explicitly."
                );
                if saved.pending.is_some() {
                    ensure!(
                        saved.model == req.options.model && saved.effort == req.options.effort,
                        "Pending Muse selection changed"
                    );
                    saved.verify_snapshot()?;
                }
                old = Some(saved);
            }
        }
    }
    let start = if let Some(saved) = &old {
        let read = rpc
            .call("session/read", json!({"sessionId":saved.session}))
            .await?;
        ensure!(
            saved.owns_session(&read["session"]),
            "Muse session ownership mismatch"
        );
        // A cold resume can itself append a branch observation. Check the
        // recorded head on the point-in-time read, before loading the session.
        let completed = saved.complete || saved.turn.is_none();
        if completed {
            ensure!(
                matches_completion(saved, &read) && read["viewCursor"] == saved.cursor,
                "Muse conversation advanced. Retry explicitly or use /fresh."
            );
        }
        let params =
            json!({"sessionId":saved.session,"commandId":Uuid::now_v7(),"history":"snapshot"});
        let resumed = rpc.call("session/resume", params).await?;
        if completed {
            ensure!(
                matches_completion(saved, &resumed),
                "Muse conversation changed during resume. Retry explicitly or use /fresh."
            );
            let head = string(&resumed, "viewCursor")?;
            if head != saved.cursor {
                let suffix = page_history(rpc, &saved.session, &saved.cursor, head).await?;
                ensure!(
                    suffix
                        .iter()
                        .all(|e| e["method"] == "session/branchChanged"),
                    "Unexpected Muse history during resume. Retry explicitly or use /fresh."
                );
            }
        }
        resumed
    } else {
        rpc.call(
            "session/start",
            json!({"workspaceRoot":root,"commandId":Uuid::now_v7(),"approvalMode":policy.mode}),
        )
        .await?
    };
    let session = &start["session"];
    let id = string(session, "sessionId")?;
    ensure!(
        session["workspaceRoot"].as_str().map(Utf8Path::new) == Some(root)
            && retry.as_ref().is_none_or(|s| id != s.session)
            && old.as_ref().map_or_else(
                || session["forkedFrom"].is_null(),
                |s| s.owns_session(session)
            )
            && session["sideFrom"].is_null(),
        "Mismatched Muse session"
    );
    let mut state = old.unwrap_or_else(|| State {
        version: if chat.is_some() && req.harness_role != Some(HarnessRole::WorkflowAsk) {
            State::OWNER_BOUND_CHAT
        } else {
            1
        },
        owner: recovery.map(|r| r.path.clone()).unwrap_or_default(),
        workspace: root.to_owned(),
        cwd: req.cwd.clone(),
        target: ws.catalog_root.clone(),
        invocation: req.step_id.clone(),
        policy: policy.clone(),
        session: id.into(),
        cursor: String::new(),
        command: None,
        turn: None,
        complete: false,
        result: None,
        attempt: req.execution.control.attempt,
        prompt_sha256: Some(prompt_sha256),
        model: None,
        effort: None,
        forked_from: None,
        turn_cursor: None,
        activity: Default::default(),
        pending: None,
        clarification: false,
        head: None,
        index: None,
        edits: None,
    });
    let head = string(&start, "viewCursor")?;
    let mut continuing = state.pending.is_some() && state.turn.is_some();
    if continuing {
        ensure!(
            session["status"] == "running"
                && session["activeTurnId"] == json!(state.turn)
                && start["lastTurn"]["turnId"] != json!(state.turn)
                && start["pendingRequests"]
                    .as_array()
                    .is_some_and(|requests| !requests.is_empty()),
            "Muse request expired or turn ended. Inspect the saved question and retry interactively."
        );
    } else {
        ensure!(
            session["status"] == "idle" && session.get("activeTurnId") == Some(&Value::Null),
            "Unexpected active Muse turn"
        );
        if state.cursor != head {
            state.cursor = head.into();
            // A verified resume can advance the branch even if configuration
            // fails before we submit the next turn.
            if state.complete || state.pending.is_some() {
                state.save()?;
            }
        }
    }
    let mut audit = policy.audit();
    if let Err(e) = confirm_mode(rpc, session, &policy.mode).await {
        if policy.mode != "onRequest" {
            return Err(e);
        }
        confirm_mode(rpc, session, "promptUnmatched").await?;
        audit.effective = crate::harness_adapters::ApprovalPolicy::Auto;
        audit.provider_setting = "promptUnmatched".into();
        let reason = "Muse Native Auto could not be confirmed. Using conservative approval";
        if chat.is_some() {
            audit.add_reason(reason);
        } else {
            audit.reason = Some(reason.into());
        }
    }
    req.execution.output.record_approval(&audit);
    if let Some(host) = chat.as_mut() {
        host.approval(audit.clone())?;
    }
    if continuing {
        let history = turn_history(rpc, &state, &start).await?;
        super::dialog::resume_pending(rpc, &state, &start).await?;
        // Use the live revision and cursor checks before handling the pending request.
        for event in history.into_iter().rev() {
            rpc.events.push_front(event);
        }
    } else {
        configure(
            rpc,
            session,
            req,
            state.effort.is_some() && req.options.effort.is_none(),
        )
        .await?;
        state.model = req.options.model.clone();
        state.effort = req.options.effort.clone();
    }
    let mut out = Outcome::default();
    out.actual.approval = Some(audit);
    out.actual.effort = start["history"]["snapshot"]["state"]["reasoningEffort"]["reasoningEffort"]
        .as_str()
        .map(str::to_owned);
    out.actual.thread_id = Some(id.into());
    out.actual.provider = Some(format!("muse/{}", string(session, "providerId")?));
    let mut text = prompt.to_owned();
    if !continuing && let Some(p) = state.pending.take() {
        let answer = p.answer.as_ref().context("Missing Muse Plan answer")?;
        text = format!(
            "User answer to the prior planning question: {}. Continue the interview or return the complete <forgra_plan>.",
            p.plan_answer(answer)?
        );
    }
    let mut opening = chat.is_some();
    loop {
        ensure!(
            resolve(req, chat.is_some())? == policy,
            "Muse authorization changed"
        );
        if opening && let Some(host) = chat.as_mut() {
            host.verify_permissions()?;
            host.opened(id).await?;
            opening = false;
        }
        if !continuing {
            let command = Uuid::now_v7();
            state.command = Some(command);
            state.complete = false;
            state.result = None;
            state.attempt = req.execution.control.attempt;
            state.turn_cursor = Some(state.cursor.clone());
            state.turn = None;
            if let Some(previous) = retry.take() {
                previous.archive_for_retry()?;
            }
            state.save()?;
            let params = json!({
            "sessionId":id,"commandId":command,
            "input":[{"type":"text","text":text}]
            });
            let ack = rpc.call("turn/start", params).await?;
            ensure!(
                ack["status"] == "accepted"
                    && ack["commandId"] == json!(command)
                    && ack["startedNewTurn"] == true
                    && ack["disposition"] == "started",
                "Muse turn was not started"
            );
            state.turn = Some(string(&ack, "turnId")?.into());
            state.save()?;
            if let Some(host) = chat.as_mut() {
                host.sent().await?;
            }
        }
        continuing = false;
        let turn = state.turn.clone().context("Missing Muse turn")?;
        *active = Some((id.into(), turn.clone()));
        out.actual.turn_id = Some(turn.clone());
        let mut items = Items::default();
        out.images.clear();
        out.streamed_reply = None;
        loop {
            let idle = req.execution.idle_recovery.policy;
            let event = tokio::select! {
                event = rpc.event() => event?,
                _ = tokio::time::sleep(idle.idle_timeout), if idle.enabled() => {
                    bail!("Muse stopped reporting activity. Inspect the retained workspace before retrying.")
                }
                Some(input) = async {
                    match chat.as_mut().and_then(|h| h.steer()) {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    use crate::acp::Delivery;
                    let host = chat.as_mut().context("Missing Muse chat")?;
                    let authorized = || resolve(req, true).is_ok_and(|current| current == policy);
                    if !input.images.is_empty() || !authorized() {
                        host.delivery(input.id, Delivery::NotSent).await?;
                        continue;
                    }
                    host.delivery(input.id, Delivery::Dispatched).await?;
                    // Recheck both the chat directory and the grant after saving dispatch.
                    if host.verify_permissions().is_err() || !authorized() {
                        host.delivery(input.id, Delivery::NotSent).await?;
                        continue;
                    }
                    let command = Uuid::now_v7();
                    state.command = Some(command);
                    state.save()?;
                    let params = json!({
                        "commandId":command, "sessionId":id, "expectedTurnId":turn,
                        "input":[{"type":"text","text":input.prompt}]
                    });
                    let result = rpc.call("turn/steer", params).await;
                    let accepted = result.as_ref().is_ok_and(|a| a["status"] == "accepted"
                        && a["commandId"] == json!(command) && a["turnId"] == turn);
                    host.delivery(input.id, if accepted { Delivery::Accepted } else { Delivery::Unconfirmed }).await?;
                    continue;
                }
            };
            let p = &event["params"];
            if let Some(s) = p.get("sessionId") {
                ensure!(s == id, "Foreign Muse session event");
            }
            let method = string(&event, "method")?;
            if method == "view/gap" {
                ensure!(p["sessionId"] == id, "Missing Muse gap owner");
                let after = p["after"]
                    .as_str()
                    .or(state.turn_cursor.as_deref())
                    .unwrap_or(&state.cursor);
                let missing = page_history(rpc, id, after, string(p, "next")?).await?;
                for message in missing.into_iter().rev() {
                    rpc.events.push_front(message);
                }
                continue;
            }
            if let Some(c) = p["viewCursor"].as_str() {
                if !matches!(method, "approval/request" | "userInput/request")
                    && !items.seen.insert((method.to_owned(), c.to_owned()))
                {
                    continue;
                }
                state.cursor = c.into();
            }
            match method {
                "approval/request" | "userInput/request" | "approval/updated" => {
                    if let Some(q) = dialog(rpc, req, chat, &mut state, &event).await? {
                        out.question = Some(q);
                        *active = None;
                        return Ok(out);
                    }
                }
                "turn/unqueued" | "session/closed" | "session/modelRouteUnserved" => {
                    bail!("Muse execution interrupted by {method}")
                }
                "turn/completed" => {
                    ensure!(
                        p["sessionId"] == id
                            && p["turnId"] == turn
                            && p["terminal"] == "completed"
                            && state.pending.is_none(),
                        "Muse turn failed, cancelled or mismatched"
                    );
                    *active = None;
                    break;
                }
                "item/completed"
                | "item/started"
                | "item/updated"
                | "item/delta"
                | "session/todoListChanged"
                | "session/tokenUsage"
                | "session/contextUsage"
                | "session/modelChanged"
                | "session/reasoningEffortChanged" => {
                    ensure!(p["sessionId"] == id, "Missing Muse event owner");
                    let completed = method == "item/completed" && items.observe(p, &turn)?;
                    if let Some(store) = &req.execution.output.images
                        && method.starts_with("item/")
                    {
                        let markdown = chat.is_some()
                            || req.output_format
                                == crate::workflows::types::StepArtifactFormat::Markdown;
                        for event in items
                            .images(method, p, &turn, completed, markdown, plan, store, &mut out)?
                        {
                            if let Some(host) = chat.as_mut() {
                                host.stream(HarnessStreamEvent::SemanticTranscript {
                                    step_id: req.step_id.clone(),
                                    event,
                                })?;
                            } else {
                                emit_workflow_event(req, event);
                            }
                        }
                    }
                    state
                        .activity
                        .observe(method, p, &turn, &mut out, req, chat)?;
                }
                _ => {}
            }
        }
        out.text = match items.retained.take() {
            Some(body) => body,
            None => items.finish()?,
        };
        state.activity = Default::default();
        if let Some(last) = out.records.last_mut() {
            last.effective_effort = out.actual.effort.clone();
        }
        if plan {
            use crate::harness_adapters::acp_workflow::plan::{Reply, classify};
            match classify(&out.text) {
                Reply::Plan(body) => out.text = body.into(),
                Reply::Ambiguous => {
                    ensure!(
                        !state.clarification,
                        "Unclear Muse Plan after clarification. Retry Plan explicitly."
                    );
                    state.clarification = true;
                    text = "Ask the next blocking question or return the complete Markdown inside <forgra_plan>...</forgra_plan>.".into();
                    continue;
                }
                Reply::Question(mut q) => {
                    q.kind = crate::harness_adapters::HarnessQuestionKind::MuseInput {
                        other_index: q.kind.other_option_index(),
                        multi: false,
                    };
                    state.turn = None;
                    let pending = Pending {
                        identity: turn,
                        question: q,
                        choices: vec![],
                        answer: None,
                        submitted: None,
                    };
                    if let Some(answer) = ask(req, chat, &mut state, pending).await? {
                        text = format!(
                            "User answer: {}. Continue planning.",
                            state
                                .pending
                                .as_ref()
                                .context("Missing Muse Plan question")?
                                .plan_answer(&answer)?
                        );
                        state.pending = None;
                        continue;
                    }
                    out.question = state.pending.map(|p| p.question);
                    return Ok(out);
                }
            }
        }
        if chat.is_none() && req.output_format == crate::workflows::types::StepArtifactFormat::Json
        {
            out.prepare_json(req);
        }
        state.complete = true;
        if chat.is_none() && !state.owner.as_str().is_empty() {
            if policy.write {
                state.snapshot()?;
            }
            let mut result = out.clone();
            result.text = redact_secrets(&result.text);
            state.result = Some(result);
        }
        state.save()?;
        if let Some(sender) = &req.execution.output.event_sender {
            let _ = sender.send(crate::harness_adapters::HarnessStreamEvent::Selection {
                step_id: req.step_id.clone(),
                evidence: Box::new(crate::artifacts::SelectionEvidence {
                    provider: Some(req.harness.real_kind()),
                    turn: state.turn.clone(),
                    model: out.actual.model.clone(),
                    model_id: out.actual.model.clone(),
                    effort: out.actual.effort.clone(),
                    managed: req.options.effort.is_none(),
                    ..Default::default()
                }),
            });
        }
        return Ok(out);
    }
}

fn emit_workflow_event(req: &HarnessRequest, event: TranscriptEvent) {
    if let Some(sender) = &req.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::SemanticTranscript {
            step_id: req.step_id.clone(),
            event,
        });
    }
}

impl Outcome {
    fn prepare_json(&mut self, req: &HarnessRequest) {
        if !self.text.contains("![") && !self.text.contains("\\u") {
            return;
        }
        let Some(store) = &req.execution.output.images else {
            return;
        };
        let Some(mut value) = crate::acp::parse_json_output(&self.text) else {
            return;
        };
        let validate = |value: &mut Value| match &req.execution.output.muse_validation {
            Some(validation) => validation.validate(req, value),
            None => crate::artifacts::validate_json(value, &req.output_schema),
        };
        // Leave invalid responses to the runner's usual repair path.
        if validate(&mut value).is_err() {
            return;
        }
        let mut events = vec![];
        store.prose(&mut value, &mut events);
        if !events.is_empty() && validate(&mut value).is_ok() {
            self.text = value.to_string();
            self.images.extend(
                events
                    .iter()
                    .filter_map(crate::tui::image_history::reference),
            );
        }
    }
}

#[derive(Default)]
struct Items {
    retained: Option<String>,
    streams: std::collections::HashMap<String, MessageStream>,
    buffered: usize,
    seen: std::collections::HashSet<(String, String)>,
    messages: Vec<(String, u64, String)>,
}

#[derive(Default)]
struct MessageStream {
    text: String,
    final_answer: bool,
    closed: bool,
    revision: Option<u64>,
    published: Option<(String, usize)>,
}

impl Items {
    // Only started assistant items own delta buffers. These are transient,
    // separate from the redacted progress notice and the recovery checkpoint.
    #[allow(clippy::too_many_arguments)]
    fn images(
        &mut self,
        method: &str,
        params: &Value,
        turn: &str,
        completed: bool,
        markdown: bool,
        plan: bool,
        store: &crate::tui::image_history::ImageStore,
        out: &mut Outcome,
    ) -> Result<Vec<TranscriptEvent>> {
        let item = &params["item"];
        let done = method == "item/completed"
            || (method == "item/updated"
                && matches!(
                    item["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                ));
        let mut terminal_text = String::new();
        let stream = if method == "item/delta" {
            if params.get("turnId").is_some_and(|t| t != turn)
                || params.get("field").is_some_and(|f| f != "text")
            {
                return Ok(vec![]);
            }
            let Some(stream) = self.streams.get_mut(string(params, "itemId")?) else {
                return Ok(vec![]);
            };
            let delta = params["delta"].as_str().unwrap_or_default();
            if stream.closed {
                return Ok(vec![]);
            }
            if self.buffered.saturating_add(delta.len())
                > crate::tui::image_history::MAX_STREAM_BYTES
            {
                // Never join the next delta across a missing fragment.
                self.buffered -= stream.text.len();
                stream.text = String::new();
                stream.closed = true;
                return Ok(vec![]);
            }
            self.buffered += delta.len();
            stream.text.push_str(delta);
            if !delta.contains('\n') {
                return Ok(vec![]);
            }
            stream
        } else {
            if item["kind"] != "agentMessage" || item["turnId"] != turn {
                return Ok(vec![]);
            }
            let id = string(item, "itemId")?;
            let revision = item["revision"]
                .as_u64()
                .context("Missing Muse item revision")?;
            let stream = self.streams.entry(id.into()).or_default();
            if stream.revision.is_some_and(|r| r >= revision) && !completed {
                return Ok(vec![]);
            }
            stream.revision = Some(revision);
            stream.final_answer = item["messagePhase"] == "finalAnswer";
            if done {
                stream.closed = true;
                self.buffered -= stream.text.len();
                terminal_text = std::mem::take(&mut stream.text);
                // A terminal update can close progress, but only the native
                // completed item establishes final-answer evidence.
                if item["status"] != "completed" || (stream.final_answer && !completed) {
                    return Ok(vec![]);
                }
            } else if let Some(text) = item["text"].as_str() {
                self.buffered -= stream.text.len();
                stream.text.clear();
                stream.closed = self.buffered.saturating_add(text.len())
                    > crate::tui::image_history::MAX_STREAM_BYTES;
                if !stream.closed {
                    stream.text.push_str(text);
                    self.buffered += text.len();
                }
            }
            stream
        };
        if stream.final_answer && !markdown {
            return Ok(vec![]);
        }
        let final_answer = stream.final_answer;
        let joined;
        let source = if completed {
            if out.streamed_reply.is_none()
                && !self.messages.iter().any(|(_, _, s)| s.contains("!["))
            {
                return Ok(vec![]);
            }
            joined = joined_messages(&self.messages);
            joined.as_str()
        } else if done {
            item["text"].as_str().unwrap_or(&terminal_text)
        } else {
            if !stream.text.contains("![") {
                return Ok(vec![]);
            }
            if final_answer && !self.messages.is_empty() {
                // All final items share one reply and one placement key. A
                // streaming successor must retain the completed prefix too.
                let mut prefix = joined_messages(&self.messages);
                prefix.push('\n');
                prefix.push_str(&stream.text);
                joined = prefix;
                joined.as_str()
            } else {
                stream.text.as_str()
            }
        };
        let redact: fn(&str) -> String = if final_answer {
            redact_secrets
        } else {
            crate::log_redaction::redact_transcript_text
        };
        let published = if final_answer {
            &mut out.streamed_reply
        } else {
            &mut stream.published
        };
        if !source.contains("![") && published.is_none() {
            return Ok(vec![]);
        }
        let key = published
            .as_ref()
            .map_or_else(|| Uuid::new_v4().to_string(), |(k, _)| k.clone());
        let wrapped = plan && final_answer && source.trim_start().starts_with("<forgra_plan>");
        let body = if wrapped {
            let inner = source.trim_start().strip_prefix("<forgra_plan>").unwrap();
            if done {
                inner
                    .trim_end()
                    .strip_suffix("</forgra_plan>")
                    .unwrap_or(inner)
                    .trim_matches(['\r', '\n'])
            } else {
                inner.trim_start_matches(['\r', '\n'])
            }
        } else {
            source
        };
        let capture = if done {
            if !body.contains("![") {
                store.clear_message(key.clone());
            }
            store.capture_markdown(key.clone(), body, Some(redact))
        } else if let Some((_, capture)) = store.progress(&key, body, Some(redact)) {
            capture
        } else {
            return Ok(vec![]);
        };
        if !final_answer && capture.events.is_empty() && published.is_none() {
            return Ok(vec![]);
        }
        let (key, revision) = published.get_or_insert((key, 0));
        *revision += 1;
        let message = TranscriptEvent::tool_output(
            Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
            None,
            redact(&capture.text),
        )
        .with_item_id(Some(key.clone()))
        .with_status(Some(revision.to_string()));
        if completed {
            out.images = capture.current;
            self.retained = Some(
                if wrapped && source.trim_end().ends_with("</forgra_plan>") {
                    format!("<forgra_plan>{}</forgra_plan>", capture.text)
                } else if wrapped {
                    // A missing close tag must still fail Plan classification.
                    format!("<forgra_plan>{}", capture.text)
                } else {
                    capture.text
                },
            );
        }
        Ok(std::iter::once(message).chain(capture.events).collect())
    }

    fn observe(&mut self, p: &Value, turn: &str) -> Result<bool> {
        let i = &p["item"];
        if i["kind"] != "agentMessage" || i["messagePhase"] != "finalAnswer" {
            return Ok(false);
        }
        ensure!(
            i["turnId"] == turn && i["status"] == "completed",
            "Foreign or incomplete Muse message"
        );
        let id = string(i, "itemId")?;
        let rev = i["revision"].as_u64().context("Missing Muse revision")?;
        let body = string(i, "text")?;
        if let Some((_, last, text)) = self.messages.iter_mut().find(|m| m.0 == id) {
            ensure!(rev != *last || body == text, "Conflicting Muse revision");
            if rev <= *last {
                return Ok(false);
            }
            *last = rev;
            *text = body.into();
        } else {
            self.messages.push((id.into(), rev, body.into()));
        }
        Ok(true)
    }
    fn finish(&self) -> Result<String> {
        ensure!(
            !self.messages.is_empty(),
            "Muse completed without final assistant content"
        );
        Ok(joined_messages(&self.messages))
    }
}

fn joined_messages(messages: &[(String, u64, String)]) -> String {
    messages
        .iter()
        .map(|(_, _, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn matches_completion(state: &State, view: &Value) -> bool {
    // A Markdown Plan question is the final message of an already ended turn.
    let turn = state
        .turn
        .as_deref()
        .or_else(|| state.pending.as_ref().map(|p| p.identity.as_str()));
    matches!(
        view["session"]["status"].as_str(),
        Some("idle" | "notLoaded")
    ) && view["session"]["activeTurnId"].is_null()
        && view["pendingRequests"] == json!([])
        && turn.is_some_and(|id| view["lastTurn"]["turnId"] == id)
        && view["lastTurn"]["terminal"] == "completed"
}

async fn turn_history(rpc: &mut Rpc, state: &State, start: &Value) -> Result<Vec<Value>> {
    let turn = state.turn.as_deref().context("Missing Muse turn")?;
    let history = &start["history"];
    let head = string(start, "viewCursor")?;
    let folded = match string(history, "mode")? {
        "inline" => Some(&history["items"]),
        "snapshot" | "anchoredSnapshot" if history["snapshot"]["schemaVersion"] == 1 => {
            ensure!(
                history["snapshot"]["viewCursor"] == head,
                "Mismatched Muse snapshot cursor"
            );
            Some(&history["snapshot"]["state"]["items"])
        }
        _ => None,
    };
    let mut replay = Vec::new();
    if let Some(items) = folded {
        for item in items.as_array().context("Missing Muse history items")? {
            if item["turnId"] != turn {
                continue;
            }
            ensure!(item["truncated"] != true, "Truncated Muse history item");
            let method = if item["status"] == "completed" {
                "item/completed"
            } else {
                "item/updated"
            };
            replay.push(json!({"method":method,"params":{"sessionId":state.session,"item":item}}));
        }
    }
    // Snapshot counters cover the whole session. Recover individual calls
    // from the turn's exclusive start anchor, never from cumulative totals.
    let after = state
        .turn_cursor
        .as_deref()
        .context("Missing Muse turn anchor")?;
    for event in page_history(rpc, &state.session, after, head).await? {
        let p = &event["params"];
        let include = match string(&event, "method")? {
            "item/started" | "item/updated" | "item/completed" => p["item"]["turnId"] == turn,
            "session/tokenUsage" => p["turnId"] == turn,
            "session/contextUsage" | "session/modelChanged" | "session/reasoningEffortChanged" => {
                true
            }
            _ => false,
        };
        if include {
            replay.push(event);
        }
    }
    Ok(replay)
}

async fn page_history(rpc: &mut Rpc, id: &str, after: &str, next: &str) -> Result<Vec<Value>> {
    let mut cursor = after.to_owned();
    let mut missing = vec![];
    for _ in 0..64 {
        let params = json!({
            "sessionId": id, "cursor": cursor, "direction": "forward",
            "limit": 100, "maxBytes": 786432
        });
        let page = rpc.call("view/page", params).await?;
        let mut reached_next = false;
        for event in page["events"]
            .as_array()
            .context("Invalid Muse history page")?
        {
            let p = &event["params"];
            let position = string(p, "viewCursor")?;
            if reached_next && position != next {
                break;
            }
            ensure!(
                p["sessionId"] == id
                    && p["item"]["truncated"] != true
                    && event["method"] != "view/gap",
                "Foreign or truncated Muse history"
            );
            missing.push(event.clone());
            // A status change and the terminal event may share a cursor.
            reached_next = position == next;
        }
        if reached_next {
            return Ok(missing);
        }
        let anchor = string(&page, "nextCursor").context("Muse gap boundary unavailable")?;
        ensure!(anchor != cursor, "Muse paging stalled");
        cursor = anchor.into();
    }
    bail!("Muse history exceeds recovery limit")
}

async fn initialize(rpc: &mut Rpc) -> Result<()> {
    let init = rpc
        .call(
            "initialize",
            json!({
                "clientInfo":{"name":"forgra","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"userInputDialogs":true}
            }),
        )
        .await?;
    validate_host(&init, "durable")?;
    rpc.initialized().await
}

// Fork only completed conversations. This host copies history and never
// submits input. The first child turn verifies its own grants and selections.
pub(crate) async fn fork(
    source: &Utf8Path,
    dest: &Utf8Path,
    root: &Utf8Path,
    id: &str,
) -> Result<()> {
    let mut state = Recovery::load(source)?;
    let (target, _) = crate::git::GitRepo::verified_chat_location(root)?;
    state.bind_chat_target(&target);
    ensure!(
        state.complete
            && state.session == id
            && state.workspace == root
            && state.cwd == root
            && state.invocation == "chat"
            && state.target == Some(target)
            && !dest.try_exists()?,
        "Invalid Muse fork owner"
    );
    #[cfg(not(test))]
    let mut cmd = muse_command(&resolve_muse()?);
    #[cfg(test)]
    let fixture = crate::test_support::muse_fixture()?;
    #[cfg(test)]
    let mut cmd = muse_command(&fixture.1);
    cmd.current_dir(root)
        .args(["serve", "--disable-write", "--disable-shell"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    configure_async_process_group(&mut cmd, ProcessTermination::ProcessTree);
    let mut child = cmd.spawn()?;
    let mut tree = AsyncProcessTree::attach(&child, "Muse fork", ProcessTermination::ProcessTree);
    let mut rpc = Connection::new(
        BufReader::new(child.stdout.take().unwrap()),
        child.stdin.take().unwrap(),
    );
    let result = async {
        initialize(&mut rpc).await?;
        let read = rpc.call("session/read", json!({"sessionId":id})).await?;
        ensure!(
            state.owns_session(&read["session"])
                && matches_completion(&state, &read)
                && read["viewCursor"] == state.cursor,
            "Muse fork parent changed"
        );
        let command = Uuid::now_v7();
        let fork = rpc
            .call(
                "session/fork",
                json!({"sessionId":id,"commandId":command,"excludeItems":true}),
            )
            .await?;
        let session = &fork["session"];
        let child = string(session, "sessionId")?;
        ensure!(
            child != id
                && session["forkedFrom"]["sessionId"] == id
                && session["forkedFrom"]["commandId"] == json!(command)
                && session["workspaceRoot"].as_str().map(Utf8Path::new) == Some(root)
                && session["status"] == "idle"
                && session["forkedFrom"]["isRewind"] != true
                && fork["pendingRequests"] == json!([]),
            "Mismatched Muse fork"
        );
        confirm_mode(&mut rpc, session, "promptUnmatched").await?;
        state.session = child.into();
        state.forked_from = Some((id.into(), command));
        state.cursor = rpc
            .events
            .iter()
            .rev()
            .find(|event| {
                event["params"]["sessionId"] == child
                    && event["method"] == "session/approvalModeChanged"
            })
            .map(|event| string(&event["params"], "viewCursor"))
            .transpose()?
            .unwrap_or(string(&fork, "viewCursor")?)
            .into();
        state.owner = dest.to_owned();
        state.result = None;
        state.command = Some(command);
        state.turn_cursor = None;
        state.save()
    }
    .await;
    let _ = timeout(Duration::from_secs(1), rpc.finish()).await;
    if matches!(
        timeout(Duration::from_secs(3), child.wait()).await,
        Ok(Ok(_))
    ) {
        tree.root_exited()?;
    } else {
        let _ = tree.terminate(&mut child, "Muse fork");
        let _ = timeout(Duration::from_secs(1), child.wait()).await;
    }
    result
}

#[test]
fn muse_consent_requires_one_matching_live_choice() {
    let consent_approved =
        |answer, token: &str| consent_approved(answer, token, "Grant permission");
    let grant = || HarnessLiveAnswer {
        selected_index: 0,
        selected_indices: vec![],
        notes: None,
        answer: json!({"index":1, "acpRequest":"current", "answer":"Grant permission"}),
    };
    assert!(consent_approved(grant(), "current").unwrap());
    assert!(consent_approved(grant(), "stale").is_err());
    let mut multi = grant();
    multi.selected_indices = vec![0, 1];
    let mut text = grant();
    text.notes = Some("approve".into());
    let mut mismatch = grant();
    mismatch.selected_index = 1;
    let mut unsupported = grant();
    unsupported.selected_index = usize::MAX;
    for invalid in [multi, text, mismatch, unsupported] {
        assert!(consent_approved(invalid, "current").is_err());
    }
    for (key, value) in [
        ("answer", json!("Cancel")),
        ("notes", json!("approve")),
        ("indices", json!([1, 2])),
        ("index", json!(3)),
    ] {
        let mut invalid = grant();
        invalid.answer[key] = value;
        assert!(consent_approved(invalid, "current").is_err());
    }
}

#[test]
fn image_history_muse_streaming_successor_preserves_completed_prefix() -> Result<()> {
    let (_dir, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = crate::tui::image_history::tests::execution(&root, "ask");
    let mut items = Items::default();
    let mut out = Outcome::default();
    let mut observe = |id: &str, body: &str, done: bool| -> Result<_> {
        let (method, status, rev) = if done {
            ("item/completed", "completed", 2)
        } else {
            ("item/started", "running", 1)
        };
        let params = json!({"item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
            "itemId":id,"revision":rev,"text":body,"status":status}});
        let completed = done && items.observe(&params, "t")?;
        items.images(
            method, &params, "t", completed, true, false, &store, &mut out,
        )
    };
    let first = observe("a", &chart, true)?;
    let id = crate::tui::image_history::reference(&first[1]).unwrap();
    let second = format!("Second {}\n\n", chart.replace("chart", "other"));
    let progress = observe("b", &second, false)?;
    assert!(progress[0].body().contains(&id.to_string()));
    assert!(store.metadata(vec![id])?.iter().any(|m| m.id == id));
    let completed = observe("b", &second, true)?;
    assert!(
        completed
            .iter()
            .all(|e| crate::tui::image_history::reference(e).is_none())
    );
    assert_eq!(out.images[0], id);
    Ok(())
}
