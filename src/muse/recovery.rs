use super::*;
use crate::artifacts::{ArtifactStore, read_json, write_json};
use crate::harness_adapters::{HarnessQuestionKind, HarnessRequest, HarnessUserQuestion};
use crate::muse_trust::Policy;
use crate::trust_store::sha256_hex;
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub(crate) struct Recovery {
    pub path: Utf8PathBuf,
    pub fresh: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Pending {
    pub identity: String,
    pub question: HarnessUserQuestion,
    pub choices: Vec<String>,
    pub answer: Option<Value>,
    pub submitted: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub version: u8,
    pub owner: Utf8PathBuf,
    pub workspace: Utf8PathBuf,
    pub cwd: Utf8PathBuf,
    pub target: Option<Utf8PathBuf>,
    pub invocation: String,
    pub policy: Policy,
    pub session: String,
    pub cursor: String,
    pub command: Option<Uuid>,
    pub turn: Option<String>,
    pub complete: bool,
    #[serde(default)]
    pub attempt: u32,
    pub prompt_sha256: Option<String>,
    #[serde(default)]
    pub result: Option<run::Outcome>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub forked_from: Option<(String, Uuid)>,
    #[serde(default)]
    pub turn_cursor: Option<String>,
    #[serde(default)]
    pub activity: events::Activity,
    pub pending: Option<Pending>,
    pub clarification: bool,
    pub head: Option<String>,
    pub index: Option<String>,
    pub edits: Option<String>,
}

impl State {
    // Version 1 chat targets were the launch directory, even inside a
    // subdirectory or managed worktree. Version 2 pins the verified owner,
    // including when that owner happens to equal the launch directory.
    pub(super) const OWNER_BOUND_CHAT: u8 = 2;

    pub(super) fn bind_chat_target(&mut self, target: &Utf8Path) {
        if self.version == 1 && self.invocation == "chat" && self.target.as_ref() == Some(&self.cwd)
        {
            self.target = Some(target.to_owned());
            self.version = Self::OWNER_BOUND_CHAT;
        }
    }

    // Forked sessions on MSP v1 omit createdByClient. Bind them to the
    // original session and the exact command that created the child.
    pub fn owns_session(&self, session: &Value) -> bool {
        session["sessionId"] == self.session
            && session["workspaceRoot"].as_str().map(Utf8Path::new) == Some(&self.workspace)
            && match &self.forked_from {
                None => {
                    session["createdByClient"]["name"] == "forgra"
                        && session["forkedFrom"].is_null()
                }
                Some((parent, command)) => {
                    session["forkedFrom"]["sessionId"] == *parent
                        && session["forkedFrom"]["commandId"] == json!(command)
                        && session["forkedFrom"]["isRewind"] != true
                }
            }
    }

    pub fn save(&self) -> Result<()> {
        if !self.owner.as_str().is_empty() {
            write_json(&self.owner, self)?;
        }
        Ok(())
    }

    // Keep the original in place until the fresh turn's atomic save succeeds.
    pub fn archive_for_retry(self) -> Result<()> {
        let history = self
            .owner
            .with_extension(format!("{}.history", Uuid::now_v7()));
        let original = std::fs::read_to_string(&self.owner)?;
        let current: Self = serde_json::from_str(&original)?;
        ensure!(
            serde_json::to_value(current)? == serde_json::to_value(self)?,
            "Muse recovery record changed. Review the current turn before retrying."
        );
        ensure!(
            crate::artifacts::write_atomic_text_noclobber(&history, &original)?,
            "Muse retry history already exists at {history}"
        );
        Ok(())
    }

    fn git_state(&self) -> Result<(String, String, Option<String>)> {
        use crate::git::{GitRepo, run_git_bytes_at};
        let head = GitRepo::head_sha_at(&self.workspace)?;
        let index = sha256_hex(&run_git_bytes_at(
            &self.workspace,
            ["ls-files", "--stage", "-z"],
        )?);
        let permission = self
            .pending
            .as_ref()
            .is_some_and(|p| p.question.kind == HarnessQuestionKind::MusePermission);
        let edits = if permission || (self.complete && self.policy.write) {
            let diff = GitRepo::diff_binary_without_index_mutation(&self.workspace)?;
            Some(sha256_hex(diff.as_bytes()))
        } else {
            None
        };
        Ok((head, index, edits))
    }

    pub fn snapshot(&mut self) -> Result<()> {
        let (head, index, edits) = self.git_state()?;
        self.head = Some(head);
        self.index = Some(index);
        self.edits = edits;
        Ok(())
    }

    pub fn verify_snapshot(&self) -> Result<()> {
        let (head, index, edits) = self.git_state()?;
        ensure!(
            self.head.as_ref() == Some(&head)
                && self.index.as_ref() == Some(&index)
                && self.edits == edits,
            "Muse workspace changed. Retry explicitly."
        );
        Ok(())
    }

    pub(super) fn completed_result(
        self,
        policy: &Policy,
        prompt: &str,
    ) -> Result<Option<run::Outcome>> {
        let previous = self
            .prompt_sha256
            .as_deref()
            .context("Missing Muse prompt identity. Retry explicitly.")?;
        if self.policy.write {
            self.verify_snapshot()?;
        }
        let result = self
            .result
            .context("Missing durable Muse result. Inspect the workspace and retry explicitly.")?;
        if previous == sha256_hex(prompt.as_bytes()) {
            return Ok(Some(result));
        }
        // Structured repairs and queue clarifications can share the attempt.
        // A change in shell isolation only permits reuse of the exact result.
        ensure!(
            self.policy.can_resume(policy),
            "Muse prompt changed since the sandboxed turn. Retry explicitly."
        );
        Ok(None)
    }
}

impl Recovery {
    pub(super) fn prior(
        &self,
        req: &HarnessRequest,
        root: &Utf8Path,
        chat: bool,
        policy: &Policy,
    ) -> Result<Option<State>> {
        if !self.path.try_exists()? {
            return Ok(None);
        }
        let mut saved = Self::load(&self.path)?;
        // Explicit step Retry must not bypass confirmation or discard an
        // interrupted writable turn, even when a provider question is pending.
        let interrupted_write = !chat && !saved.complete && saved.policy.write;
        if (self.fresh && !interrupted_write)
            || (!chat
                && saved.complete
                && saved.result.is_some()
                && saved.attempt != req.execution.control.attempt)
        {
            return Ok(None);
        }
        let target = &req.execution.workspace.catalog_root;
        if chat
            && req.harness_role != Some(crate::workflows::types::HarnessRole::WorkflowAsk)
            && let Some(target) = target
        {
            saved.bind_chat_target(target);
        }
        ensure!(
            saved.workspace == root
                && saved.cwd == req.cwd
                && saved.target == *target
                && saved.invocation == req.step_id,
            "Muse workspace or invocation changed. Retry explicitly or use /fresh."
        );
        ensure!(
            saved.policy.matches_except_sandbox(policy),
            "Muse restrictions changed. Inspect retained work before retrying."
        );
        if !chat || !saved.complete {
            ensure!(
                saved.model == req.options.model && saved.effort == req.options.effort,
                "Muse selection changed. Restore the original model and effort before retrying."
            );
        }
        Ok(Some(saved))
    }

    pub fn task(
        kind: crate::workflows::types::HarnessKind,
        store: &ArtifactStore,
        invocation: &str,
        fresh: bool,
    ) -> Option<Self> {
        (kind.real_kind() == crate::workflows::types::HarnessKind::Muse).then(|| Self {
            path: Self::path(store, invocation),
            fresh,
        })
    }
    pub fn path(store: &ArtifactStore, invocation: &str) -> Utf8PathBuf {
        store
            .root()
            .join(format!("muse-{}.json", sha256_hex(invocation.as_bytes())))
    }
    pub(super) fn load(path: &Utf8Path) -> Result<State> {
        // Keep an invalid sidecar from quarantining its owning task or queue item.
        let state: State = read_json(path)
            .map_err(|_| anyhow::anyhow!("Unreadable Muse recovery record at {path}"))?;
        ensure!(
            (state.version == 1
                || (state.version == State::OWNER_BOUND_CHAT && state.invocation == "chat"))
                && state.result.as_ref().is_none_or(|o| state.complete
                    && o.actual.thread_id.as_ref() == Some(&state.session)
                    && o.actual.turn_id == state.turn
                    && !o.text.trim().is_empty()
                    && o.question.is_none())
                && state
                    .forked_from
                    .as_ref()
                    .is_none_or(|(parent, command)| !parent.is_empty()
                        && parent != &state.session
                        && command.get_version_num() == 7)
                && state.owner == path
                && !state.session.is_empty()
                && !state.cursor.is_empty()
                && !state.invocation.is_empty()
                && state.workspace.is_absolute()
                && state.cwd.starts_with(&state.workspace)
                && state.command.is_some_and(|c| c.get_version_num() == 7)
                && (!state.complete || state.turn.as_deref().is_some_and(|t| !t.is_empty()))
                && (!state.complete || state.pending.is_none())
                && state
                    .pending
                    .as_ref()
                    .is_none_or(|p| p.question.kind.is_muse()
                        && !p.identity.is_empty()
                        && !p.question.options.is_empty()),
            "invalid or foreign Muse recovery record at {path}"
        );
        if let Some(p) = &state.pending {
            ensure!(
                state.head.is_some()
                    && state.index.is_some()
                    && crate::acp::question_request_token(&p.question.question).is_some()
                    && p.submitted.is_none_or(|id| id.get_version_num() == 7)
                    && (p.question.kind != HarnessQuestionKind::MusePermission
                        || (state.turn.is_some() && p.choices.len() == p.question.options.len())),
                "Incomplete Muse request at {path}"
            );
            if let Some(value) = &p.answer {
                p.validate(value)?;
            }
        }
        Ok(state)
    }
    pub fn validate(path: &Utf8Path) -> Result<()> {
        Self::load(path).map(|_| ())
    }
    pub fn retry(path: &Utf8Path) -> Result<()> {
        if path.try_exists()? {
            Self::validate(path)?;
            let history = path.with_extension(format!("{}.history", Uuid::now_v7()));
            std::fs::rename(path, history)?;
        }
        Ok(())
    }
    pub fn validate_queue(path: &Utf8Path, token: &str) -> Result<()> {
        let state = Self::load(path)?;
        let pending = state
            .pending
            .context("Missing pending Muse conflict request")?;
        ensure!(
            state.invocation == "queue_conflict_resolution"
                && crate::acp::question_request_token(&pending.question.question) == Some(token),
            "Muse conflict request changed"
        );
        Ok(())
    }
    pub fn clears_model(
        path: &Utf8Path,
        model: Option<&str>,
        chat_owner: Option<&Utf8Path>,
    ) -> Result<bool> {
        let mut state = Self::load(path)?;
        // Check ownership before asking for grants, even if changing policy
        // or clearing the model will start a new provider session.
        if let Some(target) = chat_owner {
            state.bind_chat_target(target);
            ensure!(
                state.target.as_deref() == Some(target),
                "Muse repository owner changed. Use /fresh."
            );
        }
        Ok(state.complete && state.model.is_some() && model.is_none())
    }
    pub fn needs_handoff(path: &Utf8Path, req: &HarnessRequest) -> Result<bool> {
        let state = Self::load(path)?;
        let current = crate::muse_trust::inspect_policy(req, true)?;
        let grant_restorable = state.policy.trusted
            && !current.trusted
            && state.policy.matches_posture_except_trust(&current);
        Ok(state.complete
            && ((state.model.is_some() && req.options.model.is_none())
                || state.cwd != req.cwd
                || (!state.policy.can_resume(&current) && !grant_restorable)))
    }
    pub fn thread(path: &Utf8Path) -> Result<String> {
        let state = Self::load(path)?;
        ensure!(
            state.complete,
            "Previous Muse turn interrupted or delivery uncertain. Use /fresh for a new conversation."
        );
        Ok(state.session)
    }
    pub fn continuing(store: &ArtifactStore, invocation: &str, cwd: &Utf8Path) -> Result<bool> {
        let path = Self::path(store, invocation);
        if !path.try_exists()? {
            return Ok(false);
        }
        let s = Self::load(&path)?;
        let matches = s.cwd == cwd && s.invocation == invocation;
        if !matches && !s.complete {
            return Err(anyhow::anyhow!(
                "Muse workspace or invocation changed. Use Retry to start a fresh request."
            ))
            .context(crate::harness_adapters::approval::ApprovalStop);
        }
        Ok(matches)
    }
    pub fn answer(path: &Utf8Path, question: &str, value: &Value) -> Result<()> {
        let mut state = Self::load(path)?;
        state
            .policy
            .verify_saved_answer(&state.cwd, state.target.as_deref())?;
        let p = state.pending.as_mut().context("No pending Muse request")?;
        ensure!(
            question == p.question.question
                || question
                    .strip_prefix(&p.question.question)
                    .is_some_and(|suffix| suffix.starts_with('\n')),
            "Muse question changed"
        );
        ensure!(p.submitted.is_none(), "Muse decision already submitted");
        p.validate(value)?;
        let mut selection =
            json!({"museRequest":crate::acp::question_request_token(&p.question.question)});
        // Only a Markdown Plan interview has ended its turn. Native requests
        // retain positions only, never notes or echoed option text.
        let plan = state.turn.is_none()
            && matches!(
                p.question.kind,
                HarnessQuestionKind::MuseInput { multi: false, .. }
            );
        if plan {
            let i = index(value)?;
            selection["index"] = json!(i + 1);
            if let Some(notes) = value["notes"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                ensure!(
                    p.question.explain.as_ref().is_some_and(|id| !id.secret)
                        && crate::log_redaction::redact_transcript_text(notes) == notes,
                    "Sensitive Muse Plan answers require a live interview"
                );
                selection["notes"] = json!(notes);
            }
            p.plan_answer(&selection)?;
        } else if value["notes"].as_str().is_some_and(|s| !s.is_empty()) {
            anyhow::bail!("Muse free text and notes require a live interview. Retry in the TUI.");
        } else if matches!(
            p.question.kind,
            HarnessQuestionKind::MuseInput { multi: true, .. }
        ) {
            let indices = value["indices"]
                .as_array()
                .context("Select advertised Muse choices")?;
            ensure!(
                !indices.is_empty()
                    && indices.iter().all(|i| i
                        .as_u64()
                        .is_some_and(|i| i > 0 && i <= p.choices.len() as u64)),
                "Select advertised Muse choices"
            );
            selection["indices"] = json!(indices);
        } else {
            let i = index(value)?;
            ensure!(
                i < p.question.options.len() && p.question.kind.other_option_index() != Some(i),
                "Muse free text requires a live interview"
            );
            selection["index"] = json!(i + 1);
        }
        p.answer = Some(selection);
        state.save()
    }
}

impl Pending {
    pub fn plan_answer(&self, value: &Value) -> Result<String> {
        let i = index(value)?;
        let option = self
            .question
            .options
            .get(i)
            .context("Invalid Muse Plan selection")?;
        let notes = value["notes"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if self.question.kind.other_option_index() == Some(i) {
            return Ok(notes.context("Missing Muse Plan answer")?.to_owned());
        }
        Ok(match notes {
            Some(notes) => format!("{}\n{notes}", option.label),
            None => option.label.clone(),
        })
    }

    pub fn validate(&self, value: &Value) -> Result<()> {
        let id = crate::acp::question_request_token(&self.question.question)
            .context("Missing Muse request token")?;
        ensure!(
            value["acpRequest"] == id || value["museRequest"] == id,
            "Specify the exact Muse request token"
        );
        if self.question.kind == HarnessQuestionKind::MusePermission {
            ensure!(
                self.choices.get(index(value)?).is_some()
                    && value["indices"].as_array().is_none_or(Vec::is_empty),
                "Select an advertised one-time Muse choice"
            );
        }
        Ok(())
    }
}
pub(super) fn index(value: &Value) -> Result<usize> {
    value["index"]
        .as_u64()
        .and_then(|v| v.checked_sub(1))
        .and_then(|v| v.try_into().ok())
        .context("Expected a structured answer with a one-based index")
}
