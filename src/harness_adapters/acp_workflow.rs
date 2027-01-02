pub(crate) mod plan;

use super::*;
use crate::acp::{self, AcpDialog, DialogAnswer, Host, PendingAnswer, PromptAction, Session};
use crate::artifacts::{
    ArtifactStore, TranscriptEvent, encode_transcript_event, read_json, write_json,
};
use crate::git::GitRepo;
use crate::harness_output::BufferedLogWriter;
use crate::workflows::types::{
    HarnessKind, HarnessRole, PermissionPosture, StepArtifactFormat, UserQuestionOption,
};
use anyhow::{Context, Result, bail};
use camino::Utf8PathBuf;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error(
    "This ACP permission requires live review. Retry the task step in the TUI to review the action."
)]
pub(crate) struct LiveAcpPermissionRequired;

#[derive(Debug, thiserror::Error)]
#[error(
    "The ACP agent returned neither a completed <forgra_plan> nor a clear question after clarification. Retry the Plan step to continue."
)]
pub(crate) struct AmbiguousAcpPlan;

#[derive(Clone, Debug)]
pub struct AcpRecovery {
    pub(crate) path: Utf8PathBuf,
    pub(crate) answer: Option<(String, Value)>,
    pub(crate) fresh: bool,
}

impl AcpRecovery {
    pub(crate) fn validate_record(path: &camino::Utf8Path) -> Result<Option<HarnessKind>> {
        if path.as_str().ends_with(".session.json") {
            Ok(read_json::<Session>(path)?.provider)
        } else if path.as_str().ends_with(".answer.json") {
            read_json::<QueueAnswer>(path)?;
            Ok(None)
        } else {
            Ok(read_json::<Pause>(path)?.provider)
        }
    }

    pub(crate) fn continues_in_workspace(
        store: &ArtifactStore,
        step: &str,
        cwd: &camino::Utf8Path,
    ) -> Result<bool> {
        Self::continues_invocation(store, step, step, cwd)
    }
    pub(crate) fn continues_invocation(
        store: &ArtifactStore,
        step: &str,
        invocation: &str,
        cwd: &camino::Utf8Path,
    ) -> Result<bool> {
        let path = Self::path(store, step);
        let Some(pause) = Self::active_pause(&path, false)? else {
            return Ok(false);
        };
        if pause.step != invocation {
            return Ok(false);
        }
        if pause.workspace != cwd {
            return Err(anyhow::anyhow!(
                "ACP workspace changed. Use Retry to start a fresh request."
            ))
            .context(approval::ApprovalStop);
        }
        Ok(true)
    }

    fn active_pause(path: &camino::Utf8Path, fresh: bool) -> Result<Option<Pause>> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let mut pause: Pause = read_json(path)?;
        if fresh && !pause.completed {
            pause.completed = true;
            write_json(path, &pause)?;
        }
        Ok((!pause.completed).then_some(pause))
    }

    pub(crate) fn for_harness(
        harness: HarnessKind,
        store: &ArtifactStore,
        step: &str,
        retry: Option<&str>,
    ) -> Result<Option<Self>> {
        let fresh = retry == Some(step);
        if harness.is_acp() {
            return Self::for_step(store, step, fresh).map(Some);
        }
        if fresh {
            // A replacement provider will never enter the ACP adapter.
            Self::active_pause(&Self::path(store, step), true)?;
        }
        Ok(None)
    }

    pub(crate) fn path(store: &ArtifactStore, step: &str) -> Utf8PathBuf {
        store
            .root()
            .join(format!("acp-{:x}.json", Sha256::digest(step.as_bytes())))
    }

    pub(crate) fn validate_step_answer(
        store: &ArtifactStore,
        step: &str,
        kind: Option<HarnessQuestionKind>,
        question: &str,
        answer: Value,
        rejected_form: impl FnOnce(&Value) -> Result<()>,
    ) -> Result<Value> {
        if !kind.is_some_and(HarnessQuestionKind::is_acp) {
            anyhow::ensure!(
                acp::dialog_selection(&answer).is_none(),
                "This ACP request is no longer pending"
            );
            return Ok(answer);
        }
        let pause: Pause = read_json(Self::path(store, step))?;
        anyhow::ensure!(
            pause.question == question && !pause.consumed && !pause.completed,
            "This ACP request is no longer pending"
        );
        pause.validate_answer_with(answer, rejected_form)
    }

    pub(crate) fn record_queue_answer(
        path: &camino::Utf8Path,
        question: &str,
        answer: &str,
    ) -> Result<()> {
        if !path.try_exists()? {
            return Ok(());
        }
        let pause: Pause = read_json(path)?;
        if pause.completed
            || !question
                .strip_prefix(&pause.question)
                .is_some_and(|rest| rest.starts_with('\n'))
        {
            return Ok(());
        }
        let value = serde_json::from_str(answer).unwrap_or_else(|_| Value::String(answer.into()));
        let value = pause.validate_answer(value)?;
        let receipt = QueueAnswer {
            question: pause.question,
            raw: answer.to_owned(),
            value,
        };
        write_json(path.with_extension("answer.json"), &receipt)
    }

    pub(crate) fn for_queue(
        path: Utf8PathBuf,
        raw: Option<&str>,
    ) -> Result<(Self, Option<String>)> {
        // An automatic drain without a saved answer also starts a new ACP
        // session. Only an explicit queue retry can release an uncertain turn.
        if claude_submission_pending(&path)? {
            return Err(approval::ApprovalStop).context(
                "A Claude Code conflict prompt may already have been delivered. Inspect the retained work before an explicit queue retry.",
            );
        }
        let mut clarification = raw.map(str::to_owned);
        let receipt_path = path.with_extension("answer.json");
        let mut answer = None;
        if raw.is_some() && receipt_path.try_exists()? && path.try_exists()? {
            let receipt: QueueAnswer = read_json(&receipt_path)?;
            let pending: Pause = read_json(&path)?;
            if !pending.completed && Some(receipt.raw.as_str()) == raw {
                clarification = None;
                if receipt.question == pending.question {
                    answer = Some((receipt.question, receipt.value));
                }
            }
        }
        Ok((
            Self {
                path,
                answer,
                fresh: raw.is_none(),
            },
            clarification,
        ))
    }

    pub(crate) fn retry_queue(path: &camino::Utf8Path) -> Result<()> {
        if claude_submission_pending(path)? {
            write_json(claude_submission_path(path), &false)?;
        }
        Ok(())
    }

    pub(crate) fn for_step(store: &ArtifactStore, step: &str, fresh: bool) -> Result<Self> {
        let answer = store
            .replayable_step_answers(step)?
            .pop()
            .map(|a| (a.question, a.answer));
        Ok(Self {
            path: Self::path(store, step),
            answer,
            fresh,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueAnswer {
    question: String,
    raw: String,
    value: Value,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pause {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    step: String,
    session: String,
    workspace: Utf8PathBuf,
    question: String,
    fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    form: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    form_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permission_options: Option<Value>,
    // An intervening dialog can pause the same recovery turn again. The
    // fingerprint includes the session, tool inputs, options and worktree state.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending_permissions: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_options: Option<Vec<UserQuestionOption>>,
    #[serde(default)]
    clarification_sent: bool,
    #[serde(default)]
    live_form_field: bool,
    consumed: bool,
    #[serde(default)]
    completed: bool,
}

impl Pause {
    fn provider_kind(&self) -> HarnessKind {
        self.provider
            .unwrap_or(HarnessKind::Antigravity)
            .real_kind()
    }

    fn belongs_to_provider(&self, harness: HarnessKind) -> bool {
        self.provider_kind() == harness.real_kind()
    }

    fn saved_answer<'a>(&self, recovery: &'a AcpRecovery) -> Option<&'a Value> {
        let (question, answer) = recovery.answer.as_ref()?;
        (!self.consumed && question == &self.question).then_some(answer)
    }

    fn consume_answer(&mut self, path: Option<&camino::Utf8Path>) -> Result<()> {
        self.consumed = true;
        if self.permission_options.is_none() {
            self.clarification_sent = false;
        }
        if let Some(path) = path {
            write_json(path, self)?;
        }
        Ok(())
    }

    fn save_question(
        &mut self,
        path: Option<&camino::Utf8Path>,
        question: &mut HarnessUserQuestion,
    ) -> Result<String> {
        let token = acp::tag_question_request(&mut question.question);
        self.consumed = false;
        self.question.clone_from(&question.question);
        self.explain.clone_from(&question.explain);
        if let Some(path) = path {
            write_json(path, self)?;
        }
        Ok(token)
    }

    fn validate_answer(&self, answer: Value) -> Result<Value> {
        self.validate_answer_with(answer, |_| Ok(()))
    }

    fn validate_answer_with(
        &self,
        answer: Value,
        rejected_form: impl FnOnce(&Value) -> Result<()>,
    ) -> Result<Value> {
        let selection = acp::dialog_selection(&answer);
        let control = selection.or_else(|| {
            (self.permission_options.is_some() || self.text_options.is_some()).then_some(&answer)
        });
        if let Some(submitted) = control.and_then(|answer| answer.get("acpRequest")) {
            anyhow::ensure!(
                submitted
                    .as_str()
                    .is_some_and(|id| acp::question_request_token(&self.question) == Some(id)),
                "This ACP request is no longer pending"
            );
        }
        if let Some(options) = &self.text_options {
            let answer = selection.unwrap_or(&answer);
            anyhow::ensure!(
                selection.is_none() || answer["acpRequest"].is_string(),
                "This ACP request is no longer pending"
            );
            if let Some(index) = answer["index"].as_u64() {
                let index = usize::try_from(index)?
                    .checked_sub(1)
                    .context("Invalid choice")?;
                let option = options.get(index).context("Invalid choice")?;
                let notes = answer["notes"].as_str();
                if index + 1 == options.len() {
                    anyhow::ensure!(
                        notes.is_some_and(|s| !s.trim().is_empty()),
                        "Enter your answer"
                    );
                }
                return Ok(crate::user_questions::user_question_answer_payload(
                    index, option, notes,
                ));
            }
            anyhow::ensure!(
                answer
                    .as_str()
                    .or_else(|| answer["answer"].as_str())
                    .is_some_and(|s| !s.trim().is_empty()),
                "Provide an answer or select an offered choice"
            );
            return Ok(answer.clone());
        }
        if let Some(options) = &self.permission_options {
            anyhow::ensure!(
                self.fingerprint.is_some(),
                "This permission requires live interaction in the TUI"
            );
            anyhow::ensure!(
                permission_selection(options, selection.unwrap_or(&answer)).is_some(),
                "Select one of the offered permission option IDs"
            );
            return Ok(selection.cloned().unwrap_or(answer));
        }
        if let Some(schema) = &self.form {
            if self.live_form_field {
                // A restarted turn receives this field and its answer as clarification.
                return Ok(selection.cloned().unwrap_or(answer));
            }
            // Only confirmed validation errors belong in the interview history.
            // Stale requests and failures reading the pause never reach this point.
            let result = acp::validate_form_answer(schema, answer.clone());
            if result.is_err() {
                rejected_form(&answer)?;
            }
            return result;
        }
        Ok(answer)
    }
}

struct LiveQuestions {
    sender: tokio::sync::mpsc::UnboundedSender<HarnessStreamEvent>,
    receiver: HarnessLiveAnswerReceiver,
    path: Option<Utf8PathBuf>,
}

impl LiveQuestions {
    fn new(request: &HarnessRequest) -> Option<Self> {
        let (sender, receiver) = request.execution.live_question_channels()?;
        Some(Self {
            sender: sender.clone(),
            receiver: receiver.clone(),
            path: recovery_path(request).map(ToOwned::to_owned),
        })
    }

    async fn ask_native(
        &self,
        pause: Arc<Mutex<Pause>>,
        question: HarnessUserQuestion,
    ) -> Result<HarnessLiveAnswer> {
        let answer = self.ask(&pause, question).await?;
        pause
            .lock()
            .expect("ACP pause")
            .consume_answer(self.path.as_deref())?;
        Ok(answer)
    }

    async fn ask(
        &self,
        pause: &Mutex<Pause>,
        mut question: HarnessUserQuestion,
    ) -> Result<HarnessLiveAnswer> {
        let (token, step_id) = {
            let mut pause = pause.lock().expect("ACP pause");
            let token = pause.save_question(self.path.as_deref(), &mut question)?;
            (token, pause.step.clone())
        };
        self.sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id,
                batch: question.into(),
            })
            .context("workflow question receiver closed")?;
        loop {
            match self
                .receiver
                .lock()
                .map_err(|_| anyhow::anyhow!("workflow answer channel poisoned"))?
                .try_recv()
            {
                Ok(answer) if answer.answer["acpRequest"] == token => return Ok(answer),
                Ok(_) | Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => bail!("workflow answer channel closed"),
            };
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

// A worker can disappear after the CLI accepted the prompt but before
// ACP replied. Never reconstruct a submission from that uncertain state.
fn claude_submission_path(path: &camino::Utf8Path) -> Utf8PathBuf {
    path.with_file_name(format!(
        "claude-submission-{}",
        path.file_name().expect("ACP recovery filename")
    ))
}

fn claude_submission_pending(path: &camino::Utf8Path) -> Result<bool> {
    let marker = claude_submission_path(path);
    Ok(marker.try_exists()? && read_json::<bool>(&marker)?)
}

fn claude_submission(request: &HarnessRequest) -> Option<&camino::Utf8Path> {
    recovery_path(request).filter(|_| request.harness == HarnessKind::Claude)
}

fn recovery_path(request: &HarnessRequest) -> Option<&camino::Utf8Path> {
    request
        .execution
        .workspace
        .acp_recovery
        .as_ref()
        .map(|r| r.path.as_path())
}

struct WorkflowHost<'a> {
    request: &'a HarnessRequest,
    session: Option<Session>,
    // A reissued permission can arrive while another live dialog is waiting.
    // Both writers must update the same checkpoint.
    prior: Option<Arc<Mutex<Pause>>>,
    clarification_sent: bool,
    stdout_log: Option<(Utf8PathBuf, BufferedLogWriter)>,
    transcript_log: Option<(Utf8PathBuf, BufferedLogWriter)>,
}

impl<'a> WorkflowHost<'a> {
    fn new(
        request: &'a HarnessRequest,
        session: Option<Session>,
        prior: Option<Arc<Mutex<Pause>>>,
        clarification_sent: bool,
    ) -> Self {
        Self {
            request,
            session,
            prior,
            clarification_sent,
            stdout_log: None,
            transcript_log: None,
        }
    }

    fn flush_logs(&mut self) -> Result<()> {
        if let Some((_, writer)) = &mut self.stdout_log {
            writer.flush()?;
        }
        if let Some((_, writer)) = &mut self.transcript_log {
            writer.flush()?;
        }
        Ok(())
    }
    fn explain_origin(&self) -> (Utf8PathBuf, HarnessOptions) {
        let mut options = self.request.options.clone();
        if let Some(session) = &self.session {
            let (model, effort) = session.current_model_selection();
            options.model = model.or(options.model);
            options.effort = effort.or(options.effort);
        }
        (self.request.cwd.clone(), options)
    }

    fn pause(&self) -> Result<Pause> {
        let session = self
            .session
            .as_ref()
            .context("ACP session has not opened")?;
        let mut pending_permissions = BTreeMap::new();
        if let Some(prior) = &self.prior {
            let prior = prior.lock().expect("ACP pause");
            if prior.session == session.session_id && prior.workspace == session.cwd {
                pending_permissions.clone_from(&prior.pending_permissions);
                if let Some(key) = &prior.fingerprint
                    && let Some(options) = &prior.permission_options
                    && let Some(recovery) = &self.request.execution.workspace.acp_recovery
                    && let Some(answer) = prior.saved_answer(recovery)
                    && let Some(selection) = permission_selection(options, answer)
                {
                    pending_permissions.insert(key.clone(), selection);
                }
            }
        }
        Ok(Pause {
            provider: Some(self.request.harness.real_kind()),
            pending_permissions,
            session: session.session_id.clone(),
            step: self.request.step_id.clone(),
            workspace: session.cwd.clone(),
            clarification_sent: self.clarification_sent,
            ..Default::default()
        })
    }
}

// Bind the response to the entire elicitation, including provider tool context.
// The JSON-RPC request ID is outside params and can change on resume.
fn form_identity(dialog: &AcpDialog) -> String {
    format!("{:x}", Sha256::digest(dialog.params.to_string()))
}

fn fingerprint(dialog: &AcpDialog, request: &HarnessRequest) -> Option<String> {
    let action = &dialog.params["toolCall"];
    let raw = &action["rawInput"];
    let move_paths = match action["kind"].as_str()? {
        "move" => {
            let (from, to) = [
                ("source", "destination"),
                ("from", "to"),
                ("Source", "Destination"),
            ]
            .into_iter()
            .find(|(from, to)| {
                [*from, *to]
                    .iter()
                    .all(|key| raw[key].as_str().is_some_and(|s| !s.trim().is_empty()))
                    && raw.as_object().is_some_and(|o| {
                        o.keys().all(|k| k == from || k == to || k == "toolSummary")
                    })
            })?;
            Some([raw[from].as_str()?, raw[to].as_str()?])
        }
        "read" | "edit" | "delete"
            if acp::FILE_PATH_KEYS
                .iter()
                .any(|key| raw[key].as_str().is_some_and(|s| !s.trim().is_empty())) =>
        {
            None
        }
        // A shell command can reach beyond its declared cwd and locations.
        _ => return None,
    };
    let workspace = request
        .execution
        .workspace
        .workspace_writable_root
        .as_deref()?;
    let roots = crate::path_containment::ContainmentRoots::from_existing_dirs([(
        workspace,
        "ACP workspace",
    )])
    .ok()?;
    let scoped_paths = acp::FILE_PATH_KEYS
        .iter()
        .copied()
        .chain(["Cwd", "cwd"])
        .filter_map(|key| raw[key].as_str())
        .chain(move_paths.into_iter().flatten())
        .chain(
            action["locations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|location| location["path"].as_str().unwrap_or("")),
        );
    for path in scoped_paths {
        let path = camino::Utf8Path::new(path);
        let absolute = request.cwd.join(path);
        if absolute == workspace {
            continue;
        }
        let relative = absolute.strip_prefix(workspace).ok()?;
        roots
            .resolve_relative_or_missing(workspace, relative, "ACP action")
            .ok()?;
    }
    let head = GitRepo::head_sha_at(workspace).ok()?;
    let patch =
        crate::hashing::sha256_hex(&GitRepo::diff_binary_without_index_mutation(workspace).ok()?);
    let stages = crate::git::run_git_bytes_at(workspace, ["ls-files", "--stage", "-z"]).ok()?;
    let mut details = dialog.params.clone();
    if let Some(o) = details["toolCall"].as_object_mut() {
        for key in ["toolCallId", "status", "toolSummary", "title"] {
            o.remove(key);
        }
        for key in ["rawInput", "args"] {
            if let Some(inputs) = o.get_mut(key).and_then(Value::as_object_mut) {
                inputs.remove("toolSummary");
            }
        }
    }
    Some(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                request.step_id,
                request.cwd,
                request.options,
                request.permission,
                request
                    .execution
                    .workspace
                    .project_environment
                    .fingerprint(),
                head,
                format!("{:x}", Sha256::digest(stages)),
                patch,
                details
            ]))
            .ok()?
        )
    ))
}

fn workflow_immediate_answer_inner(
    host: &mut WorkflowHost<'_>,
    dialog: &AcpDialog,
) -> Result<Option<Value>> {
    if host.request.execution.workspace.explanation {
        if dialog.question.kind == HarnessQuestionKind::AcpPermission {
            return Ok(Some(
                dialog
                    .automatic
                    .clone()
                    .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}})),
            ));
        }
        anyhow::bail!("explanation cannot request user input");
    }
    // Do not replay a permission grant from an older diagnostic or offer
    // an escalation beyond the current read-only inspection policy.
    if host.request.execution.workspace.diagnostic
        && dialog.question.kind == HarnessQuestionKind::AcpPermission
    {
        return Ok(Some(
            dialog
                .automatic
                .clone()
                .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}})),
        ));
    }
    if host.request.step_id == PLAN_DIFFICULTY_INVOCATION {
        bail!("unexpected question during Plan classification");
    }
    if host.request.step_id == PLAN_LABELING_INVOCATION {
        bail!("unexpected question during Plan labeling");
    }
    let session = host
        .session
        .as_ref()
        .context("ACP session has not opened")?;
    let recovery = host.request.execution.workspace.acp_recovery.as_ref();
    let permission = dialog.question.kind == HarnessQuestionKind::AcpPermission;
    if let Some(recovery) = recovery
        && let Some(mut prior) = host.prior.as_ref().map(|p| p.lock().expect("ACP pause"))
        && prior.session == session.session_id
        && prior.workspace == session.cwd
    {
        let fingerprint = if permission
            && (!prior.pending_permissions.is_empty() || prior.fingerprint.is_some())
        {
            fingerprint(dialog, host.request)
        } else {
            None
        };
        if let Some(key) = &fingerprint
            && let Some(selection) = prior.pending_permissions.remove(key)
        {
            let reply = dialog.reply_permission(selection)?;
            write_json(&recovery.path, &*prior)?;
            return Ok(Some(reply));
        }
        let Some(answer) = prior.saved_answer(recovery) else {
            return Ok(dialog.automatic.clone());
        };
        let replay = if fingerprint.is_some()
            && fingerprint == prior.fingerprint
            && let Some(selection) = permission_selection(&dialog.params["options"], answer)
        {
            Some(dialog.reply_permission(selection)?)
        } else if !permission
            && !prior.live_form_field
            && prior
                .form_identity
                .as_ref()
                .is_some_and(|id| id == &form_identity(dialog))
            && prior.form.as_ref() == Some(&dialog.params["requestedSchema"])
            && matches!(
                answer["action"].as_str(),
                Some("accept" | "decline" | "cancel")
            )
        {
            Some(answer.clone())
        } else {
            None
        };
        if let Some(value) = replay {
            prior.consume_answer(Some(&recovery.path))?;
            host.clarification_sent = prior.clarification_sent;
            return Ok(Some(value));
        }
    }
    Ok(dialog.automatic.clone())
}

impl Host for WorkflowHost<'_> {
    fn steering_request(&self) -> Option<&HarnessRequest> {
        Some(self.request)
    }
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        self.request.execution.output.images.clone()
    }
    fn inspection_only(&self) -> bool {
        self.request.execution.workspace.diagnostic
    }
    fn workflow_output(&self) -> Option<StepArtifactFormat> {
        Some(self.request.output_format)
    }
    fn approval(&mut self, approval: &super::approval::Resolution) -> Result<()> {
        self.request.execution.output.record_approval(approval);
        Ok(())
    }

    fn provider(&self) -> crate::acp::provider::Provider {
        crate::acp::provider::Provider::from_harness(self.request.harness)
    }

    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        self.request.harness_role
    }

    fn provider_defaults(&self) -> bool {
        self.request.execution.workspace.provider_defaults
    }

    fn live_usage(&self) -> Option<acp::live_usage::LiveUsageHandle> {
        self.request.execution.output.live_acp_usage.clone()
    }

    fn idle_timeout(&self) -> Option<Duration> {
        let policy = self.request.execution.idle_recovery.policy;
        policy.enabled().then_some(policy.idle_timeout)
    }
    fn recover_idle(&mut self, recoveries: u32, timeout: Duration) -> Result<String> {
        let policy = self.request.execution.idle_recovery.policy;
        if recoveries >= policy.max_recoveries {
            let message = harness_idle_stall_error(self.request.harness, timeout, recoveries);
            if self.request.harness.real_kind() == HarnessKind::Claude {
                return Err(approval::ApprovalStop).context(message);
            }
            bail!("{message}");
        }
        let note = harness_idle_recovery_note(
            self.request.harness,
            timeout,
            recoveries + 1,
            policy.max_recoveries,
            "sending an ACP continuation prompt",
        );
        self.request
            .execution
            .record_idle_recovery_note(note.trim());
        self.event(TranscriptEvent::tool_output(
            Some("acp/recovery".into()),
            Some("Idle recovery".into()),
            note,
        ))?;
        harness_idle_recovery_continuation(self.request)
    }
    fn session(&mut self, s: &Session) -> Result<()> {
        let catalog_root = self
            .request
            .execution
            .workspace
            .catalog_root
            .as_deref()
            .or(self
                .request
                .execution
                .workspace
                .workspace_writable_root
                .as_deref())
            .unwrap_or(self.request.cwd.as_path());
        if let Err(error) = crate::harness_catalog::persist_acp_session_catalog(catalog_root, s) {
            self.event(crate::artifacts::TranscriptEvent::tool_output(
                Some(format!("{}/catalog", s.provider().command_name())),
                Some(s.provider().display_name().into()),
                format!("Catalog save failed: {error:#}"),
            ))?;
        }
        if let Some(pause) = self.prior.as_ref().map(|p| p.lock().expect("ACP pause"))
            && (pause.text_options.is_some() || pause.clarification_sent)
        {
            anyhow::ensure!(
                pause.session == s.session_id && pause.workspace == s.cwd,
                "Planning continuation belongs to a different ACP session"
            );
        }
        if let Some(sender) = &self.request.execution.output.event_sender {
            let (model, effort) = s.current_model_selection();
            let antigravity = self.request.harness.real_kind() == HarnessKind::Antigravity;
            let automatic = self.request.options.model.is_none() && self.prior.is_none();
            let choices = s.select_option_entries("model").unwrap_or_default();
            let offers_neon = antigravity
                && choices.iter().any(|(label, id)| {
                    crate::harness_catalog::is_antigravity_default_model(
                        crate::harness_catalog::antigravity::model_choice(id, label).0,
                    ) || crate::harness_catalog::is_antigravity_default_model(id)
                });
            let fallback = if automatic
                && !choices.is_empty()
                && !offers_neon
                && model
                    .as_deref()
                    .is_some_and(|v| !crate::harness_catalog::is_antigravity_default_model(v))
                && antigravity
            {
                Some("Preferred model unavailable".into())
            } else if automatic
                && offers_neon
                && self.request.options.effort.is_none()
                && effort
                    .as_deref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case("high"))
            {
                Some("Preferred effort unavailable".into())
            } else {
                None
            };
            let managed = antigravity
                && model
                    .as_deref()
                    .is_some_and(|m| m.starts_with("Orchestrator ("))
                && effort.is_none()
                && s.config_option("thought_level").is_none();
            let _ = sender.send(HarnessStreamEvent::Selection {
                step_id: self.request.step_id.clone(),
                evidence: Box::new(crate::artifacts::SelectionEvidence {
                    provider: Some(self.request.harness.real_kind()),
                    turn: Some(s.session_id.clone()),
                    model,
                    model_id: s.current_value("model").map(str::to_owned),
                    effort,
                    managed,
                    fallback,
                    ..Default::default()
                }),
            });
        }
        self.session = Some(s.clone());
        Ok(())
    }
    async fn before_prompt(&mut self, _session: &Session) -> Result<()> {
        if let Some(path) = claude_submission(self.request) {
            write_json(claude_submission_path(path), &true)?;
        }
        Ok(())
    }
    async fn primary_response(&mut self, status: acp::Delivery) -> Result<()> {
        if status == acp::Delivery::NotSent
            && let Some(path) = claude_submission(self.request)
        {
            write_json(claude_submission_path(path), &false)?;
        }
        Ok(())
    }
    async fn prompt_sent(&mut self) -> Result<()> {
        if let Some(mut pause) = self.prior.as_ref().map(|p| p.lock().expect("ACP pause"))
            && !pause.consumed
            && pause.text_options.is_some()
        {
            pause.consume_answer(recovery_path(self.request))?;
            self.clarification_sent = false;
        }
        Ok(())
    }
    fn progress(&mut self, update: crate::agent_progress::Update) {
        if let Some(sender) = &self.request.execution.output.event_sender {
            let _ = sender.send(HarnessStreamEvent::Progress {
                step_id: self.request.step_id.clone(),
                update,
            });
        }
    }

    async fn usage(
        &mut self,
        usage: crate::artifacts::StepUsageMetrics,
        records: &[crate::artifacts::RequestUsageRecord],
    ) -> Result<()> {
        if let Some(sender) = &self.request.execution.output.event_sender {
            let mut persisted = self.request.execution.output.usage_persisted.clone();
            if let Some(receiver) = &mut persisted {
                receiver.borrow_and_update();
            }
            sender
                .send(HarnessStreamEvent::Usage {
                    step_id: self.request.step_id.clone(),
                    usage,
                    request_usage: records.to_vec(),
                })
                .context("workflow usage receiver closed")?;
            if let Some(mut receiver) = persisted {
                receiver
                    .changed()
                    .await
                    .context("workflow usage was not saved")?;
            }
        }
        Ok(())
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        let out = &self.request.execution.output;
        if let TranscriptEvent::Agent { body } = &event
            && let Some(path) = &out.stdout_log_path
        {
            BufferedLogWriter::append_to_slot(&mut self.stdout_log, path, body.as_bytes())?;
        }
        if let Some(sender) = &out.event_sender {
            sender
                .send(HarnessStreamEvent::SemanticTranscript {
                    step_id: self.request.step_id.clone(),
                    event,
                })
                .context("workflow transcript receiver closed")?;
        } else if let Some(path) = &out.transcript_log_path {
            BufferedLogWriter::append_to_slot(
                &mut self.transcript_log,
                path,
                encode_transcript_event(&event)?.as_bytes(),
            )?;
        }
        Ok(())
    }
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<Value>> {
        self.flush_logs()?;
        workflow_immediate_answer_inner(self, dialog)
    }

    async fn finish_prompt(&mut self, text: &mut String) -> Result<PromptAction> {
        self.flush_logs()?;
        if !is_markdown_plan(self.request) {
            return Ok(PromptAction::Complete);
        }
        if self.request.harness.real_kind() == HarnessKind::Antigravity
            && crate::rate_limits::antigravity_quota_banner_details(text).is_some()
        {
            return Ok(PromptAction::Complete);
        }
        match plan::classify(text) {
            plan::Reply::Plan(body) => {
                *text = body.to_owned();
                Ok(PromptAction::Complete)
            }
            plan::Reply::Ambiguous if self.clarification_sent => Err(AmbiguousAcpPlan.into()),
            plan::Reply::Ambiguous => {
                self.clarification_sent = true;
                // The next prompt spends the allowance for this conversation,
                // including when the provider exits before returning a reply.
                let mut pause = self.pause()?;
                pause.consumed = true;
                if let Some(path) = recovery_path(self.request) {
                    write_json(path, &pause)?;
                }
                self.prior =
                    (!pause.pending_permissions.is_empty()).then(|| Arc::new(Mutex::new(pause)));
                let message = plan_clarification_prompt(self.request);
                self.event(TranscriptEvent::tool_output(
                    Some("acp/clarification".into()),
                    Some("Plan clarification".into()),
                    message.clone(),
                ))?;
                Ok(PromptAction::Continue(
                    message,
                    crate::agent_progress::Update::Reset,
                ))
            }
            plan::Reply::Question(mut question) => {
                if let Some(e) = &mut question.explain {
                    e.origin = Some(self.explain_origin());
                }
                if self
                    .request
                    .execution
                    .control
                    .question_auto_answer
                    .auto_answers_recommended()
                    && let Some(selection) = crate::user_questions::resolve_recommended_auto_answer(
                        &question, false, None,
                    )
                {
                    AutoAnswerRecorder::new(self.request)
                        .record(question, selection.to_live_answer(None))?;
                    return Ok(PromptAction::Continue(
                        plan_continuation(self.request, &selection.payload),
                        crate::agent_progress::Update::AnswerContinuation,
                    ));
                }
                let mut pause = self.pause()?;
                pause.text_options = Some(question.options.clone());
                if let Some(live) = LiveQuestions::new(self.request) {
                    let pause = Arc::new(Mutex::new(pause));
                    let answer = live.ask(&pause, question).await?;
                    self.prior = Some(pause);
                    Ok(PromptAction::Continue(
                        plan_continuation(self.request, &answer.answer),
                        crate::agent_progress::Update::AnswerContinuation,
                    ))
                } else {
                    pause.save_question(recovery_path(self.request), &mut question)?;
                    Ok(PromptAction::Pause(question))
                }
            }
        }
    }

    fn question(&mut self, dialog: &AcpDialog) -> Result<PendingAnswer> {
        let permission = dialog.question.kind == HarnessQuestionKind::AcpPermission;
        let mut pause = self.pause()?;
        if permission {
            pause.fingerprint = fingerprint(dialog, self.request);
            pause.permission_options = Some(dialog.params["options"].clone());
        } else {
            pause.form = Some(dialog.params["requestedSchema"].clone());
            pause.form_identity = Some(form_identity(dialog));
        }
        self.prior = None;
        let origin = self.explain_origin();
        let auto_answer = !permission
            && self
                .request
                .execution
                .control
                .question_auto_answer
                .auto_answers_recommended();
        // Accepted auto-answers carry the same explain origin as asked fields.
        let recorder = AutoAnswerRecorder::new(self.request);
        let record_auto = {
            let origin = origin.clone();
            move |mut q: HarnessUserQuestion, answer| {
                if let Some(e) = &mut q.explain {
                    e.origin = Some(origin.clone());
                }
                recorder.record(q, answer)
            }
        };
        if let Some(live) = LiveQuestions::new(self.request) {
            let dialog = dialog.clone();
            pause.live_form_field = !permission;
            if !permission {
                // The prompt cannot finish until the live form is answered.
                self.clarification_sent = false;
            }
            let carry = !pause.pending_permissions.is_empty();
            let pause = Arc::new(Mutex::new(pause));
            if carry {
                self.prior = Some(pause.clone());
            }
            return Ok(Box::pin(async move {
                dialog
                    .interact_with_policy(
                        auto_answer,
                        |mut q| {
                            if let Some(e) = &mut q.explain {
                                e.origin = Some(origin.clone());
                            }
                            live.ask_native(pause.clone(), q)
                        },
                        record_auto,
                    )
                    .await
            }));
        }
        if permission && pause.fingerprint.is_none() {
            return Err(LiveAcpPermissionRequired.into());
        }
        if auto_answer {
            // Headless runs reply only when every field auto-answers and the
            // whole form validates; otherwise the form pauses as usual.
            self.clarification_sent = false;
            let dialog = dialog.clone();
            let mut question = dialog.question.clone();
            question.explain = Some(dialog.queued_form_identity()?);
            let recovery = recovery_path(self.request).map(ToOwned::to_owned);
            if !pause.pending_permissions.is_empty() {
                self.prior = Some(Arc::new(Mutex::new(pause.clone())));
            }
            return Ok(Box::pin(async move {
                if let Some(answer) = dialog.auto_answer_only(record_auto).await? {
                    return Ok(answer);
                }
                pause.save_question(recovery.as_deref(), &mut question)?;
                Ok(DialogAnswer::Pause(question))
            }));
        }
        let mut question = dialog.question.clone();
        if !permission {
            question.explain = Some(dialog.queued_form_identity()?);
        }
        pause.save_question(recovery_path(self.request), &mut question)?;
        if !pause.pending_permissions.is_empty() {
            self.prior = Some(Arc::new(Mutex::new(pause)));
        }
        Ok(Box::pin(async move { Ok(DialogAnswer::Pause(question)) }))
    }
}

fn permission_selection(options: &Value, answer: &Value) -> Option<usize> {
    let options = options.as_array()?;
    if let Some(id) = answer.as_str().or_else(|| answer["optionId"].as_str()) {
        return options.iter().position(|o| o["optionId"] == id);
    }
    let index = usize::try_from(answer["index"].as_u64()?)
        .ok()?
        .checked_sub(1)?;
    (options.get(index)?["optionId"] == answer["description"]).then_some(index)
}

fn is_markdown_plan(request: &HarnessRequest) -> bool {
    matches!(
        request.harness_role,
        Some(HarnessRole::WorkflowPlan | HarnessRole::Replan)
    ) && request.output_format == StepArtifactFormat::Markdown
}

const REPLAN_INSTRUCTIONS: &str = "Do not restart the interview. Use native ACP elicitation only for a blocking question. Return the complete revised Markdown inside <forgra_plan> and </forgra_plan>.";

fn planning_instructions(request: &HarnessRequest) -> std::borrow::Cow<'static, str> {
    let base = if request.harness_role == Some(HarnessRole::Replan) {
        REPLAN_INSTRUCTIONS
    } else {
        plan::INSTRUCTIONS
    };
    if request.harness.real_kind() == HarnessKind::Muse {
        std::borrow::Cow::Owned(base.replace("ACP elicitation", "Muse user input"))
    } else {
        std::borrow::Cow::Borrowed(base)
    }
}

fn plan_clarification_prompt(request: &HarnessRequest) -> String {
    format!(
        "Your previous reply was unclear. Ask the next necessary question or provide the completed plan. {}",
        planning_instructions(request)
    )
}

fn interrupted_plan_continuation(request: &HarnessRequest) -> String {
    format!(
        "Continue the interrupted read-only planning turn from the saved conversation. Leave all workspace files unchanged. {}",
        planning_instructions(request)
    )
}

fn plan_continuation(request: &HarnessRequest, answer: &Value) -> String {
    let mut answer = answer.clone();
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("acpRequest");
    }
    format!(
        "User answer to the previous planning question: {answer}\nIncorporate this answer before continuing. {}",
        planning_instructions(request)
    )
}

pub(super) fn workflow_prompt(request: &HarnessRequest, prompt: String) -> Result<(String, bool)> {
    let markdown_plan = is_markdown_plan(request);
    let prompt = match (markdown_plan, request.permission) {
        (true, _) if request.harness_role == Some(HarnessRole::Replan) => {
            format!(
                "Leave all workspace files unchanged. {}\n\n{prompt}",
                planning_instructions(request)
            )
        }
        (true, _) => format!(
            "Read-only planning step. Leave all workspace files unchanged.\n\n{prompt}\n\n## Output Contract\n{}",
            planning_instructions(request)
        ),
        (_, PermissionPosture::ReadOnly)
            if is_isolated_plan_auxiliary_invocation(&request.step_id) =>
        {
            prompt
        }
        (_, PermissionPosture::ReadOnly) => format!(
            "This is a read-only workflow step. Inspect the workspace and return the requested result in your final message. Leave workspace files unchanged.\n\n{prompt}"
        ),
        _ => prompt,
    };
    let mut prompt = if request.output_format == StepArtifactFormat::Json {
        if request.step_id == PLAN_DIFFICULTY_INVOCATION {
            prompt_with_plan_difficulty_contract(&prompt, &request.output_schema)
        } else if request.step_id == PLAN_LABELING_INVOCATION {
            prompt_with_plan_labeling_contract(&prompt)
        } else {
            prompt_with_schema(&prompt, &request.output_schema)?
        }
    } else {
        prompt
    };
    if request.harness.real_kind() == HarnessKind::Copilot
        && request.harness_role.is_some_and(HarnessRole::is_review)
    {
        crate::git::ReviewComparison::Worktree.append_to(&request.cwd, &mut prompt)?;
    }
    Ok((prompt, markdown_plan))
}

fn workflow_approval(
    request: &HarnessRequest,
    prior: Option<&Pause>,
) -> super::approval::Resolution {
    let mut approval = super::approval::Resolution::workflow(request);
    if approval.effective.is_provider_auto()
        && prior.is_some_and(|p| {
            !p.pending_permissions.is_empty()
                || !p.consumed
                    && p.permission_options.is_some()
                    && request
                        .execution
                        .workspace
                        .acp_recovery
                        .as_ref()
                        .is_some_and(|r| r.answer.is_some())
        })
    {
        approval.fallback("Saved permission recovery uses local Auto for this turn. Provider-native Auto is unavailable while a saved permission answer is pending");
    }
    approval
}

pub(super) async fn execute(request: HarnessRequest) -> Result<HarnessResponse> {
    let recovery = request.execution.workspace.acp_recovery.as_ref();
    let submission = claude_submission(&request);
    if let Some(path) = submission
        && claude_submission_pending(path)?
        && !recovery.is_some_and(|r| r.fresh)
    {
        return Err(approval::ApprovalStop).context("An interrupted Claude Code prompt may already have been delivered. Inspect the worktree and transcript before an explicit retry-step.");
    }
    let prior = match recovery {
        Some(r) => AcpRecovery::active_pause(&r.path, r.fresh)?,
        None => None,
    };
    let session_file = recovery.map(|r| r.path.with_extension("session.json"));
    let prior = prior.filter(|p| p.step == request.step_id);
    if let Some(prior) = &prior
        && !prior.belongs_to_provider(request.harness)
    {
        bail!(
            "ACP recovery record belongs to {}; retry step '{}' explicitly to start a fresh {} session",
            prior.provider_kind().display_name(),
            request.step_id,
            request.harness.display_name()
        );
    }
    if recovery.is_some_and(|r| !r.fresh)
        && let Some(path) = &session_file
        && path.try_exists()?
    {
        let session: Session = read_json(path)?;
        // An old question can still be unconsumed after a resumed prompt was
        // sent. Only the submission record can distinguish that interruption.
        if request.harness.real_kind() == HarnessKind::Copilot {
            session.ensure_settled().context(approval::ApprovalStop)?;
        } else {
            session.ensure_settled()?;
        }
        if request.harness.real_kind() == HarnessKind::Copilot
            && let Some(pause) = &prior
        {
            anyhow::ensure!(
                pause.session == session.session_id && pause.workspace == session.cwd,
                "Copilot question belongs to a different session. Inspect the retained worktree and use retry-step"
            );
        }
    }
    let resume = prior.is_some();
    let mut prompt = if request.harness.real_kind() == HarnessKind::Copilot
        && let Some(name) = &request.skill
    {
        anyhow::ensure!(
            request.permission == PermissionPosture::WorkspaceWrite
                && request.mode == crate::workflows::types::StepMode::Mutating,
            "Copilot skills require a writable workflow step"
        );
        let root = request
            .execution
            .workspace
            .catalog_root
            .as_deref()
            .context("Missing Copilot skill target")?;
        let registry = crate::skills::SkillRegistry::copilot(root)?;
        let source = crate::skills::PinnedSkillSource::resolve(&registry, name)?;
        anyhow::ensure!(
            request.skill_source.as_ref() == Some(&source),
            "Copilot skill source changed"
        );
        let contents = source.verified_contents()?;
        format!("Selected skill {name}\n{contents}\n\n{}", request.prompt)
    } else if request.harness.real_kind() == HarnessKind::Claude
        && let Some(name) = &request.skill
    {
        anyhow::ensure!(
            request.permission == PermissionPosture::WorkspaceWrite
                && request.mode == crate::workflows::types::StepMode::Mutating,
            "Claude Code skills require a writable workflow step"
        );
        let root = request
            .execution
            .workspace
            .catalog_root
            .as_deref()
            .context("Missing Claude Code skill target")?;
        let registry = crate::skills::SkillRegistry::claude(root)?;
        let source = crate::skills::PinnedSkillSource::resolve(&registry, name)?;
        anyhow::ensure!(
            request.skill_source.as_ref() == Some(&source),
            "Claude Code skill source changed"
        );
        let contents = source.verified_contents()?;
        format!("Selected skill {name}\n{contents}\n\n{}", request.prompt)
    } else {
        prompt_with_requested_skill(&request)?
    };
    if let Some(pause) = prior.as_ref().filter(|p| {
        !p.consumed && !p.live_form_field && (p.fingerprint.is_some() || p.form.is_some())
    }) {
        if pause.fingerprint.is_some() {
            prompt.push_str("\n\nThe previous turn paused for the following permission request. If this action is still needed, reissue its exact tool inputs so Forgra can evaluate the saved decision.\n");
        } else {
            prompt.push_str("\n\nThe previous turn paused for the following form. If this input is still needed, reissue the elicitation with its original message, tool context, and schema so Forgra can deliver the saved response.\n");
        }
        prompt.push_str(acp::strip_question_request_token(&pause.question));
    }

    let (prompt, markdown_plan) = workflow_prompt(&request, prompt)?;
    let mut continuation = None;
    if markdown_plan
        && let Some(pause) = &prior
        && pause.consumed
        && (pause.text_options.is_some() || pause.clarification_sent)
    {
        // The workflow prompt includes the full answer history. A resumed
        // session already has it, so do not submit those decisions again.
        continuation = Some(interrupted_plan_continuation(&request));
    } else if markdown_plan
        && let Some(pause) = &prior
        && !pause.consumed
        && let Some(options) = &pause.text_options
    {
        let Some((_, answer)) = recovery
            .and_then(|r| r.answer.as_ref())
            .filter(|(q, _)| q == &pause.question)
        else {
            // Interrupted between saving the question and receiving a durable answer.
            let question = HarnessUserQuestion {
                explain: pause.explain.clone(),
                question: pause.question.clone(),
                options: options.clone(),
                kind: HarnessQuestionKind::AcpQuestion {
                    other_index: options.len().saturating_sub(1).into(),
                    multi: false,
                },
                restored_indices: Vec::new(),
            };
            return Ok(HarnessResponse {
                stdout: String::new(),
                stderr: String::new(),
                final_prompt: None,
                output: None,
                user_question: Some(question.into()),
                actual_invocation: None,
                usage: Default::default(),
                request_usage: Vec::new(),
            });
        };
        continuation = Some(plan_continuation(&request, answer));
    }
    let mut options = request.options.clone();
    let approval = workflow_approval(&request, prior.as_ref());
    if resume
        && request.harness.real_kind() == HarnessKind::Antigravity
        && request.harness_role != Some(crate::workflows::types::HarnessRole::Explain)
    {
        options.model = None;
        options.effort = None;
    }
    let images = if continuation.is_some() {
        &[][..]
    } else {
        &request.image_attachments
    };
    let prior_clarification_sent = prior.as_ref().is_some_and(|p| p.clarification_sent);
    let prompt = continuation.unwrap_or(prompt);
    let mut host = WorkflowHost::new(
        &request,
        None,
        prior.map(|p| Arc::new(Mutex::new(p))),
        prior_clarification_sent,
    );
    let result = acp::run(
        acp::Turn {
            cwd: &request.cwd,
            repo_temp_root: request.execution.workspace.catalog_root.as_deref(),
            environment: &request.execution.workspace.project_environment,
            options: &options,
            read_only: request.permission == PermissionPosture::ReadOnly
                || (request.harness.real_kind() == HarnessKind::Copilot
                    && request
                        .harness_role
                        .is_some_and(crate::acp::copilot::restricted))
                || approval.sandbox == CodexSandboxMode::ReadOnly,
            approval,
            plan: markdown_plan,
            prompt: &prompt,
            images,
            session_file: session_file.as_deref(),
            resume,
            cancellation: request.execution.control.cancellation_token.clone(),
            steer: None,
        },
        &mut host,
        request.timeout,
    )
    .await?;
    if let Some(path) = submission {
        write_json(claude_submission_path(path), &false)?;
    }
    if result.question.is_none()
        && let Some(r) = recovery
        && r.path.try_exists()?
    {
        let mut prior: Pause = read_json(&r.path)?;
        if host
            .session
            .as_ref()
            .is_some_and(|s| s.session_id == prior.session)
        {
            prior.completed = true;
            write_json(&r.path, &prior)?;
        }
    }
    if request.harness.real_kind() == HarnessKind::Antigravity
        && result.question.is_none()
        && (request.output_format != StepArtifactFormat::Json
            || acp::parse_json_output(&result.text).is_none())
        && let Some(details) = crate::rate_limits::antigravity_quota_banner_details(&result.text)
    {
        return Err(anyhow::anyhow!(
            crate::rate_limits::AntigravityQuotaBannerStop::new(details)
        ));
    }
    let output = if result.question.is_some() {
        None
    } else {
        match request.output_format {
            StepArtifactFormat::Markdown => Some(HarnessOutput::Markdown(result.text.clone())),
            StepArtifactFormat::Json => {
                acp::parse_json_output(&result.text).map(HarnessOutput::Json)
            }
        }
    };
    Ok(HarnessResponse {
        stdout: crate::log_redaction::redact_secrets(&result.text),
        stderr: String::new(),
        final_prompt: Some(prompt),
        output,
        user_question: result.question.map(Into::into),
        actual_invocation: host.session.as_ref().map(|s| {
            let (model, effort) = s.current_model_selection();
            crate::artifacts::HarnessInvocationActual {
                approval: result.approval,
                thread_id: Some(s.session_id.clone()),
                model,
                effort,
                provider: Some(s.provider().command_name().to_owned()),
                ..Default::default()
            }
        }),
        usage: result.usage,
        request_usage: result.request_usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extraction_request(cwd: Utf8PathBuf) -> HarnessRequest {
        HarnessRequest {
            harness: HarnessKind::Antigravity,
            harness_role: Some(HarnessRole::WorkflowPlan),
            step_id: "extract".into(),
            skill: None,
            skill_source: None,
            prompt: "Extract features".into(),
            image_attachments: vec![],
            cwd,
            output_schema: json!({"type":"object"}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::ZERO,
            mode: crate::workflows::types::StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: Default::default(),
            execution: Default::default(),
        }
    }

    #[test]
    fn acp_idle_records_each_independent_recovery_and_honors_zero_budget() {
        let mut request = extraction_request(".".into());
        let timeout = Duration::from_secs(3600);
        let mut host = WorkflowHost::new(&request, None, None, false);
        host.recover_idle(0, timeout).unwrap();
        host.recover_idle(0, timeout).unwrap();
        let notes = request.execution.idle_recovery_notes();
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().all(|note| note.contains("3600s")));
        request.execution.idle_recovery.policy.max_recoveries = 0;
        let host = &mut WorkflowHost::new(&request, None, None, false);
        assert!(
            host.recover_idle(0, timeout)
                .unwrap_err()
                .to_string()
                .contains("3600s")
        );
        assert_eq!(request.execution.idle_recovery_notes(), notes);
    }

    #[test]
    fn acp_selection_uses_active_session_only() {
        let mut request = extraction_request(".".into());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        request.execution.output.event_sender = Some(tx);
        let mut host = WorkflowHost::new(&request, None, None, false);
        let mut s = Session {
            provider: Some(HarnessKind::Antigravity),
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            session_id: "s".into(),
            cwd: ".".into(),
            config: Value::Null,
            commands: Value::Null,
            images: None,
            copilot: None,
            writable_agent: None,
        };
        let mut observe = |config| {
            s.config = config;
            host.session(&s).unwrap();
            let HarnessStreamEvent::Selection { evidence, .. } = rx.try_recv().unwrap() else {
                panic!("missing session evidence")
            };
            evidence
        };
        let missing = observe(Value::Null);
        assert_eq!((missing.model, missing.effort), (None, None));
        let selected = observe(
            json!([{"category":"model","currentValue":"neon-h","options":[{"value":"neon-h","name":"Gemini 4 Neon (High)"}]}]),
        );
        assert_eq!(selected.model.as_deref(), Some("Gemini 4 Neon"));
        assert_eq!(selected.effort.as_deref(), Some("High"));
        let managed = observe(
            json!([{"category":"model","currentValue":"orch","options":[{"value":"orch","name":"Orchestrator (Neon)"}]}]),
        );
        assert!(managed.managed && managed.effort.is_none());
        assert_eq!(
            managed.fallback.as_deref(),
            Some("Preferred model unavailable")
        );
    }

    #[test]
    fn acp_antigravity_preferred_notices_follow_model_family_aliases() {
        let mut request = extraction_request(".".into());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        request.execution.output.event_sender = Some(tx);
        let mut host = WorkflowHost::new(&request, None, None, false);
        let mut s = Session {
            provider: Some(HarnessKind::Antigravity),
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            session_id: "s".into(),
            cwd: ".".into(),
            config: Value::Null,
            commands: Value::Null,
            images: None,
            copilot: None,
            writable_agent: None,
        };
        let mut observe = |config| {
            s.config = config;
            host.session(&s).unwrap();
            let HarnessStreamEvent::Selection { evidence, .. } = rx.try_recv().unwrap() else {
                panic!("missing session evidence")
            };
            evidence
        };
        let unavailable = observe(json!([{
            "category": "model", "currentValue": "helium-high",
            "options": [{"value": "helium-high", "name": "Gemini Helium (High)"}]
        }]));
        assert_eq!(unavailable.model.as_deref(), Some("Gemini Helium"));
        assert_eq!(
            unavailable.fallback.as_deref(),
            Some("Preferred model unavailable")
        );
        for (label, id, expected_fallback) in [
            ("Gemini Neon (High)", "new-high", None),
            ("Gemini 4 Neon (High)", "legacy-high", None),
            (
                "Gemini Neon (Low)",
                "new-low",
                Some("Preferred effort unavailable"),
            ),
            (
                "Gemini 4 Neon (Low)",
                "legacy-low",
                Some("Preferred effort unavailable"),
            ),
            (
                "Orchestrator (Neon)",
                "orchestrator",
                Some("Preferred model unavailable"),
            ),
        ] {
            let observed = observe(json!([{
                "category": "model", "currentValue": id,
                "options": [{"value": id, "name": label}]
            }]));
            assert_eq!(observed.fallback.as_deref(), expected_fallback, "{label}");
        }
    }

    #[test]
    fn acp_replan_retains_markdown_contract_after_blocking_question() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd.clone());
        request.harness_role = Some(HarnessRole::Replan);
        request.output_format = StepArtifactFormat::Markdown;
        let (prompt, planning) = workflow_prompt(&request, "Original".into()).unwrap();
        assert!(planning && prompt.contains("Original"));
        for message in [
            prompt.clone(),
            plan_continuation(&request, &json!("Use option A")),
            plan_clarification_prompt(&request),
            interrupted_plan_continuation(&request),
        ] {
            assert!(
                message.contains("Do not restart the interview."),
                "{message}"
            );
            assert!(
                message.contains("only for a blocking question"),
                "{message}"
            );
            assert!(message.contains("<forgra_plan>"), "{message}");
            assert!(message.contains("</forgra_plan>"), "{message}");
            assert!(!message.contains("Prefer native"), "{message}");
            assert!(!message.contains("## Output Contract"), "{message}");
            assert!(!message.contains("one question at a time"), "{message}");
            assert!(!message.contains("Interview the user"), "{message}");
        }
        assert_eq!(
            prompt
                .matches("Leave all workspace files unchanged.")
                .count(),
            1,
            "{prompt}"
        );
        let interrupted = interrupted_plan_continuation(&request);
        assert_eq!(
            interrupted
                .matches("Leave all workspace files unchanged.")
                .count(),
            1,
            "{interrupted}"
        );
        let mut muse_request = request.clone();
        muse_request.harness = HarnessKind::Muse;
        let (muse_prompt, _) = workflow_prompt(&muse_request, "Original".into()).unwrap();
        assert!(
            muse_prompt.contains("native Muse user input"),
            "{muse_prompt}"
        );
        assert!(!muse_prompt.contains("ACP elicitation"), "{muse_prompt}");
        assert!(interrupted_plan_continuation(&muse_request).contains("native Muse user input"));
        assert!(!interrupted_plan_continuation(&muse_request).contains("ACP elicitation"));
        assert!(matches!(
            plan::classify("<forgra_plan>Revised</forgra_plan>"),
            plan::Reply::Plan("Revised")
        ));
    }

    #[test]
    fn acp_and_muse_plan_prompts_separate_output_contract_without_repeating_interview_rules() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let catalog = crate::prompt_catalog::PromptCatalog::load_from_owner(&cwd).unwrap();
        let rendered = catalog
            .render(
                "workflow.plan_implement_review.plan",
                None,
                &crate::prompt_catalog::PromptValues::new()
                    .with("user_prompt", "Build the requested feature.")
                    .with("input_json", "{}"),
            )
            .unwrap();
        for harness in [
            HarnessKind::Antigravity,
            HarnessKind::OpenCode,
            HarnessKind::Claude,
            HarnessKind::Copilot,
            HarnessKind::Muse,
        ] {
            let mut request = extraction_request(cwd.clone());
            request.harness = harness;
            request.harness_role = Some(HarnessRole::WorkflowPlan);
            request.output_format = StepArtifactFormat::Markdown;
            let (prompt, planning) = workflow_prompt(&request, rendered.clone()).unwrap();
            assert!(planning, "{harness:?}");
            assert!(
                prompt.starts_with(
                    "Read-only planning step. Leave all workspace files unchanged.\n\n"
                ),
                "{harness:?}: {prompt}"
            );
            let user_idx = prompt.find("## User Prompt").unwrap();
            let interview_idx = prompt.find("## Interview Instructions").unwrap();
            let contract_idx = prompt.find("## Output Contract").unwrap();
            assert!(
                user_idx < interview_idx && interview_idx < contract_idx,
                "{harness:?}: {prompt}"
            );
            assert!(prompt.contains("design tree"), "{harness:?}: {prompt}");
            assert!(
                prompt.contains("one question at a time"),
                "{harness:?}: {prompt}"
            );
            assert!(
                prompt.contains("recommended answer"),
                "{harness:?}: {prompt}"
            );
            assert!(
                prompt.contains("Explore the codebase instead"),
                "{harness:?}: {prompt}"
            );
            assert!(
                !prompt.contains("Ask the questions one at a time."),
                "{harness:?}: {prompt}"
            );
            assert!(!prompt.contains("one-by-one"), "{harness:?}: {prompt}");
            let contract = &prompt[contract_idx..];
            if harness.real_kind() == HarnessKind::Muse {
                assert!(
                    contract.contains("Prefer native Muse user input requests"),
                    "{harness:?}: {contract}"
                );
                assert!(
                    !contract.contains("ACP elicitation"),
                    "{harness:?}: {contract}"
                );
            } else {
                assert!(
                    contract.contains("Prefer native ACP elicitation requests"),
                    "{harness:?}: {contract}"
                );
            }
            assert!(
                contract.contains("wait for each answer before proceeding"),
                "{harness:?}: {contract}"
            );
            assert!(
                contract.contains("<forgra_plan>"),
                "{harness:?}: {contract}"
            );
            assert!(
                contract.contains("</forgra_plan>"),
                "{harness:?}: {contract}"
            );
            assert!(
                !contract.contains("one question at a time"),
                "{harness:?}: {contract}"
            );
            assert!(
                !contract.contains("Interview the user"),
                "{harness:?}: {contract}"
            );
            assert_eq!(
                prompt.matches("one question at a time").count(),
                1,
                "{harness:?}: {prompt}"
            );
            for follow_up in [
                plan_continuation(&request, &json!("Use option A")),
                plan_clarification_prompt(&request),
                interrupted_plan_continuation(&request),
            ] {
                assert!(
                    !follow_up.contains("one question at a time"),
                    "{harness:?}: {follow_up}"
                );
                assert!(
                    follow_up
                        .matches("Leave all workspace files unchanged.")
                        .count()
                        <= 1,
                    "{harness:?}: {follow_up}"
                );
            }
            assert_eq!(
                interrupted_plan_continuation(&request)
                    .matches("Leave all workspace files unchanged.")
                    .count(),
                1,
                "{harness:?}"
            );
        }
    }

    #[test]
    fn acp_plan_role_respects_json_extraction_schema() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let request = extraction_request(cwd);
        let (prompt, plan) = workflow_prompt(&request, request.prompt.clone()).unwrap();
        assert!(!plan && !prompt.contains("Markdown") && prompt.contains("Respond with JSON"));
    }

    #[test]
    fn acp_difficulty_prompt_uses_clean_contract_for_initial_and_repair_requests() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd);
        request.step_id = PLAN_DIFFICULTY_INVOCATION.into();
        request.prompt = "Assess the difficulty of the plan.".into();
        request.output_schema = json!({
            "title":"PlanDifficulty","type":"object","additionalProperties":false,
            "properties":{"difficulty":{"type":"string"},"reason":{"type":"string"}},
            "required":["difficulty","reason"]
        });
        for prompt in [
            request.prompt.clone(),
            format!(
                "{}\n\nThe previous response failed validation: expected a JSON object.",
                request.prompt
            ),
        ] {
            let mut numeric = request.clone();
            numeric.output_schema["properties"]["difficulty"]["type"] = json!("integer");
            let (text, plan) = workflow_prompt(&numeric, prompt.clone()).unwrap();
            assert!(!plan);
            assert!(text.ends_with(crate::artifacts::NUMERIC_CONTRACT));
            numeric.output_schema["properties"]["subtasks"] = json!({"type":"array"});
            let (extended, _) = workflow_prompt(&numeric, prompt.clone()).unwrap();
            assert!(extended.ends_with(crate::artifacts::SUBTASKS_CONTRACT));
            assert!(!text.contains("Respond with JSON matching this schema:"));
            let (rendered, plan) = workflow_prompt(&request, prompt).unwrap();
            assert!(!plan);
            assert!(rendered.contains("Include only `difficulty` and `reason`."));
            assert!(rendered.contains("Do not include extra keys or schema metadata"));
            assert!(!rendered.contains("\"title\": \"PlanDifficulty\""));
            assert!(!rendered.contains("\"properties\""));
            assert!(!rendered.contains("\"additionalProperties\": false"));
            assert!(!rendered.contains("Respond with JSON matching this schema:"));
        }
    }

    #[test]
    fn acp_other_json_workflow_prompts_keep_schema_transport_text() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd);
        request.output_schema = json!({
            "title":"ImplementationResult","type":"object",
            "properties":{"summary":{"type":"string"}},"required":["summary"]
        });
        let (prompt, plan) = workflow_prompt(&request, request.prompt.clone()).unwrap();
        assert!(!plan);
        assert!(prompt.contains("Respond with JSON matching this schema:"));
        assert!(prompt.contains("\"title\": \"ImplementationResult\""));
        assert!(!prompt.contains("Include only `difficulty` and `reason`."));
    }

    #[test]
    fn acp_labeling_prompt_uses_clean_contract_without_workspace_inspection() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd);
        request.step_id = PLAN_LABELING_INVOCATION.into();
        request.harness_role = Some(HarnessRole::Labeling);
        request.permission = PermissionPosture::ReadOnly;
        request.prompt = "Select labels for the plan.".into();
        request.output_schema = json!({
            "type":"object","additionalProperties":false,
            "properties":{"labels":{"type":"array","items":{"type":"string","enum":["bug","feature"]}}},
            "required":["labels"]
        });
        let (rendered, plan) = workflow_prompt(&request, request.prompt.clone()).unwrap();
        assert!(!plan);
        assert!(rendered.starts_with("Select labels for the plan."));
        assert!(!rendered.contains("Inspect the workspace"));
        assert!(rendered.contains("Include only `labels`"));
        assert!(!rendered.contains("Respond with JSON matching this schema:"));
        assert!(!rendered.contains("\"properties\""));
    }

    #[test]
    fn acp_queue_logs_redact_secrets_split_across_chunks() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let stdout = cwd.join("queue.stdout");
        let transcript = cwd.join("queue.md");
        let mut request = extraction_request(cwd);
        request.execution.output.stdout_log_path = Some(stdout.clone());
        request.execution.output.transcript_log_path = Some(transcript.clone());
        let mut host = WorkflowHost::new(&request, None, None, false);
        let mut pending = String::new();
        for chunk in ["API_", "KEY=example", "secret\n", "done\n"] {
            acp::emit_agent_chunk(&mut host, &mut pending, chunk).unwrap();
        }
        let text = std::fs::read_to_string(stdout).unwrap();
        assert_eq!(text, "API_KEY=[REDACTED]\ndone\n");
        let events = crate::artifacts::decode_transcript_events(
            &std::fs::read_to_string(transcript).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(events.iter().map(|e| e.body()).collect::<String>(), text);
    }
    #[test]
    fn acp_shell_command_requires_live_review_even_with_contained_locations() {
        let (_temp, cwd) = crate::test_support::temp_git_repo();
        let mut request = extraction_request(cwd.clone());
        request.execution.workspace.workspace_writable_root = Some(cwd.clone());
        let dialog = AcpDialog::new(&json!({"id":1,"method":"session/request_permission","params":{
            "toolCall":{"kind":"execute","rawInput":{"command":"read ../sample","cwd":cwd},"locations":[{"path":"README.md"}]},
            "options":[{"name":"Allow","optionId":"once","kind":"allow_once"}]
        }}), &request.options, false, &cwd).unwrap().unwrap();
        assert!(fingerprint(&dialog, &request).is_none());
    }

    #[test]
    fn acp_move_replay_requires_both_paths_within_the_workspace() {
        let (_temp, cwd) = crate::test_support::temp_git_repo();
        let mut request = extraction_request(cwd.clone());
        request.permission = PermissionPosture::WorkspaceWrite;
        request.execution.workspace.workspace_writable_root = Some(cwd);
        let check = |raw| {
            fingerprint(
                &AcpDialog {
                    opencode: false,
                    draft: None,
                    id: json!(1),
                    params: json!({"toolCall":{"kind":"move","rawInput":raw}}),
                    question: HarnessUserQuestion {
                        explain: None,
                        question: "Move file".into(),
                        kind: HarnessQuestionKind::AcpPermission,
                        options: vec![],
                        restored_indices: Vec::new(),
                    },
                    automatic: None,
                },
                &request,
            )
        };
        let original = check(json!({"from":"README.md","to":"renamed.md"})).unwrap();
        assert_ne!(
            Some(original),
            check(json!({"from":"README.md","to":"different.md"}))
        );
        assert!(check(json!({"from":"README.md"})).is_none());
        assert!(check(json!({"from":"README.md","to":"../outside"})).is_none());
    }

    #[test]
    fn acp_permission_fingerprint_distinguishes_non_utf8_worktree_edits() {
        let (_temp, cwd) = crate::test_support::temp_git_repo();
        std::fs::write(cwd.join("legacy.txt"), b"base \xa9\n").unwrap();
        crate::test_support::commit_all(&cwd, "base");
        let mut request = extraction_request(cwd.clone());
        request.permission = PermissionPosture::WorkspaceWrite;
        request.execution.workspace.workspace_writable_root = Some(cwd.clone());
        let dialog = AcpDialog {
            opencode: false,
            draft: None,
            id: json!(1),
            params: json!({"toolCall":{"kind":"edit","rawInput":{"file_path":"legacy.txt"}}}),
            question: HarnessUserQuestion {
                explain: None,
                question: "Edit file".into(),
                kind: HarnessQuestionKind::AcpPermission,
                options: vec![],
                restored_indices: Vec::new(),
            },
            automatic: None,
        };
        std::fs::write(cwd.join("legacy.txt"), b"x \xa9 y\n").unwrap();
        let first = fingerprint(&dialog, &request).unwrap();
        std::fs::write(cwd.join("legacy.txt"), b"x \xab y\n").unwrap();
        let second = fingerprint(&dialog, &request).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn claude_queue_recovery_requires_explicit_retry_after_uncertain_submission() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("item-acp.json");
        let marker = claude_submission_path(&path);
        write_json(&marker, &true).unwrap();
        for answer in [None, Some("yes")] {
            let error = AcpRecovery::for_queue(path.clone(), answer).unwrap_err();
            assert!(error.is::<approval::ApprovalStop>());
            assert!(read_json::<bool>(&marker).unwrap());
        }
        AcpRecovery::retry_queue(&path).unwrap();
        assert!(AcpRecovery::for_queue(path, None).unwrap().0.fresh);
    }

    #[test]
    fn acp_queue_recovery_starts_fresh_without_answer_and_accepts_explicit_form_decline() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let pause_path = cwd.join("queue-acp.json");
        let schema =
            json!({"type":"object","properties":{"keep":{"type":"string"}},"required":["keep"]});
        let pause = Pause {
            provider: None,
            pending_permissions: Default::default(),
            explain: None,
            step: "queue_conflict_resolution".into(),
            session: "s-1".into(),
            workspace: cwd.clone(),
            question: "Resolve form\nRequest tok".into(),
            fingerprint: None,
            form: Some(schema),
            form_identity: None,
            permission_options: None,
            text_options: None,
            clarification_sent: false,
            live_form_field: false,
            consumed: false,
            completed: false,
        };
        assert!(
            pause
                .validate_answer(acp::encode_dialog_selection(
                    json!({"acpRequest":"previous","index":2})
                ))
                .is_err()
        );
        write_json(&pause_path, &pause).unwrap();

        let (fresh_recovery, clarification) =
            AcpRecovery::for_queue(pause_path.clone(), None).unwrap();
        assert!(fresh_recovery.fresh);
        assert!(clarification.is_none());

        AcpRecovery::record_queue_answer(
            &pause_path,
            "Resolve form\nRequest tok\nSubmit form, Decline, Cancel",
            r#"{"action":"decline"}"#,
        )
        .unwrap();
        let (resumed, clarification) =
            AcpRecovery::for_queue(pause_path, Some(r#"{"action":"decline"}"#)).unwrap();
        assert!(!resumed.fresh);
        assert_eq!(
            resumed.answer,
            Some((
                "Resolve form\nRequest tok".into(),
                json!({"action": "decline"})
            ))
        );
        assert!(clarification.is_none());
    }

    #[tokio::test]
    async fn why_opencode_declines_shell_escalation_without_a_pause() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd.clone());
        request.harness = HarnessKind::OpenCode;
        request.execution.workspace.diagnostic = true;
        request.options.approval_policy = Some(ApprovalPolicy::Auto);
        let mut host = WorkflowHost::new(&request, None, None, false);
        for (command, allowed) in [("git status --short", true), ("cargo test", false)] {
            let dialog = AcpDialog::new_for(
                crate::acp::provider::Provider::OpenCode,
                &json!({
                    "id": 1,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": "s",
                        "toolCall": {"kind":"execute","name":"shell","rawInput":{"command":command}},
                        "options": [{"kind":"allow_once","optionId":"once","name":"Allow once"}]
                    }
                }),
                crate::harness_adapters::EffectiveApproval::LocalAuto,
                true,
                &cwd,
            ).unwrap().unwrap();
            let reply = host.immediate_answer(&dialog).unwrap().unwrap();
            assert_eq!(reply["outcome"]["optionId"] == "once", allowed);
        }
    }

    #[tokio::test]
    async fn acp_opencode_read_only_full_access_workflow_host_auto_allows_shell_without_pause() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let (_state, state_dir) = crate::test_support::temp_utf8_dir();
        let pause_path = state_dir.join("step-acp.json");
        let mut request = extraction_request(cwd.clone());
        request.harness = HarnessKind::OpenCode;
        request.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        request.permission = PermissionPosture::ReadOnly;
        request.execution.workspace.acp_recovery = Some(AcpRecovery {
            path: pause_path.clone(),
            answer: None,
            fresh: false,
        });
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        request.execution.output.event_sender = Some(events);
        let session = Session {
            provider: Some(HarnessKind::OpenCode),
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            session_id: "s".into(),
            cwd: cwd.clone(),
            config: Value::Null,
            commands: Value::Null,
            images: None,
            copilot: None,
            writable_agent: None,
        };
        let dialog = AcpDialog::new_for(
            crate::acp::provider::Provider::OpenCode,
            &json!({
                "id": 1,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "s",
                    "toolCall": {
                        "kind": "execute",
                        "name": "shell",
                        "rawInput": {"command": "git reset --hard", "cwd": "../other"}
                    },
                    "options": [
                        {"kind": "allow_once", "optionId": "once", "name": "Allow once"},
                        {"kind": "allow_always", "optionId": "always", "name": "Always allow"},
                        {"kind": "reject_once", "optionId": "deny", "name": "Reject"}
                    ]
                }
            }),
            crate::harness_adapters::EffectiveApproval::FullAccess,
            true,
            &cwd,
        )
        .unwrap()
        .unwrap();
        let allowed = Some(json!({"outcome":{"outcome":"selected","optionId":"once"}}));
        assert_eq!(dialog.automatic, allowed);
        let mut host = WorkflowHost::new(&request, Some(session), None, false);
        assert_eq!(host.immediate_answer(&dialog).unwrap(), allowed);
        assert!(received.try_recv().is_err());
        assert!(!pause_path.try_exists().unwrap());
    }

    #[tokio::test]
    async fn acp_unattended_form_replays_saved_answer_once() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let pause_path = cwd.join("step-acp.json");
        let schema =
            json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]});
        let prior = Pause {
            provider: Some(HarnessKind::Antigravity),
            pending_permissions: Default::default(),
            explain: None,
            step: "extract".into(),
            session: "s-form".into(),
            workspace: cwd.clone(),
            question: "Form?\nRequest tok".into(),
            fingerprint: None,
            form: Some(schema.clone()),
            form_identity: Some(format!(
                "{:x}",
                Sha256::digest(
                    json!({"sessionId":"s-form","message":"Form?","requestedSchema":schema})
                        .to_string()
                )
            )),
            permission_options: None,
            text_options: None,
            clarification_sent: false,
            live_form_field: false,
            consumed: false,
            completed: false,
        };
        write_json(&pause_path, &prior).unwrap();
        let mut request = extraction_request(cwd.clone());
        request.execution.workspace.acp_recovery = Some(AcpRecovery {
            path: pause_path.clone(),
            answer: Some((
                prior.question.clone(),
                json!({"action":"accept","content":{"name":"forgra"}}),
            )),
            fresh: false,
        });
        let mut host = WorkflowHost::new(
            &request,
            Some(Session {
                provider: Some(HarnessKind::Antigravity),
                completed_compaction_ids: Default::default(),
                last_session_usd: None,
                opencode_context: None,
                session_id: "s-form".into(),
                cwd: cwd.clone(),
                config: Value::Null,
                commands: Value::Null,
                images: None,
                copilot: None,
                writable_agent: None,
            }),
            Some(Arc::new(Mutex::new(prior))),
            false,
        );
        let dialog = AcpDialog::new(
            &json!({
                "id": 7,
                "method": "elicitation/create",
                "params": {"sessionId": "s-form", "message": "Form?", "requestedSchema": schema}
            }),
            &request.options,
            false,
            &cwd,
        )
        .unwrap()
        .unwrap();
        let mut changed = dialog.clone();
        changed.params["message"] = json!("Different question");
        assert_eq!(host.immediate_answer(&changed).unwrap(), None);
        assert_eq!(
            host.immediate_answer(&dialog).unwrap(),
            Some(json!({"action":"accept","content":{"name":"forgra"}}))
        );
        assert_eq!(host.immediate_answer(&dialog).unwrap(), None);
        let second = host.question(&dialog).unwrap().await.unwrap();
        assert!(matches!(second, DialogAnswer::Pause(_)));
    }

    #[test]
    fn explanation_acp_workflow_honors_automatic_permissions_and_rejects_questions() {
        let (_temp, cwd) = crate::test_support::temp_utf8_dir();
        let mut request = extraction_request(cwd.clone());
        request.harness_role = Some(HarnessRole::Explain);
        request.execution.workspace.explanation = true;

        let mut host = WorkflowHost::new(&request, None, None, false);
        assert!(!host.inspection_only());

        let auto_reply = json!({"outcome":{"outcome":"selected","optionId":"allow-once"}});
        let mut perm_dialog = AcpDialog {
            opencode: false,
            draft: None,
            id: json!(1),
            params: json!({}),
            question: HarnessUserQuestion {
                explain: None,
                question: "Allow edit?".into(),
                options: Vec::new(),
                kind: HarnessQuestionKind::AcpPermission,
                restored_indices: Vec::new(),
            },
            automatic: Some(auto_reply.clone()),
        };
        assert_eq!(
            workflow_immediate_answer_inner(&mut host, &perm_dialog).unwrap(),
            Some(auto_reply)
        );
        perm_dialog.automatic = None;
        assert_eq!(
            workflow_immediate_answer_inner(&mut host, &perm_dialog).unwrap(),
            Some(json!({"outcome":{"outcome":"cancelled"}}))
        );

        let user_question = AcpDialog {
            opencode: false,
            draft: None,
            id: json!(2),
            params: json!({}),
            question: HarnessUserQuestion {
                explain: None,
                question: "Which option?".into(),
                options: Vec::new(),
                kind: HarnessQuestionKind::AcpForm,
                restored_indices: Vec::new(),
            },
            automatic: None,
        };
        assert!(workflow_immediate_answer_inner(&mut host, &user_question).is_err());

        // Diagnostic tasks remain inspection_only.
        let mut diag_request = extraction_request(cwd);
        diag_request.harness_role = Some(HarnessRole::Explain);
        diag_request.execution.workspace.diagnostic = true;
        let diag_host = WorkflowHost::new(&diag_request, None, None, false);
        assert!(diag_host.inspection_only());
    }
}
