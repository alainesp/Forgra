use super::deps::*;
use super::*;
use crate::harness_output::{
    BoundedByteTail, BoundedTextTail, append_bytes_lossless, append_bytes_lossless_blocking,
    format_harness_error_tail, format_harness_error_tail_from_normalized,
};
use crate::session_usage::{UsageCapture, UsageLedger};

const JSON_PENDING_WHITESPACE_CAP: usize = 8 * 1024;

pub(super) async fn run_claude_native(request: HarnessRequest) -> Result<HarnessResponse> {
    run_harness_command_with_builder(
        request,
        prompt_for_non_codex_harness_with_recovery,
        |request| {
            let mut command = harness_command(HarnessKind::Claude)?;
            command.arg("-p").arg(&request.prompt);
            optional_arg(&mut command, "--model", request.options.model.as_deref());
            optional_arg(&mut command, "--effort", request.options.effort.as_deref());
            if request.harness_role == Some(HarnessRole::WorkflowPlan) {
                command.arg("--permission-mode").arg("plan");
            }
            if request.output_format == StepArtifactFormat::Json {
                command.arg("--output-format").arg("json");
                command
                    .arg("--json-schema")
                    .arg(serde_json::to_string(&request.output_schema)?);
            }
            Ok(command)
        },
    )
    .await
}

pub(super) async fn run_opencode_native(request: HarnessRequest) -> Result<HarnessResponse> {
    if request.harness_role == Some(HarnessRole::WorkflowReview) {
        ensure_opencode_review_command(&request.cwd)?;
    }

    run_harness_command_with_builder(
        request,
        opencode_prompt_with_inline_json_schema,
        |request| {
            let mut command = harness_command(HarnessKind::OpenCode)?;
            command.arg("run");
            match request.harness_role {
                Some(HarnessRole::WorkflowPlan) => {
                    command.arg("--agent").arg("plan");
                }
                Some(HarnessRole::WorkflowReview) => {
                    command
                        .arg("--command")
                        .arg("review")
                        .arg("--agent")
                        .arg("plan");
                }
                _ => bail!(
                    "{} does not support native CLI routing for {}",
                    HarnessKind::OpenCode.display_name(),
                    role_label(request.harness_role)
                ),
            }
            if request.output_format == StepArtifactFormat::Json {
                command.arg("--format").arg("json");
            }
            command.arg("--dir").arg(request.cwd.as_str());
            optional_arg(&mut command, "--model", request.options.model.as_deref());
            optional_arg(&mut command, "--variant", request.options.effort.as_deref());
            command.arg(&request.prompt);
            Ok(command)
        },
    )
    .await
}

pub(super) async fn run_opencode_prompt(request: HarnessRequest) -> Result<HarnessResponse> {
    run_harness_command_with_builder(
        request,
        opencode_prompt_with_inline_json_schema,
        |request| {
            let mut command = harness_command(HarnessKind::OpenCode)?;
            command.arg("run");
            if request.output_format == StepArtifactFormat::Json {
                command.arg("--format").arg("json");
            }
            command.arg("--dir").arg(request.cwd.as_str());
            optional_arg(&mut command, "--model", request.options.model.as_deref());
            optional_arg(&mut command, "--variant", request.options.effort.as_deref());
            command.arg(&request.prompt);
            Ok(command)
        },
    )
    .await
}

fn opencode_prompt_with_inline_json_schema(
    request: &HarnessRequest,
    recovery: bool,
) -> Result<String> {
    let prompt = prompt_for_non_codex_harness_with_recovery(request, recovery)?;
    match request.output_format {
        StepArtifactFormat::Json => catalog_headless_prompt(request, &prompt),
        StepArtifactFormat::Markdown => Ok(prompt),
    }
}

pub(super) fn ensure_opencode_review_command(cwd: &Utf8PathBuf) -> Result<()> {
    let command_path = cwd.join(".opencode/commands/review.md");
    if !command_path.is_file() {
        bail!("OpenCode workflow review requires {}", command_path);
    }
    Ok(())
}

pub(super) const HEADLESS_RESPONSE_MARKER: &str = "FORGRA_JSON_RESPONSE_BEGIN";
pub(super) const HEADLESS_MARKDOWN_BEGIN_MARKER: &str = "FORGRA_MARKDOWN_RESPONSE_BEGIN";
pub(super) const HEADLESS_MARKDOWN_END_MARKER: &str = "FORGRA_MARKDOWN_RESPONSE_END";
pub(super) const HEADLESS_QUIT_KEYS: &[u8] = b"/quit\r\x04";
pub(super) const ANTIGRAVITY_AUTH_PROMPT_GRACE: Duration = Duration::from_secs(10);
pub(super) const ANTIGRAVITY_STARTUP_NO_OUTPUT_GRACE: Duration = Duration::from_secs(2);
pub(super) const ANTIGRAVITY_STARTUP_QUIET_GRACE: Duration = Duration::from_millis(250);
const HEADLESS_PROCESS_DRAIN_GRACE: Duration = Duration::from_millis(250);

pub(super) fn harness_idle_recovery_prompt(
    request: &HarnessRequest,
    original_prompt: &str,
) -> Result<String> {
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.idle_recovery",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new().with("prompt", original_prompt),
    )
}

pub(super) fn harness_idle_recovery_continuation(request: &HarnessRequest) -> Result<String> {
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.idle_recovery",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new(),
    )
}

pub(super) fn harness_idle_stall_error(
    harness: HarnessKind,
    idle_timeout: Duration,
    recoveries: u32,
) -> String {
    format!(
        "{} idle stall: no harness data was received for {}s after {} idle recovery attempt(s)",
        harness.display_name(),
        idle_timeout.as_secs(),
        recoveries
    )
}

pub(super) fn harness_idle_recovery_note(
    harness: HarnessKind,
    idle_timeout: Duration,
    recovery_index: u32,
    max_recoveries: u32,
    action: &str,
) -> String {
    format!(
        "[forgra] {} idle recovery {}/{}: no harness data received for {}s; {}.\n",
        harness.display_name(),
        recovery_index,
        max_recoveries,
        idle_timeout.as_secs(),
        action
    )
}

struct HeadlessPtyLoopState {
    prompt_sent: bool,
    quit_sent: bool,
    last_activity: Instant,
    idle_recoveries: u32,
    antigravity_prompt_ready_at: Instant,
    antigravity_prompts: AntigravityPromptState,
    terminal_queries: HeadlessTerminalQueryHandler,
    stdout: BoundedByteTail,
    output_scanner: HeadlessArtifactScanner,
}

impl HeadlessPtyLoopState {
    fn new(request: &HarnessRequest) -> Self {
        Self {
            prompt_sent: false,
            quit_sent: false,
            last_activity: Instant::now(),
            idle_recoveries: 0,
            antigravity_prompt_ready_at: Instant::now() + ANTIGRAVITY_STARTUP_NO_OUTPUT_GRACE,
            antigravity_prompts: AntigravityPromptState::default(),
            terminal_queries: HeadlessTerminalQueryHandler::default(),
            stdout: BoundedByteTail::default(),
            output_scanner: HeadlessArtifactScanner::new(request),
        }
    }

    fn recv_wait(
        &self,
        deadline: Option<Instant>,
        policy: HarnessIdleRecoveryPolicy,
        now: Instant,
    ) -> Duration {
        let remaining = deadline
            .map(|deadline| deadline.saturating_duration_since(now))
            .unwrap_or(Duration::MAX);
        remaining
            .min(self.idle_remaining(policy))
            .min(Duration::from_millis(50))
    }

    fn idle_remaining(&self, policy: HarnessIdleRecoveryPolicy) -> Duration {
        if self.prompt_sent && policy.enabled() {
            policy
                .idle_timeout
                .saturating_sub(self.last_activity.elapsed())
        } else {
            Duration::MAX
        }
    }

    fn mark_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    fn idle_timed_out(&self, policy: HarnessIdleRecoveryPolicy) -> bool {
        self.prompt_sent && policy.enabled() && self.last_activity.elapsed() >= policy.idle_timeout
    }

    fn idle_recoveries(&self) -> u32 {
        self.idle_recoveries
    }

    fn record_idle_recovery(&mut self) -> u32 {
        self.idle_recoveries += 1;
        self.idle_recoveries
    }

    fn send_prompt<W: std::io::Write>(&mut self, writer: &mut W, typed_prompt: &str) -> Result<()> {
        write_headless_prompt(writer, typed_prompt)?;
        self.prompt_sent = true;
        self.mark_activity();
        Ok(())
    }

    fn visible_terminal_chunk<W: std::io::Write>(
        &mut self,
        chunk: &[u8],
        writer: &mut W,
    ) -> Result<Vec<u8>> {
        self.mark_activity();
        self.terminal_queries.handle_chunk(chunk, writer)
    }

    fn flush_terminal_queries(&mut self) -> Vec<u8> {
        self.terminal_queries.flush_pending()
    }

    fn push_visible_chunk(&mut self, request: &HarnessRequest, chunk: &[u8]) {
        self.stdout.push(chunk);
        self.output_scanner.push(chunk);
        if !self.prompt_sent
            && request.harness.real_kind() == HarnessKind::Antigravity
            && !chunk.is_empty()
        {
            self.defer_antigravity_prompt();
        }
    }

    fn send_quit_if_output_ready<W: std::io::Write>(&mut self, writer: &mut W, chunk_seen: bool) {
        if self.prompt_sent && self.output_ready() && !self.quit_sent && chunk_seen {
            let _ = writer.write_all(HEADLESS_QUIT_KEYS);
            let _ = writer.flush();
            self.quit_sent = true;
        }
    }

    fn output_ready(&self) -> bool {
        self.output_scanner.output().is_some()
    }

    fn stdout_bytes(&self) -> &[u8] {
        self.stdout.as_bytes()
    }

    fn handle_antigravity_prompt<W: std::io::Write>(
        &mut self,
        request: &HarnessRequest,
        writer: &mut W,
        deadline: Option<Instant>,
    ) -> Result<AntigravityPromptAction> {
        let action = self.antigravity_prompts.handle_output(
            request,
            self.stdout.as_bytes(),
            writer,
            deadline,
        )?;
        match action {
            AntigravityPromptAction::Handled => {
                self.mark_activity();
                if !self.prompt_sent {
                    self.defer_antigravity_prompt();
                }
            }
            AntigravityPromptAction::Waiting => {
                if !self.prompt_sent {
                    self.defer_antigravity_prompt();
                }
            }
            AntigravityPromptAction::None => {}
        }
        Ok(action)
    }

    fn send_antigravity_prompt_if_ready<W: std::io::Write>(
        &mut self,
        request: &HarnessRequest,
        writer: &mut W,
        typed_prompt: &str,
        deadline: Option<Instant>,
    ) -> Result<bool> {
        if self.prompt_sent
            || request.harness.real_kind() != HarnessKind::Antigravity
            || Instant::now() < self.antigravity_prompt_ready_at
        {
            return Ok(false);
        }
        match self.handle_antigravity_prompt(request, writer, deadline)? {
            AntigravityPromptAction::None => {
                self.send_prompt(writer, typed_prompt)?;
                Ok(true)
            }
            AntigravityPromptAction::Handled | AntigravityPromptAction::Waiting => Ok(false),
        }
    }

    fn defer_antigravity_prompt(&mut self) {
        self.antigravity_prompt_ready_at = Instant::now() + ANTIGRAVITY_STARTUP_QUIET_GRACE;
    }

    fn finish(self) -> (BoundedByteTail, Option<HarnessOutput>) {
        (self.stdout, self.output_scanner.finish())
    }
}

pub(super) async fn run_headless_pty(request: HarnessRequest) -> Result<HarnessResponse> {
    tokio::task::spawn_blocking(move || run_headless_pty_blocking(request))
        .await
        .with_context(|| "joining headless pty worker")?
}

fn usage_capture(request: &HarnessRequest) -> Option<UsageCapture> {
    UsageCapture::new(
        request.harness,
        &request.execution.workspace.project_environment,
        request
            .execution
            .output
            .stdout_log_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|p| p.as_std_path()),
    )
}

fn poll_usage(
    request: &HarnessRequest,
    capture: &mut Option<UsageCapture>,
    ledger: &mut UsageLedger,
    final_read: bool,
) {
    if let Some(capture) = capture {
        capture.poll(ledger, final_read);
    }
    if ledger.take_changed()
        && let Some(tx) = &request.execution.output.event_sender
    {
        let (usage, request_usage) = ledger.snapshot();
        let _ = tx.send(HarnessStreamEvent::Usage {
            step_id: request.step_id.clone(),
            usage,
            request_usage,
        });
    }
}

pub(super) fn run_headless_pty_blocking(request: HarnessRequest) -> Result<HarnessResponse> {
    let mut capture = usage_capture(&request);
    let mut ledger = UsageLedger::default();
    let response = run_observed_pty(request.clone(), &mut capture, &mut ledger);
    poll_usage(&request, &mut capture, &mut ledger, true);
    let mut response = response?;
    (response.usage, response.request_usage) = ledger.snapshot();
    Ok(response)
}

fn run_observed_pty(
    mut request: HarnessRequest,
    capture: &mut Option<UsageCapture>,
    ledger: &mut UsageLedger,
) -> Result<HarnessResponse> {
    if request.harness.real_kind() == HarnessKind::Codex {
        bail!("Codex headless PTY execution has been replaced by codex app-server --stdio");
    }

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(headless_pty_size(&request))
        .with_context(|| "opening headless pty")?;
    let mut command = headless_command(&request)?;
    for (key, value) in std::env::vars_os() {
        command.env(key, value);
    }
    command.cwd(request.cwd.as_str());
    command.env("TERM", "xterm-256color");
    request
        .execution
        .workspace
        .project_environment
        .apply_to_pty_command(&mut command);

    if let Some(observer) = capture.as_ref() {
        command.args(&observer.args);
        for (key, value) in &observer.env {
            command.env(key, value);
        }
    }
    let pty_label = format!("{} headless pty", request.harness.display_name());
    let mut child = pair
        .slave
        .spawn_command(command)
        .with_context(|| format!("spawning {pty_label}"))?;
    let mut process_tree =
        PtyProcessTree::attach(child.as_ref(), &pty_label, ProcessTermination::ProcessTree);
    let mut killer = child.clone_killer();
    let mut reader = pair
        .master
        .try_clone_reader()
        .with_context(|| "opening headless pty reader")?;
    let mut writer = pair
        .master
        .take_writer()
        .with_context(|| "opening headless pty writer")?;
    let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if chunk_tx.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let semantic_request = request.clone();
    let base_prompt = prompt_for_non_codex_harness(&semantic_request)?;
    let final_prompt = catalog_headless_prompt(&request, &base_prompt)?;
    let typed_prompt = final_prompt.replace('\n', "\r\n");
    request.prompt = final_prompt;

    let deadline = headless_wall_deadline(request.timeout);
    let policy = request.execution.idle_recovery.policy;
    let mut state = HeadlessPtyLoopState::new(&request);
    if request.harness.real_kind() != HarnessKind::Antigravity
        && let Err(error) = state.send_prompt(&mut writer, &typed_prompt)
    {
        return fail_headless_pty(
            &mut process_tree,
            killer.as_mut(),
            child.as_mut(),
            &pty_label,
            error,
        );
    }

    loop {
        poll_usage(&request, capture, ledger, false);
        resize_headless_pty_if_needed(&mut request, pair.master.as_ref())?;
        if request.execution.control.cancellation_token.is_cancelled() {
            return fail_headless_pty(
                &mut process_tree,
                killer.as_mut(),
                child.as_mut(),
                &pty_label,
                anyhow!("aborted by user"),
            );
        }
        let now = Instant::now();
        if deadline.is_some_and(|deadline| now >= deadline) {
            let tail = normalized_tail(state.stdout_bytes());
            return fail_headless_pty(
                &mut process_tree,
                killer.as_mut(),
                child.as_mut(),
                &pty_label,
                anyhow!(
                    "harness headless pty timed out after {}s{}",
                    request.timeout.as_secs(),
                    tail
                ),
            );
        }

        let wait = state.recv_wait(deadline, policy, now);
        match chunk_rx.recv_timeout(wait) {
            Ok(chunk) => {
                let chunk = match state.visible_terminal_chunk(&chunk, &mut writer) {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        return fail_headless_pty(
                            &mut process_tree,
                            killer.as_mut(),
                            child.as_mut(),
                            &pty_label,
                            error,
                        );
                    }
                };
                if !chunk.is_empty() {
                    emit_headless_chunk(&request, &chunk)?;
                    state.push_visible_chunk(&request, &chunk);
                }
                state.send_quit_if_output_ready(&mut writer, !chunk.is_empty());
                if !state.output_ready()
                    && !chunk.is_empty()
                    && let Err(error) =
                        state.handle_antigravity_prompt(&request, &mut writer, deadline)
                {
                    return fail_headless_pty(
                        &mut process_tree,
                        killer.as_mut(),
                        child.as_mut(),
                        &pty_label,
                        error,
                    );
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if !state.output_ready() {
                    match state.handle_antigravity_prompt(&request, &mut writer, deadline) {
                        Ok(AntigravityPromptAction::Handled | AntigravityPromptAction::Waiting) => {
                            continue;
                        }
                        Ok(AntigravityPromptAction::None) => {}
                        Err(error) => {
                            return fail_headless_pty(
                                &mut process_tree,
                                killer.as_mut(),
                                child.as_mut(),
                                &pty_label,
                                error,
                            );
                        }
                    }
                }
                if let Err(error) = state.send_antigravity_prompt_if_ready(
                    &request,
                    &mut writer,
                    &typed_prompt,
                    deadline,
                ) {
                    return fail_headless_pty(
                        &mut process_tree,
                        killer.as_mut(),
                        child.as_mut(),
                        &pty_label,
                        error,
                    );
                }
                if state.idle_timed_out(policy) {
                    if state.idle_recoveries() >= policy.max_recoveries {
                        return fail_headless_pty(
                            &mut process_tree,
                            killer.as_mut(),
                            child.as_mut(),
                            &pty_label,
                            anyhow!(
                                "{}",
                                harness_idle_stall_error(
                                    request.harness,
                                    policy.idle_timeout,
                                    state.idle_recoveries()
                                )
                            ),
                        );
                    }
                    let recovery_index = state.record_idle_recovery();
                    let note = harness_idle_recovery_note(
                        request.harness,
                        policy.idle_timeout,
                        recovery_index,
                        policy.max_recoveries,
                        "sending the catalog recovery prompt to the headless PTY",
                    );
                    append_harness_stderr_note_blocking(&request, &note)?;
                    let recovery_prompt =
                        prompt_for_non_codex_harness_with_recovery(&semantic_request, true)
                            .and_then(|prompt| catalog_headless_prompt(&semantic_request, &prompt))?
                            .replace('\n', "\r\n");
                    if let Err(error) = writer
                        .write_all(recovery_prompt.as_bytes())
                        .and_then(|_| writer.write_all(b"\r"))
                        .with_context(|| "writing headless idle recovery continuation")
                    {
                        return fail_headless_pty(
                            &mut process_tree,
                            killer.as_mut(),
                            child.as_mut(),
                            &pty_label,
                            error,
                        );
                    }
                    if let Err(error) = writer
                        .flush()
                        .with_context(|| "flushing headless idle recovery continuation")
                    {
                        return fail_headless_pty(
                            &mut process_tree,
                            killer.as_mut(),
                            child.as_mut(),
                            &pty_label,
                            error,
                        );
                    }
                    state.mark_activity();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(status) = child
                    .try_wait()
                    .with_context(|| "checking headless pty process")?
                {
                    process_tree
                        .root_exited()
                        .with_context(|| "terminating surviving headless pty descendants")?;
                    let chunk = state.flush_terminal_queries();
                    if !chunk.is_empty() {
                        emit_headless_chunk(&request, &chunk)?;
                        state.push_visible_chunk(&request, &chunk);
                    }
                    let (stdout, output) = state.finish();
                    return finish_headless_response(&request, status, stdout, output);
                }
            }
        }

        if let Err(error) =
            state.send_antigravity_prompt_if_ready(&request, &mut writer, &typed_prompt, deadline)
        {
            return fail_headless_pty(
                &mut process_tree,
                killer.as_mut(),
                child.as_mut(),
                &pty_label,
                error,
            );
        }

        if let Some(status) = child
            .try_wait()
            .with_context(|| "checking headless pty process")?
        {
            process_tree
                .root_exited()
                .with_context(|| "terminating surviving headless pty descendants")?;
            while let Ok(chunk) = chunk_rx.try_recv() {
                let chunk = state.visible_terminal_chunk(&chunk, &mut writer)?;
                if !chunk.is_empty() {
                    emit_headless_chunk(&request, &chunk)?;
                    state.push_visible_chunk(&request, &chunk);
                }
            }
            let chunk = state.flush_terminal_queries();
            if !chunk.is_empty() {
                emit_headless_chunk(&request, &chunk)?;
                state.push_visible_chunk(&request, &chunk);
            }
            let (stdout, output) = state.finish();
            return finish_headless_response(&request, status, stdout, output);
        }
    }
}

fn write_headless_prompt<W: std::io::Write>(writer: &mut W, typed_prompt: &str) -> Result<()> {
    writer
        .write_all(typed_prompt.as_bytes())
        .with_context(|| "typing headless workflow prompt")?;
    writer.flush().with_context(|| "flushing headless prompt")?;
    Ok(())
}

fn terminate_headless_pty(
    process_tree: &mut PtyProcessTree,
    killer: &mut dyn portable_pty::ChildKiller,
    child: &mut dyn portable_pty::Child,
    label: &str,
) {
    let _ = process_tree.terminate(killer, label);
    let _ = child.wait();
}

fn fail_headless_pty<T>(
    process_tree: &mut PtyProcessTree,
    killer: &mut dyn portable_pty::ChildKiller,
    child: &mut dyn portable_pty::Child,
    label: &str,
    error: anyhow::Error,
) -> Result<T> {
    terminate_headless_pty(process_tree, killer, child, label);
    Err(error)
}

pub(super) fn finish_headless_response(
    request: &HarnessRequest,
    status: portable_pty::ExitStatus,
    stdout: BoundedByteTail,
    output: Option<HarnessOutput>,
) -> Result<HarnessResponse> {
    let stdout = stdout.to_string_lossy();
    if !status.success() {
        let tail = format_harness_error_tail(&stdout);
        bail!(
            "harness headless pty exited with status {}{}",
            format_pty_status(&status),
            tail
        );
    }
    if let Some(output) = output {
        return Ok(HarnessResponse {
            stdout,
            stderr: String::new(),
            final_prompt: Some(request.prompt.clone()),
            output: Some(output),
            user_question: None,
            actual_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
        });
    }
    match request.output_format {
        StepArtifactFormat::Json => {
            let tail = format_harness_error_tail(&stdout);
            bail!(
                "harness headless pty output did not contain valid JSON matching the schema{tail}"
            )
        }
        StepArtifactFormat::Markdown => {
            let tail = format_harness_error_tail(&stdout);
            bail!(
                "harness headless pty output did not contain a Markdown artifact between {HEADLESS_MARKDOWN_BEGIN_MARKER} and {HEADLESS_MARKDOWN_END_MARKER}{tail}"
            )
        }
    }
}

pub(super) fn format_pty_status(status: &portable_pty::ExitStatus) -> String {
    match status.signal() {
        Some(signal) => format!("signal {signal}"),
        None => format!("code {}", status.exit_code()),
    }
}

pub(super) fn headless_command(request: &HarnessRequest) -> Result<CommandBuilder> {
    let harness = request.harness.real_kind();
    let mut command = match harness {
        HarnessKind::Codex => {
            bail!("Codex headless PTY execution has been replaced by codex app-server --stdio")
        }
        _ => {
            let executable = resolve_command(harness.command_name())?;
            CommandBuilder::new(executable.as_os_str())
        }
    };
    match harness {
        HarnessKind::Codex => unreachable!("Codex headless PTY returns above"),
        HarnessKind::Claude => {
            optional_builder_arg(&mut command, "--model", request.options.model.as_deref());
            optional_builder_arg(&mut command, "--effort", request.options.effort.as_deref());
        }
        HarnessKind::OpenCode => {
            command.arg("run");
            command.arg("--interactive");
            optional_builder_arg(&mut command, "--model", request.options.model.as_deref());
            optional_builder_arg(&mut command, "--variant", request.options.effort.as_deref());
        }
        HarnessKind::Antigravity => {
            for arg in antigravity_headless_args(request) {
                command.arg(arg);
            }
        }
        HarnessKind::FakeCodex
        | HarnessKind::FakeClaude
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode => {
            unreachable!("real_kind normalizes fake harness variants")
        }
    }
    Ok(command)
}

pub(super) fn antigravity_headless_args(request: &HarnessRequest) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(model) = request.options.model.as_deref() {
        args.push("--model".to_owned());
        args.push(antigravity_model_arg(
            model,
            request.options.effort.as_deref(),
        ));
    }
    if request.options.full_access_requested() {
        args.push("--dangerously-skip-permissions".to_owned());
    } else if request.permission == PermissionPosture::ReadOnly {
        args.push("--sandbox".to_owned());
    }
    args
}

#[derive(Debug, Default)]
pub(super) struct AntigravityPromptState {
    trust_answered: bool,
    auth_seen_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AntigravityHeadlessPrompt {
    WorkspaceTrust,
    SignInRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AntigravityPromptAction {
    None,
    Handled,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AntigravityWorkspaceTrustAnswer {
    Trust,
    Decline,
}

impl AntigravityPromptState {
    pub(super) fn handle_output<W: std::io::Write>(
        &mut self,
        request: &HarnessRequest,
        stdout: &[u8],
        writer: &mut W,
        deadline: Option<Instant>,
    ) -> Result<AntigravityPromptAction> {
        if request.harness.real_kind() != HarnessKind::Antigravity {
            return Ok(AntigravityPromptAction::None);
        }

        let screen = antigravity_headless_prompt_screen(request, stdout);
        match detect_antigravity_headless_prompt(&screen) {
            Some(AntigravityHeadlessPrompt::WorkspaceTrust) if !self.trust_answered => {
                match ask_antigravity_workspace_trust(request, deadline)? {
                    AntigravityWorkspaceTrustAnswer::Trust => {
                        writer
                            .write_all(b"\r")
                            .with_context(|| "answering Antigravity workspace trust prompt")?;
                        writer
                            .flush()
                            .with_context(|| "flushing Antigravity workspace trust answer")?;
                        self.trust_answered = true;
                        self.auth_seen_at = None;
                        Ok(AntigravityPromptAction::Handled)
                    }
                    AntigravityWorkspaceTrustAnswer::Decline => {
                        let _ = writer.write_all(b"\x1b[B\r");
                        let _ = writer.flush();
                        bail!("Antigravity workspace trust was declined by the user")
                    }
                }
            }
            Some(AntigravityHeadlessPrompt::SignInRequired) => {
                let first_seen = *self.auth_seen_at.get_or_insert_with(Instant::now);
                if first_seen.elapsed() >= ANTIGRAVITY_AUTH_PROMPT_GRACE {
                    bail!("{}", antigravity_auth_required_message(&request.cwd));
                }
                Ok(AntigravityPromptAction::Waiting)
            }
            _ => {
                self.auth_seen_at = None;
                Ok(AntigravityPromptAction::None)
            }
        }
    }
}

pub(super) fn detect_antigravity_headless_prompt(text: &str) -> Option<AntigravityHeadlessPrompt> {
    let normalized = normalize_plain_text(text);
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("do you trust the contents of this project") {
        Some(AntigravityHeadlessPrompt::WorkspaceTrust)
    } else if lower.contains("you are currently not signed in") {
        Some(AntigravityHeadlessPrompt::SignInRequired)
    } else {
        None
    }
}

fn antigravity_headless_prompt_screen(request: &HarnessRequest, stdout: &[u8]) -> String {
    let screen = replay_headless_terminal_text(request.execution.terminal.terminal_size, stdout);
    if screen.trim().is_empty() {
        normalize_plain_text(&String::from_utf8_lossy(stdout))
    } else {
        screen
    }
}

fn ask_antigravity_workspace_trust(
    request: &HarnessRequest,
    deadline: Option<Instant>,
) -> Result<AntigravityWorkspaceTrustAnswer> {
    let Some((sender, _receiver)) = request.execution.live_question_channels() else {
        bail!(
            "{}",
            antigravity_workspace_trust_unavailable_message(&request.cwd)
        );
    };

    let options = antigravity_workspace_trust_options();
    sender
        .send(HarnessStreamEvent::UserQuestion {
            step_id: request.step_id.clone(),
            user_question: HarnessUserQuestion {
                question: antigravity_workspace_trust_question(&request.cwd),
                options,
                kind: HarnessQuestionKind::AntigravityWorkspaceTrust,
            },
        })
        .map_err(|_| {
            anyhow!(
                "live harness event channel closed while sending Antigravity workspace trust request"
            )
        })?;

    let answer =
        wait_for_headless_live_answer_blocking(request, deadline, "Antigravity workspace trust")?;
    Ok(if answer.selected_index == 0 {
        AntigravityWorkspaceTrustAnswer::Trust
    } else {
        AntigravityWorkspaceTrustAnswer::Decline
    })
}

fn wait_for_headless_live_answer_blocking(
    request: &HarnessRequest,
    deadline: Option<Instant>,
    label: &str,
) -> Result<HarnessLiveAnswer> {
    let Some(receiver) = &request.execution.control.live_answer_receiver else {
        bail!(
            "{}",
            antigravity_workspace_trust_unavailable_message(&request.cwd)
        );
    };
    loop {
        if request.execution.control.cancellation_token.is_cancelled() {
            bail!("aborted by user");
        }
        let wait = if let Some(deadline) = deadline {
            let now = Instant::now();
            if now >= deadline {
                bail!(
                    "harness headless pty timed out after {}s while waiting for {label}",
                    request.timeout.as_secs()
                );
            }
            deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(50))
        } else {
            Duration::from_millis(50)
        };
        let result = {
            let guard = receiver.lock().expect("live answer receiver lock");
            guard.recv_timeout(wait)
        };
        match result {
            Ok(answer) => return Ok(answer),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                bail!("live harness answer receiver closed while waiting for {label}")
            }
        }
    }
}

fn antigravity_workspace_trust_options() -> Vec<UserQuestionOption> {
    vec![
        UserQuestionOption {
            label: "Yes, I trust this folder".to_owned(),
            description: "Continue this Antigravity run in the current workspace.".to_owned(),
            recommended: true,
        },
        UserQuestionOption {
            label: "No, exit".to_owned(),
            description: "Decline the Antigravity workspace prompt and stop this task.".to_owned(),
            recommended: false,
        },
    ]
}

fn antigravity_workspace_trust_question(cwd: &Utf8PathBuf) -> String {
    format!(
        "Antigravity CLI is asking whether to trust this workspace.\n{}",
        cwd
    )
}

fn antigravity_workspace_trust_unavailable_message(cwd: &Utf8PathBuf) -> String {
    format!(
        "Antigravity CLI asked whether to trust this workspace, but this task is not connected to a live answer dialog. Run `agy` in {} and trust the folder, or launch the workflow from the TUI and answer the Antigravity trust prompt. The raw prompt is captured in the step stdout/transcript logs.",
        cwd
    )
}

fn antigravity_auth_required_message(cwd: &Utf8PathBuf) -> String {
    format!(
        "Antigravity CLI is waiting for sign-in. Forgra does not manage Antigravity authentication or trusted-workspace settings; run `agy` in {} and complete Antigravity sign-in/trust setup, then rerun the workflow. The raw prompt is captured in the step stdout/transcript logs.",
        cwd
    )
}

pub(super) fn optional_builder_arg(command: &mut CommandBuilder, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        command.arg(flag);
        command.arg(value);
    }
}

#[cfg(test)]
pub(super) fn headless_prompt(prompt: &str, schema: &Value) -> Result<String> {
    Ok(format!(
        "{prompt}\n\nRespond with exactly one compact JSON object on its own line matching this schema. \
         Do not include markdown fences or explanatory prose.\n{}\n{HEADLESS_RESPONSE_MARKER}\n",
        serde_json::to_string_pretty(schema)?
    ))
}

#[cfg(test)]
pub(super) fn headless_prompt_for_format(
    prompt: &str,
    schema: &Value,
    format: StepArtifactFormat,
) -> Result<String> {
    match format {
        StepArtifactFormat::Json => headless_prompt(prompt, schema),
        StepArtifactFormat::Markdown => Ok(format!(
            "{prompt}\n\nRespond with the final Markdown artifact between these exact marker lines. \
             Put the artifact content after the begin marker and before the end marker. \
             Do not include markdown fences around the markers.\n{HEADLESS_MARKDOWN_BEGIN_MARKER}\n\
             \n{HEADLESS_MARKDOWN_END_MARKER}\n"
        )),
    }
}

#[derive(Debug, Clone)]
struct HeadlessArtifactScanner {
    kind: HeadlessArtifactScannerKind,
}

#[derive(Debug, Clone)]
enum HeadlessArtifactScannerKind {
    Json(HeadlessJsonScanner),
    Markdown(HeadlessMarkdownScanner),
}

impl HeadlessArtifactScanner {
    fn new(request: &HarnessRequest) -> Self {
        let kind = match request.output_format {
            StepArtifactFormat::Json => HeadlessArtifactScannerKind::Json(
                HeadlessJsonScanner::new(request.output_schema.clone()),
            ),
            StepArtifactFormat::Markdown => {
                HeadlessArtifactScannerKind::Markdown(HeadlessMarkdownScanner::default())
            }
        };
        Self { kind }
    }

    fn push(&mut self, chunk: &[u8]) {
        let text = String::from_utf8_lossy(chunk);
        let normalized = normalize_plain_text(&text);
        match &mut self.kind {
            HeadlessArtifactScannerKind::Json(scanner) => scanner.push(&normalized),
            HeadlessArtifactScannerKind::Markdown(scanner) => scanner.push(&normalized),
        }
    }

    fn output(&self) -> Option<HarnessOutput> {
        match &self.kind {
            HeadlessArtifactScannerKind::Json(scanner) => {
                scanner.output.clone().map(HarnessOutput::Json)
            }
            HeadlessArtifactScannerKind::Markdown(scanner) => {
                scanner.output.clone().map(HarnessOutput::Markdown)
            }
        }
    }

    fn finish(self) -> Option<HarnessOutput> {
        match self.kind {
            HeadlessArtifactScannerKind::Json(scanner) => scanner.finish().map(HarnessOutput::Json),
            HeadlessArtifactScannerKind::Markdown(scanner) => {
                scanner.output.map(HarnessOutput::Markdown)
            }
        }
    }
}

#[derive(Debug, Clone)]
struct HeadlessJsonScanner {
    schema: Value,
    pending: PendingJsonLine,
    marker_tail: String,
    seen_marker: bool,
    output: Option<Value>,
}

impl HeadlessJsonScanner {
    fn new(schema: Value) -> Self {
        Self {
            schema,
            pending: PendingJsonLine::default(),
            marker_tail: String::new(),
            seen_marker: false,
            output: None,
        }
    }

    fn push(&mut self, text: &str) {
        let Some(text) = self.observe_marker(text) else {
            return;
        };
        for line in self.pending.push(&text) {
            self.observe_line(&line);
        }
    }

    fn finish(mut self) -> Option<Value> {
        if !self.seen_marker {
            return None;
        }
        if let Some(line) = self.pending.finish() {
            self.observe_line(&line);
        }
        self.output
    }

    fn observe_marker(&mut self, text: &str) -> Option<String> {
        self.marker_tail.push_str(text);
        let Some((_, after)) = self.marker_tail.rsplit_once(HEADLESS_RESPONSE_MARKER) else {
            self.truncate_marker_tail();
            return self.seen_marker.then(|| text.to_owned());
        };
        self.seen_marker = true;
        self.output = None;
        self.pending.clear();
        let after = after.to_owned();
        self.marker_tail = after.clone();
        self.truncate_marker_tail();
        Some(after)
    }

    fn truncate_marker_tail(&mut self) {
        let max_len = HEADLESS_RESPONSE_MARKER.len().saturating_sub(1);
        if self.marker_tail.len() <= max_len {
            return;
        }
        let mut start = self.marker_tail.len() - max_len;
        while start < self.marker_tail.len() && !self.marker_tail.is_char_boundary(start) {
            start += 1;
        }
        self.marker_tail.drain(..start);
    }

    fn observe_line(&mut self, line: &str) {
        let line = line.trim();
        if !(line.starts_with('{') && line.ends_with('}')) {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if value.is_object() && validate_json(&value, &self.schema).is_ok() {
            self.output = Some(value);
        }
    }
}

#[derive(Debug, Clone, Default)]
struct PendingJsonLine {
    text: String,
    discarding_non_candidate: bool,
}

impl PendingJsonLine {
    fn push(&mut self, text: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for fragment in text.split_inclusive('\n') {
            if self.discarding_non_candidate {
                if fragment.ends_with('\n') {
                    self.discarding_non_candidate = false;
                }
                continue;
            }

            self.text.push_str(fragment);
            while let Some(newline) = self.text.find('\n') {
                let mut line = self.text.drain(..=newline).collect::<String>();
                trim_json_line_end(&mut line);
                lines.push(line);
            }
            self.bound_or_discard_pending();
        }
        lines
    }

    fn finish(&mut self) -> Option<String> {
        if self.discarding_non_candidate {
            self.clear();
            return None;
        }
        (!self.text.is_empty()).then(|| std::mem::take(&mut self.text))
    }

    fn clear(&mut self) {
        self.text.clear();
        self.discarding_non_candidate = false;
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.text.len()
    }

    fn bound_or_discard_pending(&mut self) {
        if self.text.is_empty() {
            return;
        }
        if self.text.trim_start().is_empty() {
            drain_string_start_preserving_boundary(&mut self.text, JSON_PENDING_WHITESPACE_CAP);
            return;
        }
        if json_line_may_be_value(self.text.trim_start()) {
            return;
        }
        self.text.clear();
        self.discarding_non_candidate = true;
    }
}

fn trim_json_line_end(line: &mut String) {
    if line.ends_with('\n') {
        line.pop();
    }
    if line.ends_with('\r') {
        line.pop();
    }
}

fn drain_string_start_preserving_boundary(text: &mut String, cap: usize) {
    if text.len() <= cap {
        return;
    }
    let mut start = text.len() - cap;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    text.drain(..start);
}

fn json_line_may_be_value(trimmed: &str) -> bool {
    let Some(first) = trimmed.chars().next() else {
        return true;
    };
    match first {
        '{' | '[' | '"' => true,
        't' => json_literal_prefix_or_complete(trimmed, "true"),
        'f' => json_literal_prefix_or_complete(trimmed, "false"),
        'n' => json_literal_prefix_or_complete(trimmed, "null"),
        '-' | '0'..='9' => trimmed.chars().all(|ch| {
            ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E') || ch.is_whitespace()
        }),
        _ => false,
    }
}

fn json_literal_prefix_or_complete(text: &str, literal: &str) -> bool {
    let without_trailing_ws = text.trim_end();
    literal.starts_with(without_trailing_ws)
}

#[derive(Debug, Clone, Default)]
struct HeadlessMarkdownScanner {
    pending: String,
    collecting: bool,
    collected: String,
    output: Option<String>,
}

impl HeadlessMarkdownScanner {
    fn push(&mut self, text: &str) {
        let mut text = text.to_owned();
        loop {
            if self.collecting {
                self.collected.push_str(&text);
                if let Some(end) = self.collected.find(HEADLESS_MARKDOWN_END_MARKER) {
                    let markdown = self.collected[..end].trim();
                    if !markdown.is_empty() {
                        self.output = Some(markdown.to_owned());
                    }
                    text = self.collected[end + HEADLESS_MARKDOWN_END_MARKER.len()..].to_owned();
                    self.collected.clear();
                    self.collecting = false;
                    if text.is_empty() {
                        return;
                    }
                    continue;
                }
                return;
            }

            self.pending.push_str(&text);
            let Some((_, after_begin)) = self.pending.rsplit_once(HEADLESS_MARKDOWN_BEGIN_MARKER)
            else {
                self.truncate_pending();
                return;
            };
            self.collecting = true;
            self.collected.clear();
            text = after_begin.to_owned();
            self.pending.clear();
        }
    }

    fn truncate_pending(&mut self) {
        let max_len = HEADLESS_MARKDOWN_BEGIN_MARKER.len().saturating_sub(1);
        if self.pending.len() <= max_len {
            return;
        }
        let mut start = self.pending.len() - max_len;
        while start < self.pending.len() && !self.pending.is_char_boundary(start) {
            start += 1;
        }
        self.pending.drain(..start);
    }
}

#[cfg(test)]
pub(super) fn find_headless_markdown(stdout: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stdout);
    let normalized = normalize_plain_text(&text);
    let (_, after_begin) = normalized.rsplit_once(HEADLESS_MARKDOWN_BEGIN_MARKER)?;
    let (markdown, _) = after_begin.split_once(HEADLESS_MARKDOWN_END_MARKER)?;
    let markdown = markdown.trim();
    (!markdown.is_empty()).then(|| markdown.to_owned())
}

pub(super) fn normalized_tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let normalized = normalize_plain_text(&text);
    format_harness_error_tail_from_normalized(&normalized)
}

pub(super) fn emit_headless_chunk(request: &HarnessRequest, chunk: &[u8]) -> Result<()> {
    if let Some(path) = &request.execution.output.stdout_log_path {
        append_bytes_lossless_blocking(path, chunk)?;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let text = String::from_utf8_lossy(chunk).into_owned();
        let _ = sender.send(HarnessStreamEvent::Stdout {
            step_id: request.step_id.clone(),
            chunk: text,
        });
    } else if let Some(path) = &request.execution.output.transcript_log_path {
        append_bytes_lossless_blocking(path, chunk)?;
    }
    Ok(())
}

pub(super) async fn append_harness_stderr_note(request: &HarnessRequest, note: &str) -> Result<()> {
    request.execution.record_idle_recovery_note(note.trim());
    if let Some(path) = &request.execution.output.stderr_log_path {
        append_bytes_lossless(path, note.as_bytes()).await?;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Stderr {
            step_id: request.step_id.clone(),
            chunk: note.to_owned(),
        });
    } else if let Some(path) = &request.execution.output.transcript_log_path {
        append_bytes_lossless(path, note.as_bytes()).await?;
    }
    Ok(())
}

pub(super) fn append_harness_stderr_note_blocking(
    request: &HarnessRequest,
    note: &str,
) -> Result<()> {
    request.execution.record_idle_recovery_note(note.trim());
    if let Some(path) = &request.execution.output.stderr_log_path {
        append_bytes_lossless_blocking(path, note.as_bytes())?;
    }
    if let Some(sender) = &request.execution.output.event_sender {
        let _ = sender.send(HarnessStreamEvent::Stderr {
            step_id: request.step_id.clone(),
            chunk: note.to_owned(),
        });
    } else if let Some(path) = &request.execution.output.transcript_log_path {
        append_bytes_lossless_blocking(path, note.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn prompt_with_schema(prompt: &str, schema: &Value) -> Result<String> {
    Ok(format!(
        "{prompt}\n\nRespond with JSON matching this schema:\n{}",
        serde_json::to_string_pretty(schema)?
    ))
}

pub(super) fn prompt_with_requested_skill(request: &HarnessRequest) -> Result<String> {
    let Some(skill_name) = request.skill.as_deref() else {
        return Ok(request.prompt.clone());
    };
    let skill = apply_skill_prompt(request.harness, Some(skill_name), "");
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "transport.skill",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new()
            .with("skill", skill)
            .with("prompt", request.prompt.clone()),
    )
}

pub(crate) fn prompt_with_image_attachments(
    prompt: String,
    attachments: &[HarnessImageAttachment],
) -> String {
    if attachments.is_empty() {
        return prompt;
    }
    let mut text = prompt;
    text.push_str("\n\nAttached images:");
    for attachment in attachments {
        text.push_str("\n- ");
        text.push_str(&attachment.name);
        text.push_str(" (");
        text.push_str(&format!(
            "{}x{}, {}",
            attachment.width,
            attachment.height,
            format_bytes(attachment.size_bytes)
        ));
        text.push_str("): ");
        text.push_str(attachment.path.as_str());
    }
    text
}

pub(super) fn prompt_for_non_codex_harness(request: &HarnessRequest) -> Result<String> {
    prompt_for_non_codex_harness_with_recovery(request, false)
}

pub(super) fn prompt_for_non_codex_harness_with_recovery(
    request: &HarnessRequest,
    recovery: bool,
) -> Result<String> {
    let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?;
    let snapshot = request.execution.workspace.prompt_snapshot.as_deref();
    let mut prompt = request.prompt.clone();
    if request.skill.is_some() {
        let skill = apply_skill_prompt(request.harness, request.skill.as_deref(), "");
        prompt = catalog.render(
            "transport.skill",
            snapshot,
            &crate::prompt_catalog::PromptValues::new()
                .with("skill", skill)
                .with("prompt", prompt),
        )?;
    }
    prompt = prompt_with_attachment_manifest(request, prompt)?;
    if recovery {
        prompt = catalog.render(
            "transport.idle_recovery",
            snapshot,
            &crate::prompt_catalog::PromptValues::new().with("prompt", prompt),
        )?;
    }
    Ok(prompt)
}

pub(super) fn prompt_with_attachment_manifest(
    request: &HarnessRequest,
    prompt: String,
) -> Result<String> {
    let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?;
    let image_attachments = request
        .image_attachments
        .iter()
        .map(|attachment| {
            format!(
                "- {} ({}x{}, {}): {}",
                attachment.name,
                attachment.width,
                attachment.height,
                format_bytes(attachment.size_bytes),
                attachment.path
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    catalog.render(
        "transport.image_attachments",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new()
            .with("prompt", prompt)
            .with("image_attachments", image_attachments),
    )
}

pub(super) fn catalog_headless_prompt(request: &HarnessRequest, prompt: &str) -> Result<String> {
    let catalog = crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?;
    let snapshot = request.execution.workspace.prompt_snapshot.as_deref();
    match request.output_format {
        StepArtifactFormat::Json => catalog.render(
            "transport.headless_json",
            snapshot,
            &crate::prompt_catalog::PromptValues::new()
                .with("prompt", prompt)
                .with(
                    "schema",
                    serde_json::to_string_pretty(&request.output_schema)?,
                )
                .with("response_marker", HEADLESS_RESPONSE_MARKER),
        ),
        StepArtifactFormat::Markdown => catalog.render(
            "transport.headless_markdown",
            snapshot,
            &crate::prompt_catalog::PromptValues::new()
                .with("prompt", prompt)
                .with("markdown_begin_marker", HEADLESS_MARKDOWN_BEGIN_MARKER)
                .with("markdown_end_marker", HEADLESS_MARKDOWN_END_MARKER),
        ),
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn optional_arg(command: &mut Command, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        command.arg(flag).arg(value);
    }
}

pub(super) fn harness_command(harness: HarnessKind) -> Result<Command> {
    let executable = resolve_command(harness.command_name())?;
    Ok(Command::new(executable))
}

pub(super) async fn run_harness_command_with_builder(
    mut request: HarnessRequest,
    mut prepare_prompt: impl FnMut(&HarnessRequest, bool) -> Result<String>,
    mut build_command: impl FnMut(&HarnessRequest) -> Result<Command>,
) -> Result<HarnessResponse> {
    let semantic_request = request.clone();
    let policy = request.execution.idle_recovery.policy;
    let deadline = tokio_wall_deadline(request.timeout);
    let mut recoveries = 0;
    let mut stdout = BoundedTextTail::default();
    let mut stderr = BoundedTextTail::default();
    let mut last_output = None;
    let mut ledger = UsageLedger::default();

    loop {
        request.prompt = prepare_prompt(&semantic_request, recoveries > 0)?;
        let mut command = build_command(&request)?;
        let mut capture = usage_capture(&request);
        if let Some(observer) = &capture {
            command
                .args(&observer.args)
                .envs(observer.env.iter().cloned());
        }
        let attempt = run_process_attempt(command, &request, None, deadline);
        tokio::pin!(attempt);
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        let attempt = loop {
            tokio::select! {
                result=&mut attempt => break result,
                _=ticker.tick() => poll_usage(&request,&mut capture,&mut ledger,false)
            }
        };
        poll_usage(&request, &mut capture, &mut ledger, true);
        let attempt = attempt?;
        match attempt {
            ProcessAttemptOutcome::Exited {
                status,
                stdout: attempt_stdout,
                stderr: attempt_stderr,
                output: attempt_output,
            } => {
                stdout.push(&attempt_stdout.tail);
                stderr.push(&attempt_stderr.tail);
                if let Some(HarnessOutput::Json(envelope)) = &attempt_output
                    && capture
                        .as_ref()
                        .is_some_and(|observer| observer.claude_result(envelope, &mut ledger))
                {
                    poll_usage(&request, &mut capture, &mut ledger, false);
                    if status.success() {
                        let artifact = envelope
                            .get("structured_output")
                            .cloned()
                            .or_else(|| serde_json::from_str(envelope["result"].as_str()?).ok())
                            .context("Claude result contained no JSON artifact")?;
                        last_output = Some(HarnessOutput::Json(artifact));
                    }
                } else if let Some(output) = attempt_output {
                    last_output = Some(output);
                }
                if !status.success() {
                    let combined = format!("{}\n{}", stderr.as_str(), stdout.as_str());
                    let diagnostic_tail = format_harness_error_tail(&combined);
                    bail!(
                        "harness process exited with status {}{}",
                        status,
                        diagnostic_tail
                    );
                }

                let parsed = match request.output_format {
                    StepArtifactFormat::Json => last_output.take().or_else(|| {
                        parse_harness_json(stdout.as_str())
                            .ok()
                            .flatten()
                            .map(HarnessOutput::Json)
                    }),
                    StepArtifactFormat::Markdown => last_output.take(),
                };
                if request.output_format == StepArtifactFormat::Json && parsed.is_none() {
                    bail!(
                        "harness stdout did not contain valid JSON{}",
                        format_harness_error_tail(stdout.as_str())
                    );
                }
                let (usage, request_usage) = ledger.snapshot();
                return Ok(HarnessResponse {
                    stdout: stdout.into_string(),
                    stderr: stderr.into_string(),
                    final_prompt: Some(request.prompt.clone()),
                    output: parsed,
                    user_question: None,
                    actual_invocation: None,
                    usage,
                    request_usage,
                });
            }
            ProcessAttemptOutcome::Idle {
                stdout: attempt_stdout,
                stderr: attempt_stderr,
            } => {
                stdout.push(&attempt_stdout.tail);
                stderr.push(&attempt_stderr.tail);
                if !policy.enabled() || recoveries >= policy.max_recoveries {
                    let combined = format!("{}\n{}", stderr.as_str(), stdout.as_str());
                    bail!(
                        "{}{}",
                        harness_idle_stall_error(request.harness, policy.idle_timeout, recoveries),
                        format_harness_error_tail(&combined)
                    );
                }
                recoveries += 1;
                let note = harness_idle_recovery_note(
                    request.harness,
                    policy.idle_timeout,
                    recoveries,
                    policy.max_recoveries,
                    "killing the silent process and restarting with a continuation prompt",
                );
                stderr.push(&note);
                append_harness_stderr_note(&request, &note).await?;
            }
        }
    }
}

enum ProcessAttemptOutcome {
    Exited {
        status: std::process::ExitStatus,
        stdout: CollectedStream,
        stderr: CollectedStream,
        output: Option<HarnessOutput>,
    },
    Idle {
        stdout: CollectedStream,
        stderr: CollectedStream,
    },
}

async fn run_process_attempt(
    mut command: Command,
    request: &HarnessRequest,
    stdin: Option<String>,
    deadline: Option<tokio::time::Instant>,
) -> Result<ProcessAttemptOutcome> {
    command.current_dir(&request.cwd);
    request
        .execution
        .workspace
        .project_environment
        .apply_to_tokio_command(&mut command);
    command.kill_on_drop(true);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    configure_async_process_group(&mut command, ProcessTermination::ProcessTree);
    let mut child = command
        .spawn()
        .with_context(|| "spawning harness process")?;
    let process_label = "harness process";
    let mut process_tree =
        AsyncProcessTree::attach(&child, process_label, ProcessTermination::ProcessTree);
    let stdout_reader = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("harness stdout was not piped"))?;
    let stderr_reader = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("harness stderr was not piped"))?;
    let (activity_tx, mut activity_rx) = mpsc::unbounded_channel();
    let stdout_state = Arc::new(Mutex::new(CollectedStream::default()));
    let stderr_state = Arc::new(Mutex::new(CollectedStream::default()));
    let stdout_task = tokio::spawn(collect_stream(
        stdout_reader,
        CollectStreamOptions {
            shared_state: stdout_state.clone(),
            step_id: request.step_id.clone(),
            kind: StreamKind::Stdout,
            event_sender: request.execution.output.event_sender.clone(),
            log_path: request.execution.output.stdout_log_path.clone(),
            transcript_path: request.execution.output.transcript_log_path.clone(),
            activity_sender: Some(activity_tx.clone()),
            output_format: Some(request.output_format),
        },
    ));
    let stderr_task = tokio::spawn(collect_stream(
        stderr_reader,
        CollectStreamOptions {
            shared_state: stderr_state.clone(),
            step_id: request.step_id.clone(),
            kind: StreamKind::Stderr,
            event_sender: request.execution.output.event_sender.clone(),
            log_path: request.execution.output.stderr_log_path.clone(),
            transcript_path: request.execution.output.transcript_log_path.clone(),
            activity_sender: Some(activity_tx),
            output_format: None,
        },
    ));

    if let Some(stdin) = stdin {
        let mut child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("harness stdin was not piped"))?;
        child_stdin
            .write_all(stdin.as_bytes())
            .await
            .with_context(|| "writing harness stdin")?;
        child_stdin
            .shutdown()
            .await
            .with_context(|| "closing harness stdin")?;
    }

    let policy = request.execution.idle_recovery.policy;
    let mut last_activity = tokio::time::Instant::now();
    let mut activity_open = true;
    loop {
        let now = tokio::time::Instant::now();
        if deadline.is_some_and(|deadline| now >= deadline) {
            let _ = process_tree.terminate(&mut child, process_label);
            let _ = child.wait().await;
            let tail = drain_process_streams(stdout_task, stderr_task, stdout_state, stderr_state)
                .await
                .map(|(stdout, stderr)| collected_stream_error_tail(&stdout, &stderr))
                .unwrap_or_default();
            bail!(
                "harness process timed out after {}s{}",
                request.timeout.as_secs(),
                tail
            );
        }
        let idle_deadline = policy
            .enabled()
            .then(|| last_activity + policy.idle_timeout);
        let sleep_deadline = earliest_tokio_deadline(deadline, idle_deadline)
            .unwrap_or_else(|| now + Duration::from_millis(250));

        tokio::select! {
            status = child.wait() => {
                let status = status.with_context(|| "waiting for harness process")?;
                process_tree
                    .root_exited()
                    .with_context(|| "terminating surviving harness descendants")?;
                let (stdout, stderr) =
                    drain_process_streams(stdout_task, stderr_task, stdout_state, stderr_state)
                        .await?;
                let output = stdout.output.clone();
                return Ok(ProcessAttemptOutcome::Exited {
                    status,
                    stdout,
                    stderr,
                    output,
                });
            }
            activity = activity_rx.recv(), if policy.enabled() && activity_open => {
                if activity.is_some() {
                    last_activity = tokio::time::Instant::now();
                } else {
                    activity_open = false;
                }
            }
            _ = tokio::time::sleep_until(sleep_deadline) => {
                let now = tokio::time::Instant::now();
                if deadline.is_some_and(|deadline| now >= deadline) {
                    let _ = process_tree.terminate(&mut child, process_label);
                    let _ = child.wait().await;
                    let tail = drain_process_streams(stdout_task, stderr_task, stdout_state, stderr_state)
                        .await
                        .map(|(stdout, stderr)| collected_stream_error_tail(&stdout, &stderr))
                        .unwrap_or_default();
                    bail!(
                        "harness process timed out after {}s{}",
                        request.timeout.as_secs(),
                        tail
                    );
                }
                if idle_deadline.is_some_and(|idle_deadline| now >= idle_deadline) {
                    let _ = process_tree.terminate(&mut child, process_label);
                    let _ = child.wait().await;
                    let (stdout, stderr) =
                        drain_process_streams(stdout_task, stderr_task, stdout_state, stderr_state)
                            .await?;
                    return Ok(ProcessAttemptOutcome::Idle { stdout, stderr });
                }
            }
            _ = request.execution.control.cancellation_token.cancelled() => {
                let _ = process_tree.terminate(&mut child, process_label);
                let _ = child.wait().await;
                let _ = drain_process_streams(stdout_task, stderr_task, stdout_state, stderr_state).await;
                bail!("aborted by user");
            }
        }
    }
}

fn headless_wall_deadline(timeout: Duration) -> Option<Instant> {
    (!timeout.is_zero()).then(|| Instant::now() + timeout)
}

fn tokio_wall_deadline(timeout: Duration) -> Option<tokio::time::Instant> {
    (!timeout.is_zero()).then(|| tokio::time::Instant::now() + timeout)
}

fn earliest_tokio_deadline(
    left: Option<tokio::time::Instant>,
    right: Option<tokio::time::Instant>,
) -> Option<tokio::time::Instant> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(deadline), None) | (None, Some(deadline)) => Some(deadline),
        (None, None) => None,
    }
}

async fn join_process_streams(
    stdout_task: tokio::task::JoinHandle<Result<CollectedStream>>,
    stderr_task: tokio::task::JoinHandle<Result<CollectedStream>>,
) -> Result<(CollectedStream, CollectedStream)> {
    let stdout = stdout_task
        .await
        .with_context(|| "joining stdout reader")??;
    let stderr = stderr_task
        .await
        .with_context(|| "joining stderr reader")??;
    Ok((stdout, stderr))
}

async fn drain_process_streams(
    stdout_task: tokio::task::JoinHandle<Result<CollectedStream>>,
    stderr_task: tokio::task::JoinHandle<Result<CollectedStream>>,
    stdout_state: Arc<Mutex<CollectedStream>>,
    stderr_state: Arc<Mutex<CollectedStream>>,
) -> Result<(CollectedStream, CollectedStream)> {
    let stdout_abort = stdout_task.abort_handle();
    let stderr_abort = stderr_task.abort_handle();
    match tokio::time::timeout(
        HEADLESS_PROCESS_DRAIN_GRACE,
        join_process_streams(stdout_task, stderr_task),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => {
            stdout_abort.abort();
            stderr_abort.abort();
            Ok((
                collected_stream_snapshot(&stdout_state),
                collected_stream_snapshot(&stderr_state),
            ))
        }
    }
}

fn collected_stream_snapshot(state: &Arc<Mutex<CollectedStream>>) -> CollectedStream {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn collected_stream_error_tail(stdout: &CollectedStream, stderr: &CollectedStream) -> String {
    format_harness_error_tail(&format!("{}\n{}", stderr.tail, stdout.tail))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    fn event(self, step_id: String, chunk: String) -> HarnessStreamEvent {
        match self {
            Self::Stdout => HarnessStreamEvent::Stdout { step_id, chunk },
            Self::Stderr => HarnessStreamEvent::Stderr { step_id, chunk },
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CollectedStream {
    tail: String,
    output: Option<HarnessOutput>,
}

struct CollectStreamOptions {
    shared_state: Arc<Mutex<CollectedStream>>,
    step_id: String,
    kind: StreamKind,
    event_sender: Option<mpsc::UnboundedSender<HarnessStreamEvent>>,
    log_path: Option<Utf8PathBuf>,
    transcript_path: Option<Utf8PathBuf>,
    activity_sender: Option<mpsc::UnboundedSender<()>>,
    output_format: Option<StepArtifactFormat>,
}

async fn collect_stream<R>(mut reader: R, options: CollectStreamOptions) -> Result<CollectedStream>
where
    R: AsyncRead + Unpin,
{
    let mut tail = BoundedByteTail::default();
    let mut scanner = options.output_format.map(StreamArtifactScanner::new);
    let mut buffer = [0_u8; 8192];
    let mut log_file = if let Some(path) = options.log_path {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        Some(
            tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .await?,
        )
    } else {
        None
    };

    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }

        let chunk = &buffer[..read];
        if let Some(sender) = &options.activity_sender {
            let _ = sender.send(());
        }
        tail.push(chunk);
        if let Some(scanner) = &mut scanner {
            scanner.push(chunk);
        }
        store_collected_stream(
            &options.shared_state,
            collected_stream_from_parts(&tail, scanner.as_ref()),
        );
        if let Some(file) = &mut log_file {
            file.write_all(chunk).await?;
            file.flush().await?;
        }
        if let Some(sender) = &options.event_sender {
            let chunk = String::from_utf8_lossy(chunk).into_owned();
            let _ = sender.send(options.kind.event(options.step_id.clone(), chunk));
        } else if let Some(path) = &options.transcript_path {
            let chunk_text = String::from_utf8_lossy(chunk);
            if !chunk_text.is_empty() {
                append_bytes_lossless(path, chunk_text.as_bytes()).await?;
            }
        }
    }

    let collected = collected_stream_from_parts(&tail, scanner.as_ref());
    store_collected_stream(&options.shared_state, collected.clone());
    Ok(collected)
}

fn collected_stream_from_parts(
    tail: &BoundedByteTail,
    scanner: Option<&StreamArtifactScanner>,
) -> CollectedStream {
    let output = scanner.cloned().map(StreamArtifactScanner::finish);
    CollectedStream {
        tail: tail.to_string_lossy(),
        output: output.flatten(),
    }
}

fn store_collected_stream(state: &Arc<Mutex<CollectedStream>>, collected: CollectedStream) {
    *state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = collected;
}

#[derive(Debug, Clone)]
struct StreamArtifactScanner {
    format: StepArtifactFormat,
    json: IncrementalJsonTracker,
    text: Option<String>,
}

impl StreamArtifactScanner {
    fn new(format: StepArtifactFormat) -> Self {
        Self {
            format,
            json: IncrementalJsonTracker::default(),
            text: (format == StepArtifactFormat::Markdown).then(String::new),
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        let text = String::from_utf8_lossy(chunk);
        match self.format {
            StepArtifactFormat::Json => self.json.push(&text),
            StepArtifactFormat::Markdown => {
                if let Some(output) = &mut self.text {
                    output.push_str(&text);
                }
            }
        }
    }

    fn finish(self) -> Option<HarnessOutput> {
        match self.format {
            StepArtifactFormat::Json => self.json.finish().map(HarnessOutput::Json),
            StepArtifactFormat::Markdown => self
                .text
                .map(|text| HarnessOutput::Markdown(text.trim().to_owned())),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct IncrementalJsonTracker {
    pending: PendingJsonLine,
    last_valid: Option<Value>,
}

impl IncrementalJsonTracker {
    fn push(&mut self, text: &str) {
        for line in self.pending.push(text) {
            self.observe_line(&line);
        }
    }

    fn finish(mut self) -> Option<Value> {
        if let Some(line) = self.pending.finish() {
            self.observe_line(&line);
        }
        self.last_valid
    }

    fn observe_line(&mut self, line: &str) {
        if let Some(value) = parse_harness_json_line(line) {
            self.last_valid = Some(value);
        }
    }
}

pub(super) fn parse_harness_json(stdout: &str) -> Result<Option<Value>> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if is_opencode_part(&value) {
            return Ok(opencode_part_output(&value));
        }
        return Ok(Some(value));
    }

    for line in trimmed.lines().rev() {
        if let Some(value) = parse_harness_json_line(line) {
            return Ok(Some(value));
        }
    }

    bail!("harness stdout did not contain valid JSON")
}

fn is_opencode_part(value: &Value) -> bool {
    value["sessionID"].is_string()
        && value["part"].is_object()
        && matches!(
            value["type"].as_str(),
            Some("text" | "step_start" | "step_finish" | "reasoning" | "tool_use")
        )
}
fn opencode_part_output(value: &Value) -> Option<Value> {
    if value["type"] != "text" {
        return None;
    }
    serde_json::from_str(value.pointer("/part/text")?.as_str()?).ok()
}

fn parse_harness_json_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if is_opencode_part(&value) {
        return opencode_part_output(&value);
    }
    if let Some(output) = codex_agent_message_output(&value) {
        return Some(output);
    }
    if is_codex_json_event(&value) {
        return None;
    }
    Some(value)
}

pub(super) fn codex_agent_message_output(event: &Value) -> Option<Value> {
    if event.get("type")?.as_str()? == "agent_message" {
        return event
            .get("text")?
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok());
    }

    let item = event.get("item")?;
    (item.get("type")?.as_str()? == "agent_message")
        .then_some(())
        .and_then(|_| item.get("text")?.as_str())
        .and_then(|text| serde_json::from_str(text).ok())
}

pub(super) fn is_codex_json_event(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            matches!(
                kind,
                "thread.started"
                    | "turn.started"
                    | "turn.completed"
                    | "turn.failed"
                    | "item.started"
                    | "item.completed"
                    | "error"
                    | "agent_message"
            )
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;

    #[test]
    fn headless_json_scanner_ignores_valid_json_before_marker() {
        let mut scanner = HeadlessJsonScanner::new(json!({}));
        scanner.push("{\"ignored\":true}\n");

        assert!(scanner.output.is_none());

        scanner.push(&format!("{HEADLESS_RESPONSE_MARKER}\n"));
        scanner.push("{\"ok\":true}\n");

        assert_eq!(scanner.finish(), Some(json!({"ok": true})));
    }

    #[test]
    fn headless_json_scanner_returns_none_without_marker() {
        let mut scanner = HeadlessJsonScanner::new(json!({}));
        scanner.push("{\"ok\":true}\n");

        assert_eq!(scanner.finish(), None);
    }

    #[test]
    fn headless_json_scanner_ignores_noise_before_marker() {
        let mut scanner = HeadlessJsonScanner::new(json!({}));
        scanner.push("noise before marker\n");
        scanner.push("still not json: {\"ignored\":true}\n");
        scanner.push(&format!("{HEADLESS_RESPONSE_MARKER}\n"));
        scanner.push("{\"ok\":true}\n");

        assert_eq!(scanner.finish(), Some(json!({"ok": true})));
    }

    #[test]
    fn headless_json_scanner_accepts_valid_json_after_marker() {
        let mut scanner = HeadlessJsonScanner::new(json!({}));
        scanner.push(&format!("{HEADLESS_RESPONSE_MARKER}\n{{\"ok\":true}}\n"));

        assert_eq!(scanner.output, Some(json!({"ok": true})));
        assert_eq!(scanner.finish(), Some(json!({"ok": true})));
    }

    #[test]
    fn headless_json_scanner_keeps_json_before_large_trailing_noise() {
        let mut scanner = HeadlessJsonScanner::new(json!({}));
        scanner.push(&"leading-noise\n".repeat(1024));
        scanner.push(&format!("{HEADLESS_RESPONSE_MARKER}\n"));
        scanner.push("{\"ok\":true}\n");
        scanner.push(&"trailing-noise".repeat(HARNESS_OUTPUT_TAIL_CAP / 14 + 100));

        assert!(scanner.pending.len() < 1024);
        assert_eq!(scanner.finish(), Some(json!({"ok": true})));
    }

    #[test]
    fn incremental_json_tracker_keeps_json_before_large_unterminated_noise() {
        let mut tracker = IncrementalJsonTracker::default();
        tracker.push("{\"ok\":true}\n");
        tracker.push(&"trailing-noise".repeat(HARNESS_OUTPUT_TAIL_CAP / 14 + 100));

        assert!(tracker.pending.len() < 1024);
        assert_eq!(tracker.finish(), Some(json!({"ok": true})));
    }

    #[test]
    fn headless_markdown_scanner_keeps_artifact_between_large_noise() {
        let mut scanner = HeadlessMarkdownScanner::default();
        scanner.push(&"leading-noise".repeat(HARNESS_OUTPUT_TAIL_CAP / 13 + 100));
        scanner.push(&format!("{HEADLESS_MARKDOWN_BEGIN_MARKER}\n"));
        scanner.push("# Result\n\ncomplete artifact\n");
        scanner.push(&format!("{HEADLESS_MARKDOWN_END_MARKER}\n"));
        scanner.push(&"trailing-noise".repeat(HARNESS_OUTPUT_TAIL_CAP / 14 + 100));

        assert_eq!(
            scanner.output.as_deref(),
            Some("# Result\n\ncomplete artifact")
        );
    }

    #[test]
    fn headless_pty_loop_state_sends_antigravity_prompt_when_ready() {
        let request = antigravity_loop_request();
        let mut state = HeadlessPtyLoopState::new(&request);
        state.antigravity_prompt_ready_at = Instant::now() - Duration::from_millis(1);
        let mut writer = Vec::new();

        let sent = state
            .send_antigravity_prompt_if_ready(&request, &mut writer, "typed\r\nprompt", None)
            .unwrap();

        assert!(sent);
        assert!(state.prompt_sent);
        assert_eq!(writer, b"typed\r\nprompt");
        assert!(
            !state
                .send_antigravity_prompt_if_ready(&request, &mut writer, "again", None)
                .unwrap()
        );
        assert_eq!(writer, b"typed\r\nprompt");
    }

    #[test]
    fn headless_pty_loop_state_defers_antigravity_prompt_while_auth_prompt_waits() {
        let request = antigravity_loop_request();
        let mut state = HeadlessPtyLoopState::new(&request);
        state.push_visible_chunk(
            &request,
            b"Welcome to the Antigravity CLI. You are currently not signed in.",
        );
        state.antigravity_prompt_ready_at = Instant::now() - Duration::from_millis(1);
        let mut writer = Vec::new();

        let sent = state
            .send_antigravity_prompt_if_ready(&request, &mut writer, "typed prompt", None)
            .unwrap();

        assert!(!sent);
        assert!(!state.prompt_sent);
        assert!(writer.is_empty());
        assert!(state.antigravity_prompt_ready_at > Instant::now());
    }

    fn antigravity_loop_request() -> HarnessRequest {
        HarnessRequest {
            harness: HarnessKind::Antigravity,
            harness_role: Some(HarnessRole::LegacyTriage),
            step_id: "test".to_owned(),
            skill: None,
            skill_source: None,
            prompt: "prompt".to_owned(),
            image_attachments: Vec::new(),
            cwd: Utf8PathBuf::from("."),
            output_schema: json!({}),
            output_format: StepArtifactFormat::Json,
            timeout: Duration::from_secs(1),
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions::default(),
            execution: HarnessExecution::default(),
        }
    }
}
