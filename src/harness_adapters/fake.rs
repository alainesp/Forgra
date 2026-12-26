use super::deps::*;
use super::*;
use crate::harness_output::append_bytes_lossless;
use crate::skills::PinnedSkillSource;

#[derive(Debug, Clone)]
pub struct FakeAction {
    outcome: FakeOutcome,
    effects: Vec<FakeEffect>,
}

#[derive(Debug, Clone)]
enum FakeOutcome {
    #[cfg(test)]
    Usage(u64, u64, Box<FakeOutcome>),
    Json(Value),
    Text(String),
    AskUser(HarnessQuestionBatch),
    Stream {
        stdout: Vec<String>,
        stderr: Vec<String>,
        response: Value,
    },
    InvalidJson(String),
    Fail(String),
    #[cfg(test)]
    Timeout,
    WaitUntilCancelled,
}

#[derive(Debug, Clone)]
pub struct FakeEffect {
    kind: FakeEffectKind,
}

#[derive(Debug, Clone)]
enum FakeEffectKind {
    WriteFile {
        path: String,
        contents: String,
        stage: bool,
    },
    RunGit {
        args: Vec<String>,
    },
    LockGitIndex,
    IdleRecoveryNote {
        note: String,
    },
}

impl FakeAction {
    #[cfg(test)]
    pub(crate) fn with_usage(mut self, live: u64, final_tokens: u64) -> Self {
        self.outcome = FakeOutcome::Usage(live, final_tokens, Box::new(self.outcome));
        self
    }

    pub fn json(value: Value) -> Self {
        Self::new(FakeOutcome::Json(value))
    }

    pub fn json_with_effects(value: Value, effects: impl IntoIterator<Item = FakeEffect>) -> Self {
        Self {
            outcome: FakeOutcome::Json(value),
            effects: effects.into_iter().collect(),
        }
    }

    pub fn text(text: String) -> Self {
        Self::new(FakeOutcome::Text(text))
    }

    pub fn ask_user(question: impl Into<HarnessQuestionBatch>) -> Self {
        Self::new(FakeOutcome::AskUser(question.into()))
    }

    pub fn stream(stdout: Vec<String>, stderr: Vec<String>, response: Value) -> Self {
        Self::new(FakeOutcome::Stream {
            stdout,
            stderr,
            response,
        })
    }

    pub fn invalid_json(text: String) -> Self {
        Self::new(FakeOutcome::InvalidJson(text))
    }

    #[cfg(test)]
    pub(crate) fn timeout() -> Self {
        Self::new(FakeOutcome::Timeout)
    }
    pub fn fail(message: String) -> Self {
        Self::new(FakeOutcome::Fail(message))
    }

    pub fn wait_until_cancelled() -> Self {
        Self::new(FakeOutcome::WaitUntilCancelled)
    }

    fn new(outcome: FakeOutcome) -> Self {
        Self {
            outcome,
            effects: Vec::new(),
        }
    }
}

impl FakeEffect {
    pub fn write_file(path: String, contents: String) -> Self {
        Self {
            kind: FakeEffectKind::WriteFile {
                path,
                contents,
                stage: false,
            },
        }
    }

    pub fn write_file_and_stage(path: String, contents: String) -> Self {
        Self {
            kind: FakeEffectKind::WriteFile {
                path,
                contents,
                stage: true,
            },
        }
    }

    pub fn run_git<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            kind: FakeEffectKind::RunGit {
                args: args.into_iter().map(Into::into).collect(),
            },
        }
    }

    pub fn lock_git_index() -> Self {
        Self {
            kind: FakeEffectKind::LockGitIndex,
        }
    }

    pub fn idle_recovery_note(note: String) -> Self {
        Self {
            kind: FakeEffectKind::IdleRecoveryNote { note },
        }
    }
}

#[derive(Debug, Default)]
pub struct FakeHarnessAdapter {
    actions: Mutex<BTreeMap<String, VecDeque<FakeAction>>>,
    calls: Mutex<Vec<String>>,
    requests: Mutex<Vec<FakeHarnessCall>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeHarnessCall {
    pub output_schema: serde_json::Value,
    pub effective_approval: ApprovalPolicy,
    pub catalog_root: Option<Utf8PathBuf>,
    pub step_id: String,
    pub harness: HarnessKind,
    pub harness_role: Option<HarnessRole>,
    pub skill: Option<String>,
    pub skill_source: Option<PinnedSkillSource>,
    pub cwd: Utf8PathBuf,
    pub workspace_writable_root: Option<Utf8PathBuf>,
    pub prompt: String,
    pub timeout: Duration,
    pub permission: PermissionPosture,
    pub options: HarnessOptions,
    pub diagnostic: bool,
    pub image_attachments: Vec<HarnessImageAttachment>,
}

impl FakeHarnessAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_actions(actions: impl IntoIterator<Item = (String, Vec<FakeAction>)>) -> Self {
        let adapter = Self::new();
        {
            let mut guard = adapter.actions.lock().expect("fake actions lock");
            for (step, actions) in actions {
                guard.insert(step, actions.into());
            }
        }
        adapter
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("fake calls lock").clone()
    }

    pub fn requests(&self) -> Vec<FakeHarnessCall> {
        self.requests.lock().expect("fake requests lock").clone()
    }
}

#[async_trait]
impl HarnessAdapter for FakeHarnessAdapter {
    async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
        self.calls
            .lock()
            .expect("fake calls lock")
            .push(request.step_id.clone());
        let final_prompt = effective_fake_prompt(&request)?;
        self.requests
            .lock()
            .expect("fake requests lock")
            .push(FakeHarnessCall {
                output_schema: request.output_schema.clone(),
                effective_approval: super::approval::Resolution::workflow(&request).effective,
                catalog_root: request.execution.workspace.catalog_root.clone(),
                step_id: request.step_id.clone(),
                harness: request.harness,
                harness_role: request.harness_role,
                skill: request.skill.clone(),
                skill_source: request.skill_source.clone(),
                cwd: request.cwd.clone(),
                workspace_writable_root: request
                    .execution
                    .workspace
                    .workspace_writable_root
                    .clone(),
                prompt: final_prompt.clone(),
                timeout: request.timeout,
                permission: request.permission,
                options: request.options.clone(),
                diagnostic: request.execution.workspace.diagnostic,
                image_attachments: request.image_attachments.clone(),
            });
        let action = {
            let mut guard = self.actions.lock().expect("fake actions lock");
            let key = if guard.contains_key(&request.step_id) {
                &request.step_id
            } else {
                crate::artifacts::configuration_id(&request.step_id)
            };
            guard
                .get_mut(key)
                .and_then(VecDeque::pop_front)
                .ok_or_else(|| {
                    anyhow!("no fake action configured for step '{}'", request.step_id)
                })?
        };

        let FakeAction { outcome, effects } = action;
        execute_fake_effects(&request, effects).await?;
        fake_response(&request, final_prompt, outcome).await
    }
}

async fn fake_response(
    request: &HarnessRequest,
    final_prompt: String,
    outcome: FakeOutcome,
) -> Result<HarnessResponse> {
    match outcome {
        #[cfg(test)]
        FakeOutcome::Usage(live, final_tokens, outcome) => {
            let usage = crate::artifacts::StepUsageMetrics {
                tokens_written: live,
                ..Default::default()
            };
            request
                .execution
                .output
                .event_sender
                .as_ref()
                .unwrap()
                .send(HarnessStreamEvent::Usage {
                    step_id: request.step_id.clone(),
                    usage,
                    request_usage: Vec::new(),
                })
                .unwrap();
            let mut response = Box::pin(fake_response(request, final_prompt, *outcome)).await?;
            response.usage.tokens_written = final_tokens;
            Ok(response)
        }
        FakeOutcome::Json(value) => fake_json_response(request, final_prompt, value).await,
        FakeOutcome::Text(text) => fake_text_response(request, final_prompt, text).await,
        FakeOutcome::AskUser(user_question) => {
            let stdout = format!("Question: {}\n", user_question.first.question);
            emit_fake_output(request, &stdout, "").await?;
            Ok(build_fake_response(
                final_prompt,
                stdout,
                String::new(),
                None,
                Some(user_question),
            ))
        }
        FakeOutcome::Stream {
            stdout,
            stderr,
            response,
        } => {
            let mut stdout_text = emit_fake_chunks(request, stdout, StreamKind::Stdout).await?;
            let stderr_text = emit_fake_chunks(request, stderr, StreamKind::Stderr).await?;
            let json = serde_json::to_string(&response)?;
            emit_fake_output(request, &json, "").await?;
            stdout_text.push_str(&json);
            Ok(build_fake_response(
                final_prompt,
                stdout_text,
                stderr_text,
                Some(HarnessOutput::Json(response)),
                None,
            ))
        }
        FakeOutcome::InvalidJson(text) => {
            emit_fake_output(request, &text, "").await?;
            Ok(build_fake_response(
                final_prompt,
                text,
                String::new(),
                None,
                None,
            ))
        }
        #[cfg(test)]
        FakeOutcome::Timeout => {
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "request timed out").into())
        }
        FakeOutcome::Fail(message) => bail!("{message}"),
        FakeOutcome::WaitUntilCancelled => {
            request
                .execution
                .control
                .cancellation_token
                .cancelled()
                .await;
            emit_fake_output(request, "", "aborted by user").await?;
            bail!("aborted by user")
        }
    }
}

async fn fake_text_response(
    request: &HarnessRequest,
    final_prompt: String,
    text: String,
) -> Result<HarnessResponse> {
    emit_fake_output(request, &text, "").await?;
    Ok(build_fake_response(
        final_prompt,
        text.clone(),
        String::new(),
        Some(HarnessOutput::Markdown(text)),
        None,
    ))
}

async fn fake_json_response(
    request: &HarnessRequest,
    final_prompt: String,
    value: Value,
) -> Result<HarnessResponse> {
    let stdout = serde_json::to_string(&value)?;
    emit_fake_output(request, &stdout, "").await?;
    Ok(build_fake_response(
        final_prompt,
        stdout,
        String::new(),
        Some(HarnessOutput::Json(value)),
        None,
    ))
}

fn build_fake_response(
    final_prompt: String,
    stdout: String,
    stderr: String,
    output: Option<HarnessOutput>,
    user_question: Option<HarnessQuestionBatch>,
) -> HarnessResponse {
    HarnessResponse {
        stdout,
        stderr,
        final_prompt: Some(final_prompt),
        output,
        user_question,
        actual_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
    }
}

async fn execute_fake_effects(
    request: &HarnessRequest,
    effects: impl IntoIterator<Item = FakeEffect>,
) -> Result<()> {
    for effect in effects {
        execute_fake_effect(request, effect).await?;
    }
    Ok(())
}

async fn execute_fake_effect(request: &HarnessRequest, effect: FakeEffect) -> Result<()> {
    match effect.kind {
        FakeEffectKind::WriteFile {
            path,
            contents,
            stage,
        } => {
            write_fake_file(request, &path, contents)?;
            if stage {
                stage_fake_path(request, &path)?;
            }
        }
        FakeEffectKind::RunGit { args } => {
            run_fake_git(request, args)?;
        }
        FakeEffectKind::LockGitIndex => {
            lock_fake_git_index(request)?;
        }
        FakeEffectKind::IdleRecoveryNote { note } => {
            record_fake_idle_recovery_note(request, note).await?;
        }
    }
    Ok(())
}

fn write_fake_file(request: &HarnessRequest, path: &str, contents: String) -> Result<()> {
    let path = request.cwd.join(path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, contents)?;
    Ok(())
}

fn stage_fake_path(request: &HarnessRequest, path: &str) -> Result<()> {
    crate::git::run_git_status_at(&request.cwd, ["add", "--", path])
}

fn run_fake_git(request: &HarnessRequest, args: Vec<String>) -> Result<()> {
    crate::git::run_git_checked_at(&request.cwd, args.iter().map(String::as_str))?;
    Ok(())
}

fn lock_fake_git_index(request: &HarnessRequest) -> Result<()> {
    fs::write(request.cwd.join(".git").join("index.lock"), "locked")?;
    Ok(())
}

async fn record_fake_idle_recovery_note(request: &HarnessRequest, note: String) -> Result<()> {
    let note = if note.ends_with('\n') {
        note
    } else {
        format!("{note}\n")
    };
    request.execution.record_idle_recovery_note(note.trim());
    emit_fake_output(request, "", &note).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Stdout,
    Stderr,
}

fn effective_fake_prompt(request: &HarnessRequest) -> Result<String> {
    let prompt = prompt_with_requested_skill(request)?;
    let prompt = prompt_with_attachment_manifest(request, prompt)?;
    match request.output_format {
        StepArtifactFormat::Json => prompt_with_schema(&prompt, &request.output_schema),
        StepArtifactFormat::Markdown => Ok(prompt),
    }
}

async fn emit_fake_output(request: &HarnessRequest, stdout: &str, stderr: &str) -> Result<()> {
    let stdout = crate::log_redaction::scrub_images(stdout);
    let stderr = crate::log_redaction::scrub_images(stderr);
    let (stdout, stderr) = (stdout.as_ref(), stderr.as_ref());
    emit_fake_stream(
        request,
        StreamKind::Stdout,
        HarnessStreamEvent::Stdout {
            step_id: request.step_id.clone(),
            chunk: stdout.to_owned(),
        },
        stdout,
    )
    .await?;
    emit_fake_stream(
        request,
        StreamKind::Stderr,
        HarnessStreamEvent::Stderr {
            step_id: request.step_id.clone(),
            chunk: stderr.to_owned(),
        },
        stderr,
    )
    .await
}

async fn emit_fake_chunks(
    request: &HarnessRequest,
    chunks: Vec<String>,
    kind: StreamKind,
) -> Result<String> {
    let mut text = String::new();
    let mut filter = crate::log_redaction::ImageStream::default();
    for chunk in chunks.into_iter().map(Some).chain([None]) {
        let chunk = match chunk {
            Some(text) => filter.filter(&text),
            None => filter.finish(),
        };
        match kind {
            StreamKind::Stdout => emit_fake_output(request, &chunk, "").await?,
            StreamKind::Stderr => emit_fake_output(request, "", &chunk).await?,
        }
        text.push_str(&chunk);
    }
    Ok(text)
}

async fn emit_fake_stream(
    request: &HarnessRequest,
    kind: StreamKind,
    event: HarnessStreamEvent,
    text: &str,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let log_path = match kind {
        StreamKind::Stdout => request.execution.output.stdout_log_path.as_ref(),
        StreamKind::Stderr => request.execution.output.stderr_log_path.as_ref(),
    };
    if let Some(path) = log_path {
        append_bytes_lossless(path, text.as_bytes()).await?;
    }
    if let Some(sender) = request.execution.output.event_sender.as_ref() {
        let _ = sender.send(event);
    } else if let Some(path) = request.execution.output.transcript_log_path.as_ref() {
        append_bytes_lossless(path, text.as_bytes()).await?;
    }
    Ok(())
}
