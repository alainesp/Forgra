//! Long-lived OpenCode chat host.
//!
//! One worker owns the provider process, the ACP pipes, and the opened
//! session for one interactive chat tab. Foreground turns lease the host
//! through short-lived prompt requests; provider activity that continues
//! after `end_turn` (or begins without a client prompt) is routed to the
//! background sink instead of extending the user turn. The one-shot paths
//! in [`super`] are unchanged.

use super::provider::Provider;
use super::usage::TurnUsage;
use super::*;
use anyhow::anyhow;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;

/// Marker carried by prompt errors accepted by a host that then crashed.
/// The TUI must not resend the prompt against a new host: delivery is
/// uncertain once the prompt was accepted.
pub(crate) const HOST_CRASHED_AFTER_ACCEPT: &str =
    "opencode chat host crashed after accepting the prompt";

/// Marker for a prompt the host steered into a provider-initiated
/// background turn. No user-owned reply exists for it.
pub(crate) const STEERED_INTO_BACKGROUND: &str =
    "opencode chat host steered the message into a background turn";

/// Name carried by transcript events for accepted OpenCode background steers.
pub(crate) const OPENCODE_BACKGROUND_INJECTED_NAME: &str = "BackgroundInjected";

/// The process-affecting launch posture a chat host is bound to.
/// Session-applied selections (model, effort, agent) are excluded: they are
/// validated and applied over the already-open session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchPosture {
    pub provider: Provider,
    pub cwd: String,
    pub read_only: bool,
    pub role: Option<String>,
    pub full_access: bool,
    pub executable: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub environment: Option<String>,
}

/// Compute the posture required by `turn` under `host`.
pub(crate) fn launch_posture(turn: &Turn<'_>, host: &impl Host) -> Result<LaunchPosture> {
    let provider = host.provider();
    ensure!(
        provider == Provider::OpenCode,
        "persistent chat hosts are only available for OpenCode"
    );
    let spec = provider::launch_spec(provider, turn)?;
    Ok(LaunchPosture {
        provider,
        cwd: turn.cwd.to_string(),
        read_only: turn.read_only,
        role: host.role().map(|role| format!("{role:?}")),
        full_access: turn.options.full_access_requested(),
        executable: spec.executable.to_string_lossy().into_owned(),
        args: spec.args,
        env: spec.env,
        environment: turn.environment.fingerprint().map(str::to_owned),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BackgroundKind {
    Message,
    Tool,
    Usage,
    Notice,
    Dialog,
    Injected,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BackgroundStatus {
    Pending,
    Continued,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Stopped,
}

impl BackgroundStatus {
    pub(crate) fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted | Self::Stopped
        )
    }
}

/// One append-only background journal record. The sink assigns `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BackgroundRecord {
    pub seq: u64,
    pub at: String,
    pub generation: u64,
    /// Last completed foreground turn generation when this record was made.
    pub anchor_turn: u64,
    pub provider_turn: String,
    pub item: String,
    pub kind: BackgroundKind,
    pub status: BackgroundStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<StepUsageMetrics>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<RequestUsageRecord>,
}

impl BackgroundRecord {
    pub(crate) fn transcript_event(&self) -> TranscriptEvent {
        let name = match self.kind {
            BackgroundKind::Injected => OPENCODE_BACKGROUND_INJECTED_NAME,
            BackgroundKind::Message => "Background",
            BackgroundKind::Tool => "Background tool",
            BackgroundKind::Usage => "Background usage",
            BackgroundKind::Dialog => "Background question",
            BackgroundKind::Image => "Background image",
            BackgroundKind::Notice => "Background",
        };
        let body = match self.kind {
            BackgroundKind::Usage => {
                let tokens = self
                    .usage
                    .map(|usage| usage.tokens_read.saturating_add(usage.tokens_written))
                    .unwrap_or_default();
                if self.body.is_empty() {
                    format!("Background usage: {tokens} token(s)")
                } else {
                    self.body.clone()
                }
            }
            BackgroundKind::Injected => injected_background_body(&self.body).to_owned(),
            _ => self.body.clone(),
        };
        let status = match self.status {
            BackgroundStatus::Pending => self.state.clone(),
            BackgroundStatus::Continued => Some("continued".into()),
            BackgroundStatus::Completed => Some("completed".into()),
            BackgroundStatus::Failed => Some("failed".into()),
            BackgroundStatus::Cancelled => Some("cancelled".into()),
            BackgroundStatus::Interrupted => Some("interrupted".into()),
            BackgroundStatus::Stopped => Some("stopped".into()),
        };
        let name = if self.kind == BackgroundKind::Injected {
            name.to_owned()
        } else {
            self.name
                .as_deref()
                .map(|label| format!("Background · {label}"))
                .unwrap_or_else(|| name.to_owned())
        };
        TranscriptEvent::ToolOutput {
            method: Some("opencode/background".into()),
            name: Some(name),
            body,
            item_id: Some(self.item.clone()),
            command: None,
            status,
        }
    }
}

pub(crate) fn injected_background_body(body: &str) -> &str {
    // Older image-only records stored " [N image(s)]" with a leading space.
    // Clean only that exact form and keep any general user indentation intact.
    if let Some(trimmed) = body.strip_prefix(' ')
        && let Some(rest) = trimmed.strip_prefix('[')
        && let Some(count) = rest.strip_suffix(" image(s)]")
        && !count.is_empty()
        && count.bytes().all(|byte| byte.is_ascii_digit())
    {
        return trimmed;
    }
    body
}

pub(crate) fn background_record(
    generation: u64,
    anchor_turn: u64,
    provider_turn: String,
    item: String,
    kind: BackgroundKind,
    status: BackgroundStatus,
) -> BackgroundRecord {
    BackgroundRecord {
        seq: 0,
        at: OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default(),
        generation,
        anchor_turn,
        provider_turn,
        item,
        kind,
        status,
        name: None,
        state: None,
        body: String::new(),
        usage: None,
        requests: Vec::new(),
    }
}

/// Provider activity already journaled by a previous host generation.
/// Used to suppress replayed message chunks after a respawn.
#[derive(Debug, Clone, Default)]
pub(crate) struct SeenBackground {
    pub messages: std::collections::BTreeMap<String, String>,
    pub usage_items: BTreeSet<String>,
    pub turn_keys: BTreeSet<String>,
    pub terminal_tools: BTreeSet<String>,
    pub journal_records: u64,
    pub provider_turns: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HostSnapshotView {
    pub active: bool,
    pub tools: usize,
    pub labels: Vec<String>,
    pub pending_dialog: bool,
    pub failed: Option<String>,
    pub session: Option<Session>,
}

/// Receives background activity from the host worker. Implementations
/// journal records durably and forward display state to the TUI.
pub(crate) trait ChatHostSink: Send {
    fn background(&mut self, record: BackgroundRecord) -> Result<()>;
    fn dialog(&mut self, dialog: &AcpDialog, provider_turn: &str) -> Result<PendingAnswer>;
    fn state(&mut self, snapshot: HostSnapshotView) -> Result<()>;
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        None
    }
}

/// Owned data a foreground prompt needs from the TUI turn thread.
/// The worker builds borrowed [`Turn`] views from these accessors.
pub(crate) trait ChatPromptRequest: Send + 'static {
    fn cwd(&self) -> &Utf8Path;
    fn repo_temp_root(&self) -> Option<&Utf8Path> {
        None
    }
    fn environment(&self) -> &ProjectCommandEnvironment;
    fn options(&self) -> &HarnessOptions;
    fn read_only(&self) -> bool;
    fn plan(&self) -> bool;
    fn prompt(&self) -> &str;
    fn images(&self) -> &[HarnessImageAttachment];
    fn resume(&self) -> bool;
    fn session_file(&self) -> Option<&Utf8Path>;
    fn cancellation(&self) -> CancellationToken;
    fn approval(&self) -> &Resolution;
    fn role(&self) -> Option<crate::workflows::types::HarnessRole>;
    fn background_steer_eligible(&self) -> bool;
    fn posture(&self) -> &LaunchPosture;
    fn anchor_turn(&self) -> u64;
    fn opencode_warning_emitted(&self) -> bool;
    fn take_steer(&mut self) -> Option<mpsc::UnboundedReceiver<Steer>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostStatus {
    Starting,
    Ready,
    Foreground,
    Background,
    Failed,
    Stopped,
}

#[derive(Debug, Clone)]
pub(crate) struct HostSnapshot {
    pub status: HostStatus,
    pub posture: Option<LaunchPosture>,
    pub session: Option<Session>,
    pub steering: bool,
    pub background_active: bool,
    pub background_tools: usize,
    pub background_labels: Vec<String>,
    pub pending_dialog: bool,
    pub failed: Option<String>,
}

impl Default for HostSnapshot {
    fn default() -> Self {
        Self {
            status: HostStatus::Starting,
            posture: None,
            session: None,
            steering: false,
            background_active: false,
            background_tools: 0,
            background_labels: Vec::new(),
            pending_dialog: false,
            failed: None,
        }
    }
}

/// Result of an asynchronous background steering attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SteerResult {
    Delivery(Delivery),
}

pub(super) enum Command<R> {
    Prompt {
        request: R,
        ack: tokio::sync::oneshot::Sender<()>,
        reply: tokio::sync::oneshot::Sender<Result<Outcome>>,
    },
    Steer {
        steer: Steer,
        reply: tokio::sync::oneshot::Sender<SteerResult>,
    },
    StopBackground {
        reply: tokio::sync::oneshot::Sender<()>,
    },
    Shutdown {
        reply: tokio::sync::oneshot::Sender<()>,
    },
}

/// Cloneable handle owned by the chat tab. Dropping the last handle closes
/// the command channel, which asks the worker to shut the process tree
/// down off the TUI thread; it never terminates a process synchronously.
pub(crate) struct ChatHostHandle<R> {
    cmd: mpsc::UnboundedSender<Command<R>>,
    state: Arc<Mutex<HostSnapshot>>,
    generation: u64,
    posture: LaunchPosture,
}

impl<R> Clone for ChatHostHandle<R> {
    fn clone(&self) -> Self {
        Self {
            cmd: self.cmd.clone(),
            state: self.state.clone(),
            generation: self.generation,
            posture: self.posture.clone(),
        }
    }
}

impl<R> std::fmt::Debug for ChatHostHandle<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatHostHandle")
            .field("generation", &self.generation)
            .field("posture", &self.posture)
            .finish_non_exhaustive()
    }
}

impl<R> ChatHostHandle<R> {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn snapshot(&self) -> HostSnapshot {
        self.state.lock().expect("chat host state").clone()
    }

    /// Submit a foreground prompt. The ack resolves once the worker has
    /// accepted the prompt and is about to run it; a closed ack channel
    /// means the worker died before acceptance and the caller may respawn
    /// and resend exactly once.
    pub(crate) fn prompt(
        &self,
        request: R,
    ) -> Result<(
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Receiver<Result<Outcome>>,
    )> {
        let (ack, ack_rx) = tokio::sync::oneshot::channel();
        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        self.cmd
            .send(Command::Prompt {
                request,
                ack,
                reply,
            })
            .map_err(|_| anyhow!("OpenCode chat host is not running"))?;
        Ok((ack_rx, reply_rx))
    }

    /// Attempt to steer user input into an active background provider turn.
    pub(crate) fn steer(
        &self,
        steer: Steer,
    ) -> Result<tokio::sync::oneshot::Receiver<SteerResult>> {
        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        self.cmd
            .send(Command::Steer { steer, reply })
            .map_err(|_| anyhow!("OpenCode chat host is not running"))?;
        Ok(reply_rx)
    }

    pub(crate) fn stop_background(&self) -> Result<tokio::sync::oneshot::Receiver<()>> {
        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        self.cmd
            .send(Command::StopBackground { reply })
            .map_err(|_| anyhow!("OpenCode chat host is not running"))?;
        Ok(reply_rx)
    }

    /// Ask the worker to stop the process tree and report completion.
    pub(crate) fn shutdown(&self) -> tokio::sync::oneshot::Receiver<()> {
        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        if self.cmd.send(Command::Shutdown { reply }).is_err() {
            // Worker already gone; its drop path terminates the tree.
            let (done, done_rx) = tokio::sync::oneshot::channel();
            let _ = done.send(());
            return done_rx;
        }
        reply_rx
    }

    pub(crate) fn shutdown_async(&self) {
        let receiver = self.shutdown();
        std::thread::spawn(move || {
            let _ = receiver.blocking_recv();
        });
    }
}

#[cfg(test)]
pub(super) fn test_channel_pair<R>(
    generation: u64,
    posture: LaunchPosture,
) -> (
    ChatHostHandle<R>,
    mpsc::UnboundedReceiver<Command<R>>,
    Arc<Mutex<HostSnapshot>>,
) {
    let (cmd, cmd_rx) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(HostSnapshot {
        status: HostStatus::Starting,
        posture: Some(posture.clone()),
        ..HostSnapshot::default()
    }));
    (
        ChatHostHandle {
            cmd,
            state: state.clone(),
            generation,
            posture,
        },
        cmd_rx,
        state,
    )
}

#[cfg(test)]
pub(crate) fn test_handle<R>(generation: u64, posture: LaunchPosture) -> ChatHostHandle<R> {
    let (handle, _cmd_rx, _state) = test_channel_pair(generation, posture);
    handle
}

fn set_state(state: &Arc<Mutex<HostSnapshot>>, update: impl FnOnce(&mut HostSnapshot)) {
    let mut snapshot = state.lock().expect("chat host state");
    update(&mut snapshot);
}

/// Owned snapshot of the last foreground turn's launch inputs, used to
/// build borrowed [`Turn`] views in the worker.
struct TurnView {
    cwd: Utf8PathBuf,
    repo_temp_root: Option<Utf8PathBuf>,
    environment: ProjectCommandEnvironment,
    options: HarnessOptions,
    read_only: bool,
    plan: bool,
    approval: Resolution,
    session_file: Option<Utf8PathBuf>,
    role: Option<crate::workflows::types::HarnessRole>,
    provider: Provider,
}

impl TurnView {
    fn from_request<R: ChatPromptRequest>(request: &R) -> Self {
        Self {
            cwd: request.cwd().to_owned(),
            repo_temp_root: request.repo_temp_root().map(ToOwned::to_owned),
            environment: request.environment().clone(),
            options: request.options().clone(),
            read_only: request.read_only(),
            plan: request.plan(),
            approval: request.approval().clone(),
            session_file: request.session_file().map(ToOwned::to_owned),
            role: request.role(),
            provider: request.posture().provider,
        }
    }

    fn turn<'a>(
        &'a self,
        prompt: &'a str,
        images: &'a [HarnessImageAttachment],
        resume: bool,
        cancellation: CancellationToken,
        steer: Option<mpsc::UnboundedReceiver<Steer>>,
    ) -> Turn<'a> {
        Turn {
            approval: self.approval.clone(),
            cwd: &self.cwd,
            repo_temp_root: self.repo_temp_root.as_deref(),
            environment: &self.environment,
            options: &self.options,
            read_only: self.read_only,
            plan: self.plan,
            prompt,
            images,
            resume,
            session_file: self.session_file.as_deref(),
            cancellation,
            steer,
        }
    }
}

fn is_terminal_tool_status(status: Option<&str>) -> bool {
    matches!(
        status,
        Some("completed" | "failed" | "cancelled" | "canceled" | "interrupted")
    )
}

fn tool_status_kind(status: Option<&str>) -> BackgroundStatus {
    match status {
        Some("failed") => BackgroundStatus::Failed,
        Some("cancelled" | "canceled") => BackgroundStatus::Cancelled,
        Some("completed") => BackgroundStatus::Completed,
        Some("interrupted") => BackgroundStatus::Interrupted,
        _ => BackgroundStatus::Pending,
    }
}

#[derive(Debug, Clone, Default)]
struct ObservedTool {
    status: Option<String>,
    name: Option<String>,
    body: String,
}

/// Delegating [`Host`] that remembers the latest saved session and tool
/// states emitted during a foreground turn, so unfinished work can be
/// re-homed as background activity when the turn ends.
struct ObservedHost<H> {
    inner: H,
    last_session: Option<Session>,
    tools: BTreeMap<String, ObservedTool>,
}

impl<H: Host> ObservedHost<H> {
    fn finish(self) -> (H, BTreeMap<String, ObservedTool>) {
        (self.inner, self.tools)
    }

    fn unfinished(&self) -> Vec<(String, ObservedTool)> {
        self.tools
            .iter()
            .filter(|(_, tool)| !is_terminal_tool_status(tool.status.as_deref()))
            .map(|(id, tool)| (id.clone(), tool.clone()))
            .collect()
    }
}

impl<H: Host> Host for ObservedHost<H> {
    fn steering_request(&self) -> Option<&crate::harness_adapters::HarnessRequest> {
        self.inner.steering_request()
    }
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        self.inner.images()
    }
    fn workflow_output(&self) -> Option<crate::workflows::types::StepArtifactFormat> {
        self.inner.workflow_output()
    }
    fn inspection_only(&self) -> bool {
        self.inner.inspection_only()
    }
    fn interactive(&self) -> bool {
        self.inner.interactive()
    }
    fn approval(&mut self, approval: &Resolution) -> Result<()> {
        self.inner.approval(approval)
    }
    fn opencode_writable_warning(&mut self) -> Result<()> {
        self.inner.opencode_writable_warning()
    }
    fn provider_defaults(&self) -> bool {
        self.inner.provider_defaults()
    }
    fn provider(&self) -> Provider {
        self.inner.provider()
    }
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        self.inner.role()
    }
    fn form_generation(&self) -> Option<u64> {
        self.inner.form_generation()
    }
    fn resources(&self) -> Result<Vec<Value>> {
        self.inner.resources()
    }
    async fn delivery(&mut self, id: uuid::Uuid, state: Delivery) -> Result<()> {
        self.inner.delivery(id, state).await
    }
    fn live_tool(&mut self, update: &Value) {
        if let Some(id) = update["toolCallId"].as_str()
            && matches!(
                update["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            )
        {
            let tool = self.tools.entry(id.to_owned()).or_default();
            if let Some(status) = update["status"].as_str() {
                tool.status = Some(status.to_owned());
            }
            if let Some(title) = update["title"].as_str() {
                tool.name = Some(crate::log_redaction::redact_secrets(title));
            }
        }
        self.inner.live_tool(update);
    }
    fn progress(&mut self, update: crate::agent_progress::Update) {
        self.inner.progress(update);
    }
    fn live_usage(&self) -> Option<live_usage::LiveUsageHandle> {
        self.inner.live_usage()
    }
    fn idle_timeout(&self) -> Option<Duration> {
        self.inner.idle_timeout()
    }
    fn recover_idle(&mut self, recoveries: u32, timeout: Duration) -> Result<String> {
        self.inner.recover_idle(recoveries, timeout)
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        self.last_session = Some(session.clone());
        self.inner.session(session)
    }
    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()> {
        self.inner.usage(usage, records).await
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        if let TranscriptEvent::ToolOutput {
            method: Some(method),
            item_id: Some(id),
            name,
            body,
            status,
            ..
        } = &event
            && method == "acp/tool"
        {
            let tool = self.tools.entry(id.clone()).or_default();
            tool.status = status.clone().or_else(|| tool.status.clone());
            tool.name = name.clone().or_else(|| tool.name.clone());
            if !body.is_empty() {
                tool.body = body.clone();
            }
        }
        self.inner.event(event)
    }
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<Value>> {
        self.inner.immediate_answer(dialog)
    }
    fn question(&mut self, request: &AcpDialog) -> Result<PendingAnswer> {
        self.inner.question(request)
    }
    fn is_compaction(&self) -> bool {
        self.inner.is_compaction()
    }
    async fn before_prompt(&mut self, session: &Session) -> Result<()> {
        self.inner.before_prompt(session).await
    }
    async fn primary_response(&mut self, status: Delivery) -> Result<()> {
        self.inner.primary_response(status).await
    }
    async fn prompt_sent(&mut self) -> Result<()> {
        self.inner.prompt_sent().await
    }
    async fn finish_prompt(&mut self, text: &mut String) -> Result<PromptAction> {
        self.inner.finish_prompt(text).await
    }
}

/// [`Host`] used for provider activity outside a user turn. Events become
/// background journal records through the sink; dialogs are always
/// interactive (never auto-answered, even under Full Access).
struct BackgroundHost<'a, S> {
    view: &'a TurnView,
    sink: &'a mut S,
    generation: u64,
    anchor_turn: u64,
    turn_key: String,
    item_key: String,
}

impl<'a, S: ChatHostSink> BackgroundHost<'a, S> {
    fn record(
        &self,
        item: String,
        kind: BackgroundKind,
        status: BackgroundStatus,
    ) -> BackgroundRecord {
        background_record(
            self.generation,
            self.anchor_turn,
            self.turn_key.clone(),
            item,
            kind,
            status,
        )
    }
}

impl<S: ChatHostSink> Host for BackgroundHost<'_, S> {
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        self.sink.images()
    }
    fn interactive(&self) -> bool {
        true
    }
    fn provider(&self) -> Provider {
        self.view.provider
    }
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        self.view.role
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        if let Some(path) = &self.view.session_file {
            write_json(path, session)?;
        }
        Ok(())
    }
    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()> {
        let has_usage = usage.tool_calls > 0
            || usage.context_window_compactions > 0
            || usage.tokens_read > 0
            || usage.tokens_written > 0
            || usage.tokens_cached > 0
            || usage.tokens_cache_written > 0
            || records.iter().any(|request| {
                request.input_tokens > 0
                    || request.output_tokens > 0
                    || request.cached_input_tokens > 0
                    || request
                        .cache_write_input_tokens
                        .is_some_and(|tokens| tokens > 0)
                    || request.reported_turn_usd.is_some()
                    || request.reported_turn_usd_partial.is_some()
            });
        if !has_usage {
            return Ok(());
        }
        let mut record = self.record(
            format!("{}:usage", self.turn_key),
            BackgroundKind::Usage,
            BackgroundStatus::Completed,
        );
        record.usage = Some(usage);
        record.requests = records.to_vec();
        self.sink.background(record)
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        let record = match &event {
            TranscriptEvent::Agent { body } => {
                let mut record = self.record(
                    self.item_key.clone(),
                    BackgroundKind::Message,
                    BackgroundStatus::Pending,
                );
                record.body = crate::log_redaction::redact_secrets(body);
                record
            }
            TranscriptEvent::ToolOutput {
                method,
                name,
                body,
                item_id,
                status,
                ..
            } => {
                let image = crate::tui::image_history::reference(&event);
                let is_tool = method.as_deref() == Some("acp/tool");
                let item = if let Some(image) = image {
                    if self.item_key.ends_with(":image") {
                        // Inline ACP images already carry the stable image key.
                        self.item_key.clone()
                    } else {
                        format!("{}:image:{image}", self.item_key)
                    }
                } else {
                    item_id.clone().unwrap_or_else(|| self.item_key.clone())
                };
                let mut record = self.record(
                    item,
                    if image.is_some() {
                        BackgroundKind::Image
                    } else if is_tool {
                        BackgroundKind::Tool
                    } else {
                        BackgroundKind::Notice
                    },
                    if image.is_some() || (!is_tool && status.is_none()) {
                        BackgroundStatus::Completed
                    } else {
                        tool_status_kind(status.as_deref())
                    },
                );
                record.name = name.as_deref().map(crate::log_redaction::redact_secrets);
                record.state = status.clone();
                record.body = if let Some(image) = image {
                    format!("![Image](forgra:image/{image})")
                } else {
                    crate::log_redaction::redact_secrets(body)
                };
                record
            }
            TranscriptEvent::ToolCall { body, item_id, .. } => {
                let mut record = self.record(
                    item_id.clone().unwrap_or_else(|| self.item_key.clone()),
                    BackgroundKind::Notice,
                    BackgroundStatus::Pending,
                );
                record.body = crate::log_redaction::redact_secrets(body);
                record
            }
        };
        if record.body.is_empty()
            && matches!(
                record.kind,
                BackgroundKind::Message | BackgroundKind::Notice
            )
        {
            return Ok(());
        }
        self.sink.background(record)
    }
    fn immediate_answer(&mut self, _dialog: &AcpDialog) -> Result<Option<Value>> {
        // Background dialogs never use the immediate-answer path.
        Ok(None)
    }
    fn question(&mut self, dialog: &AcpDialog) -> Result<PendingAnswer> {
        self.sink.dialog(dialog, &self.turn_key.clone())
    }
}

/// Marker: the host crashed before dispatching a queued prompt. The
/// caller may respawn the host and resend exactly once.
pub(crate) const HOST_CRASHED_BEFORE_DISPATCH: &str =
    "opencode chat host crashed before dispatching the prompt";

fn is_crash_error(error: &anyhow::Error) -> bool {
    for cause in error.chain() {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
            )
        {
            return true;
        }
        let message = cause.to_string();
        if message.contains("closed its connection")
            || message.contains("invalid ACP message")
            || message.contains("stopped reading requests")
        {
            return true;
        }
    }
    false
}

#[derive(Debug)]
struct ToolTrack {
    provider_id: String,
    status: Option<String>,
    name: Option<String>,
}

struct ActiveTurn {
    key: String,
    provider_id: Option<String>,
    synth_id: u64,
    usage: TurnUsage,
    outcome: Outcome,
    /// Merged tool states by journal item key.
    tools: BTreeMap<String, Value>,
    tool_ordinal: u64,
    markdown: AgentMessage,
    pending_text: String,
    body: String,
    direct: crate::tui::image_history::DirectImages,
    message_item: Option<String>,
    message_id: Option<String>,
    block_ordinal: u64,
    items: Vec<String>,
    received_text: String,
    emitted_len: usize,
    usage_seen: bool,
}

impl ActiveTurn {
    fn note_item(&mut self, item: &str) {
        if !self.items.iter().any(|existing| existing == item) {
            self.items.push(item.to_owned());
        }
    }

    fn boundary_clean(&self) -> bool {
        self.usage_seen
            && self
                .tools
                .values()
                .all(|state| is_terminal_tool_status(state["status"].as_str()))
    }
}

struct PendingPrompt<R> {
    request: R,
    reply: tokio::sync::oneshot::Sender<Result<Outcome>>,
}

struct SteeringWait<R> {
    rpc_id: u64,
    prompt_request: Option<PendingPrompt<R>>,
    steer_reply: Option<tokio::sync::oneshot::Sender<SteerResult>>,
    text: String,
    images: usize,
}

fn provider_turn_id(update: &Value, params: &Value) -> Option<String> {
    let stringify = |value: &Value| -> Option<String> {
        match value {
            Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        }
    };
    [
        update.get("promptId"),
        params.get("promptId"),
        update.pointer("/_meta/promptId"),
        params.pointer("/_meta/promptId"),
        update.get("turnId"),
        params.get("turnId"),
        update.pointer("/_meta/turnId"),
    ]
    .into_iter()
    .flatten()
    .find_map(stringify)
}

fn tool_item_key(session_id: &str, provider_id: &str) -> String {
    format!("bg:{session_id}:tool:{provider_id}")
}

fn message_item_key(session_id: &str, message_id: &str) -> String {
    format!("bg:{session_id}:msg:{message_id}")
}

/// Images inside a background message keep their own stable journal item so
/// an image revision never replaces the message block that contains it.
fn image_item_key(item: &str) -> String {
    format!("{item}:image")
}

fn dialog_item_key(session_id: &str, dialog: &AcpDialog) -> String {
    let id = match &dialog.id {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    };
    format!("bg:{session_id}:dialog:{id}")
}

fn save_session_file(view: &TurnView, session: &Session) -> Result<()> {
    if let Some(path) = &view.session_file {
        write_json(path, session)?;
    }
    Ok(())
}

/// Map an already redacted journal prefix back to raw streaming bytes so a
/// respawned host skips replayed chunks without splitting UTF-8 or secrets.
fn replayed_raw_prefix_len(raw: &str, redacted_prefix: &str) -> usize {
    if redacted_prefix.is_empty() {
        return 0;
    }
    let redacted = crate::log_redaction::redact_secrets(raw);
    if !redacted.starts_with(redacted_prefix) {
        return 0;
    }
    if redacted == redacted_prefix {
        return raw.len();
    }
    for (index, _) in raw.char_indices().skip(1) {
        if crate::log_redaction::redact_secrets(&raw[..index]) == redacted_prefix {
            return index;
        }
    }
    let mut fallback = redacted_prefix.len().min(raw.len());
    while fallback > 0 && !raw.is_char_boundary(fallback) {
        fallback -= 1;
    }
    fallback
}

/// Ensure an active background turn for `provider_id`, creating one when
/// needed. A completed previous turn must be finalized by the caller when
/// the provider identity changes.
#[allow(clippy::too_many_arguments)]
fn ensure_active_turn<'turn>(
    session: &Session,
    view: &TurnView,
    active: &'turn mut Option<ActiveTurn>,
    next_ordinal: &mut u64,
    provider_id: Option<String>,
) -> &'turn mut ActiveTurn {
    if active.is_none() {
        let ordinal = *next_ordinal;
        *next_ordinal += 1;
        let key = match &provider_id {
            Some(id) => format!("bg:{}:{id}", session.session_id),
            None => format!("bg:{}:turn{ordinal}", session.session_id),
        };
        let synth_id = u64::MAX - ordinal;
        let mut usage = TurnUsage::new(session, None);
        usage.start_prompt(synth_id, session, view.options.model.as_deref(), false, "");
        *active = Some(ActiveTurn {
            key,
            provider_id: provider_id.clone(),
            synth_id,
            usage,
            outcome: Outcome::default(),
            tools: BTreeMap::new(),
            tool_ordinal: 0,
            markdown: AgentMessage::default(),
            pending_text: String::new(),
            body: String::new(),
            direct: crate::tui::image_history::DirectImages::default(),
            message_item: None,
            message_id: None,
            block_ordinal: 0,
            items: Vec::new(),
            received_text: String::new(),
            emitted_len: 0,
            usage_seen: false,
        });
    }
    let turn = active.as_mut().expect("active turn just ensured");
    if turn.provider_id.is_none()
        && let Some(id) = provider_id
    {
        // Promote a synthetic fallback identity once the provider reports a
        // stable prompt identity so respawned hosts derive the same keys.
        turn.provider_id = Some(id.clone());
        turn.key = format!("bg:{}:{id}", session.session_id);
    }
    turn
}

/// Finalize the active background turn: flush message text, publish final
/// usage charges, and journal terminal records for unfinished items.
#[allow(clippy::too_many_arguments)]
async fn complete_active_turn<S: ChatHostSink>(
    session: &mut Session,
    view: &TurnView,
    sink: &mut S,
    generation: u64,
    anchor_turn: u64,
    active: &mut Option<ActiveTurn>,
    tools: &mut BTreeMap<String, ToolTrack>,
    status: BackgroundStatus,
) -> Result<()> {
    let Some(mut turn) = active.take() else {
        return Ok(());
    };
    let item_keys = turn.items.clone();
    let mut host = BackgroundHost {
        view,
        sink,
        generation,
        anchor_turn,
        turn_key: turn.key.clone(),
        item_key: turn.message_item.clone().unwrap_or_default(),
    };
    complete_agent(
        &mut turn.markdown,
        &mut host,
        &mut turn.pending_text,
        &mut turn.body,
        true,
    )?;
    for item in &item_keys {
        if !turn.tools.contains_key(item) {
            let mut record = host.record(item.clone(), BackgroundKind::Message, status);
            record.body = String::new();
            host.sink.background(record)?;
        }
    }
    for (item_key, state) in &turn.tools {
        let state_status = state["status"].as_str();
        if is_terminal_tool_status(state_status) {
            continue;
        }
        let event = tool_event(item_key, state);
        let mut record = host.record(item_key.clone(), BackgroundKind::Tool, status);
        record.name = event_name(&event).map(|name| crate::log_redaction::redact_secrets(&name));
        record.state = state_status.map(str::to_owned);
        record.body = crate::log_redaction::redact_secrets(event.body());
        if let Some(track) = tools.get_mut(item_key) {
            track.status = Some(match status {
                BackgroundStatus::Completed => "completed".into(),
                BackgroundStatus::Interrupted => "interrupted".into(),
                BackgroundStatus::Stopped => "stopped".into(),
                BackgroundStatus::Cancelled => "cancelled".into(),
                BackgroundStatus::Failed => "failed".into(),
                _ => "interrupted".into(),
            });
        }
        host.sink.background(record)?;
    }
    if turn.usage_seen {
        turn.usage.mark_completed();
        let turn_view = view.turn("", &[], false, CancellationToken::new(), None);
        let _ = turn
            .usage
            .publish(&mut turn.outcome, &turn_view, session, &mut host)
            .await;
    }
    Ok(())
}

fn event_name(event: &TranscriptEvent) -> Option<String> {
    match event {
        TranscriptEvent::ToolOutput { name, .. } => name.clone(),
        TranscriptEvent::ToolCall { name, .. } => name.clone(),
        TranscriptEvent::Agent { .. } => None,
    }
}

fn bg_labels(active: &Option<ActiveTurn>, tools: &BTreeMap<String, ToolTrack>) -> Vec<String> {
    let mut labels: Vec<String> = tools
        .values()
        .filter(|track| !is_terminal_tool_status(track.status.as_deref()))
        .map(|track| {
            let label = track
                .name
                .clone()
                .unwrap_or_else(|| track.provider_id.clone());
            crate::log_redaction::redact_secrets(&label)
                .chars()
                .take(48)
                .collect()
        })
        .collect();
    if labels.is_empty() && active.is_some() {
        labels.push("background work".into());
    }
    labels.truncate(4);
    labels
}

async fn terminate_client<W: tokio::io::AsyncWrite + Unpin, Rd: tokio::io::AsyncRead + Unpin>(
    client: &mut Connection<W, Rd>,
) {
    let _ = tokio::time::timeout(Duration::from_secs(1), client.input.shutdown()).await;
    if let Some(process) = client.process.as_mut()
        && matches!(
            tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await,
            Ok(Ok(_))
        )
    {
        let _ = process.tree.root_exited();
    }
    // Dropping `process` terminates any remaining process tree.
    drop(client.process.take());
}

struct Worker<W, Rd, H, S, Rq, F> {
    client: Connection<W, Rd>,
    session: Session,
    image_cap: bool,
    approval: Resolution,
    factory: F,
    sink: S,
    state: Arc<Mutex<HostSnapshot>>,
    generation: u64,
    #[allow(dead_code)]
    posture: LaunchPosture,
    view: TurnView,
    anchor_turn: u64,
    cmd_rx: mpsc::UnboundedReceiver<Command<Rq>>,
    tools: BTreeMap<String, ToolTrack>,
    active: Option<ActiveTurn>,
    next_ordinal: u64,
    dialogs: VecDeque<(AcpDialog, String)>,
    pending_dialog: Option<(AcpDialog, String, PendingAnswer)>,
    pending_prompt: Option<PendingPrompt<Rq>>,
    steering_wait: Option<SteeringWait<Rq>>,
    child_tools: BTreeMap<String, Value>,
    seen_messages: BTreeMap<String, String>,
    seen_usage: BTreeSet<String>,
    seen_turns: BTreeSet<String>,
    seen_tools: BTreeSet<String>,
    dead: bool,
    dead_error: Option<String>,
    warning_emitted: bool,
    skip_next_configure: bool,
    last_published: (bool, usize, bool, Option<String>, Vec<String>),
    _host: std::marker::PhantomData<H>,
}

enum Act<Rq> {
    None,
    RunForeground(PendingPrompt<Rq>),
    StopBackground(tokio::sync::oneshot::Sender<()>),
    Shutdown(Option<tokio::sync::oneshot::Sender<()>>),
    MarkDead(String),
}

impl<W, Rd, H, S, Rq, F> Worker<W, Rd, H, S, Rq, F>
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    H: Host + Send,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
    F: FnMut(&Rq) -> (H, S),
{
    fn background_active(&self) -> bool {
        self.active.is_some()
    }

    fn unfinished_tools(&self) -> usize {
        self.tools
            .values()
            .filter(|track| !is_terminal_tool_status(track.status.as_deref()))
            .count()
    }

    fn publish_state(&mut self) {
        let active = self.active.is_some();
        let tools = self.unfinished_tools();
        let pending_dialog = self.pending_dialog.is_some() || !self.dialogs.is_empty();
        let failed = self.dead_error.clone();
        let labels = bg_labels(&self.active, &self.tools);
        set_state(&self.state, |snapshot| {
            snapshot.background_active = active;
            snapshot.background_tools = tools;
            snapshot.background_labels = labels.clone();
            snapshot.pending_dialog = pending_dialog;
            snapshot.failed = failed.clone();
            snapshot.session = Some(self.session.clone());
            if !matches!(
                snapshot.status,
                HostStatus::Foreground | HostStatus::Failed | HostStatus::Stopped
            ) {
                snapshot.status = if active || pending_dialog || tools > 0 {
                    HostStatus::Background
                } else {
                    HostStatus::Ready
                };
            }
        });
        let comparable = (
            active,
            tools,
            pending_dialog,
            failed.clone(),
            labels.clone(),
        );
        if comparable != self.last_published {
            self.last_published = comparable;
            let _ = self.sink.state(HostSnapshotView {
                active,
                tools,
                labels,
                pending_dialog,
                failed,
                session: Some(self.session.clone()),
            });
        }
    }

    async fn mark_dead(&mut self, error: String) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.dead_error = Some(error.clone());
        set_state(&self.state, |snapshot| {
            snapshot.status = HostStatus::Failed;
            snapshot.failed = Some(error.clone());
            snapshot.background_active = false;
        });
        if let Some(wait) = self.steering_wait.take() {
            // The steering RPC was already sent; its delivery is uncertain
            // rather than safe to resend against a fresh host.
            let unconfirmed = wait.steer_reply.is_some() || wait.prompt_request.is_some();
            if unconfirmed {
                let turn_key = self
                    .active
                    .as_ref()
                    .map(|turn| turn.key.clone())
                    .unwrap_or_else(|| format!("bg:{}:steer", self.session.session_id));
                let mut record = background_record(
                    self.generation,
                    self.anchor_turn,
                    turn_key,
                    format!(
                        "bg:{}:steer:{}:unconfirmed",
                        self.session.session_id, wait.rpc_id
                    ),
                    BackgroundKind::Notice,
                    BackgroundStatus::Completed,
                );
                record.body = "Steering unconfirmed; the message was not resent.".into();
                let _ = self.sink.background(record);
            }
            if let Some(reply) = wait.steer_reply {
                let _ = reply.send(SteerResult::Delivery(Delivery::Unconfirmed));
            }
            if let Some(prompt) = wait.prompt_request {
                let _ = prompt.reply.send(Err(anyhow!(
                    "OpenCode steering delivery unconfirmed; message not resent"
                )));
            }
        }
        if let Some(prompt) = self.pending_prompt.take() {
            let _ = prompt
                .reply
                .send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
        }
        self.withdraw_dialogs(BackgroundStatus::Interrupted).await;
        let Worker {
            session,
            view,
            sink,
            generation,
            anchor_turn,
            active,
            tools,
            ..
        } = self;
        let _ = complete_active_turn(
            session,
            view,
            sink,
            *generation,
            *anchor_turn,
            active,
            tools,
            BackgroundStatus::Interrupted,
        )
        .await;
        let mut notice = background_record(
            *generation,
            *anchor_turn,
            format!("bg:{}:host", session.session_id),
            format!("bg:{}:host-failed:{}", session.session_id, *generation),
            BackgroundKind::Notice,
            BackgroundStatus::Failed,
        );
        notice.name = Some("host failure".into());
        notice.body =
            crate::log_redaction::redact_secrets(&format!("OpenCode host failed: {error}"));
        let _ = sink.background(notice);
        terminate_client(&mut self.client).await;
        self.publish_state();
    }

    fn settle_steering_wait_unconfirmed(&mut self) {
        if let Some(wait) = self.steering_wait.take() {
            let turn_key = self
                .active
                .as_ref()
                .map(|turn| turn.key.clone())
                .unwrap_or_else(|| format!("bg:{}:steer", self.session.session_id));
            let mut record = background_record(
                self.generation,
                self.anchor_turn,
                turn_key,
                format!(
                    "bg:{}:steer:{}:unconfirmed",
                    self.session.session_id, wait.rpc_id
                ),
                BackgroundKind::Notice,
                BackgroundStatus::Completed,
            );
            record.body = "Steering unconfirmed; the message was not resent.".into();
            let _ = self.sink.background(record);
            if let Some(reply) = wait.steer_reply {
                let _ = reply.send(SteerResult::Delivery(Delivery::Unconfirmed));
            }
            if let Some(prompt) = wait.prompt_request {
                let _ = prompt.reply.send(Err(anyhow!(
                    "OpenCode steering delivery unconfirmed; message not resent"
                )));
            }
        }
    }

    async fn withdraw_dialogs(&mut self, status: BackgroundStatus) {
        let Worker {
            session,
            sink,
            generation,
            anchor_turn,
            dialogs,
            pending_dialog,
            ..
        } = self;
        let mut withdrawn = Vec::new();
        if let Some((dialog, turn_key, _)) = pending_dialog.take() {
            withdrawn.push((dialog, turn_key));
        }
        withdrawn.extend(dialogs.drain(..));
        for (dialog, turn_key) in withdrawn {
            let mut record = background_record(
                *generation,
                *anchor_turn,
                turn_key,
                dialog_item_key(&session.session_id, &dialog),
                BackgroundKind::Dialog,
                status,
            );
            record.body = crate::log_redaction::redact_secrets(&dialog.question.question);
            let _ = sink.background(record);
        }
    }

    async fn stop_background(&mut self) {
        if self.active.is_none() && self.unfinished_tools() == 0 {
            self.withdraw_dialogs(BackgroundStatus::Stopped).await;
            self.publish_state();
            return;
        }
        self.withdraw_dialogs(BackgroundStatus::Stopped).await;
        self.client.cancel_session(&self.session).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while self.active.is_some() && tokio::time::Instant::now() < deadline {
            let read = if let Some(msg) = self.client.deferred.pop_front() {
                Ok(Ok(msg))
            } else {
                tokio::time::timeout_at(deadline, self.client.read()).await
            };
            match read {
                Ok(Ok(msg)) => {
                    let result = {
                        let Worker {
                            client,
                            session,
                            view,
                            sink,
                            generation,
                            anchor_turn,
                            active,
                            tools,
                            dialogs,
                            child_tools,
                            seen_messages,
                            seen_usage,
                            seen_turns,
                            seen_tools,
                            next_ordinal,
                            steering_wait,
                            pending_prompt,
                            approval,
                            state,
                            ..
                        } = self;
                        let mut prev = 0usize;
                        handle_drain_message(
                            client,
                            session,
                            view,
                            sink,
                            *generation,
                            *anchor_turn,
                            active,
                            tools,
                            dialogs,
                            child_tools,
                            seen_messages,
                            seen_usage,
                            seen_turns,
                            seen_tools,
                            next_ordinal,
                            steering_wait,
                            pending_prompt,
                            approval,
                            &mut prev,
                            state,
                            msg,
                        )
                        .await
                    };
                    if let Err(error) = result {
                        self.mark_dead(format!("{error:#}")).await;
                        return;
                    }
                }
                Ok(Err(error)) => {
                    self.mark_dead(format!("{error:#}")).await;
                    return;
                }
                Err(_) => break,
            }
        }
        if self.active.is_some() {
            {
                let Worker {
                    session,
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    active,
                    tools,
                    ..
                } = self;
                let _ = complete_active_turn(
                    session,
                    view,
                    sink,
                    *generation,
                    *anchor_turn,
                    active,
                    tools,
                    BackgroundStatus::Stopped,
                )
                .await;
            }
            if let Some(prompt) = self.pending_prompt.take() {
                let _ = prompt
                    .reply
                    .send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
            }
            terminate_client(&mut self.client).await;
            self.dead = true;
            self.dead_error = None;
            set_state(&self.state, |snapshot| {
                snapshot.status = HostStatus::Stopped;
                snapshot.failed = None;
                snapshot.background_active = false;
                snapshot.pending_dialog = false;
            });
        }
        self.publish_state();
    }

    async fn shutdown(&mut self) {
        if !self.dead {
            if let Some(wait) = self.steering_wait.take() {
                if let Some(reply) = wait.steer_reply {
                    let _ = reply.send(SteerResult::Delivery(Delivery::Unconfirmed));
                }
                if let Some(prompt) = wait.prompt_request {
                    let _ = prompt.reply.send(Err(anyhow!(
                        "OpenCode steering delivery unconfirmed; message not resent"
                    )));
                }
            }
            if let Some(prompt) = self.pending_prompt.take() {
                let _ = prompt
                    .reply
                    .send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
            }
            self.client.cancel_session(&self.session).await;
            self.withdraw_dialogs(BackgroundStatus::Interrupted).await;
            {
                let Worker {
                    session,
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    active,
                    tools,
                    ..
                } = self;
                let _ = complete_active_turn(
                    session,
                    view,
                    sink,
                    *generation,
                    *anchor_turn,
                    active,
                    tools,
                    BackgroundStatus::Interrupted,
                )
                .await;
            }
            terminate_client(&mut self.client).await;
            self.dead = true;
        }
        set_state(&self.state, |snapshot| {
            if snapshot.status != HostStatus::Failed {
                snapshot.status = HostStatus::Stopped;
            }
            snapshot.background_active = false;
            snapshot.pending_dialog = false;
        });
        self.publish_state();
    }
}

fn bg_host<'a, S: ChatHostSink>(
    view: &'a TurnView,
    sink: &'a mut S,
    generation: u64,
    anchor_turn: u64,
    turn_key: String,
    item_key: String,
) -> BackgroundHost<'a, S> {
    BackgroundHost {
        view,
        sink,
        generation,
        anchor_turn,
        turn_key,
        item_key,
    }
}

/// Surface the next queued background dialog through the sink. Dialogs are
/// always interactive; the sink never auto-answers.
#[allow(clippy::too_many_arguments)]
fn surface_next_dialog<S: ChatHostSink>(
    session: &Session,
    sink: &mut S,
    generation: u64,
    anchor_turn: u64,
    dialogs: &mut VecDeque<(AcpDialog, String)>,
    pending_dialog: &mut Option<(AcpDialog, String, PendingAnswer)>,
) -> Result<()> {
    if pending_dialog.is_some() {
        return Ok(());
    }
    let Some((dialog, turn_key)) = dialogs.pop_front() else {
        return Ok(());
    };
    match sink.dialog(&dialog, &turn_key) {
        Ok(answer) => {
            *pending_dialog = Some((dialog, turn_key, answer));
        }
        Err(error) => {
            let mut record = background_record(
                generation,
                anchor_turn,
                turn_key,
                dialog_item_key(&session.session_id, &dialog),
                BackgroundKind::Dialog,
                BackgroundStatus::Failed,
            );
            record.body = format!("background dialog unavailable: {error:#}");
            sink.background(record)?;
        }
    }
    Ok(())
}

fn complete_current_message<S: ChatHostSink>(
    active: &mut ActiveTurn,
    host: &mut BackgroundHost<'_, S>,
) -> Result<()> {
    if active.message_item.is_some() {
        complete_agent(
            &mut active.markdown,
            host,
            &mut active.pending_text,
            &mut active.body,
            true,
        )?;
        active.markdown = AgentMessage::default();
        active.body.clear();
        active.direct = crate::tui::image_history::DirectImages::default();
        active.received_text.clear();
        active.emitted_len = 0;
        active.message_item = None;
        active.message_id = None;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_drain_message<W, Rd, S, Rq>(
    client: &mut Connection<W, Rd>,
    session: &mut Session,
    view: &TurnView,
    sink: &mut S,
    generation: u64,
    anchor_turn: u64,
    active: &mut Option<ActiveTurn>,
    tools: &mut BTreeMap<String, ToolTrack>,
    dialogs: &mut VecDeque<(AcpDialog, String)>,
    child_tools: &mut BTreeMap<String, Value>,
    seen_messages: &BTreeMap<String, String>,
    seen_usage: &BTreeSet<String>,
    seen_turns: &BTreeSet<String>,
    seen_tools: &BTreeSet<String>,
    next_ordinal: &mut u64,
    steering_wait: &mut Option<SteeringWait<Rq>>,
    pending_prompt: &mut Option<PendingPrompt<Rq>>,
    approval: &Resolution,
    prev_tools: &mut usize,
    state: &Arc<Mutex<HostSnapshot>>,
    msg: Value,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
{
    let _ = prev_tools;
    // RPC reply (steering).
    if msg.get("method").is_none() {
        if let Some(rpc_id) = msg["id"].as_u64()
            && steering_wait
                .as_ref()
                .is_some_and(|wait| wait.rpc_id == rpc_id)
        {
            let wait = steering_wait.take().expect("steering wait checked");
            let delivery = steering_delivery(&msg, true);
            let turn_key = active
                .as_ref()
                .map(|turn| turn.key.clone())
                .unwrap_or_else(|| format!("bg:{}:steer", session.session_id));
            match delivery {
                Delivery::Accepted => {
                    let mut record = background_record(
                        generation,
                        anchor_turn,
                        turn_key.clone(),
                        format!("{turn_key}:injected:{}", wait.rpc_id),
                        BackgroundKind::Injected,
                        BackgroundStatus::Completed,
                    );
                    record.body = crate::log_redaction::redact_secrets(&wait.text);
                    if wait.images > 0 {
                        let trimmed = record.body.trim();
                        if trimmed.is_empty()
                            || trimmed == crate::prompt_catalog::IMAGE_ONLY_FALLBACK
                        {
                            record.body = format!("[{} image(s)]", wait.images);
                        } else {
                            record
                                .body
                                .push_str(&format!(" [{} image(s)]", wait.images));
                        }
                    }
                    sink.background(record)?;
                    if let Some(reply) = wait.steer_reply {
                        let _ = reply.send(SteerResult::Delivery(Delivery::Accepted));
                    }
                    if let Some(prompt) = wait.prompt_request {
                        let _ = prompt.reply.send(Err(anyhow!(STEERED_INTO_BACKGROUND)));
                    }
                }
                Delivery::Queued => {
                    if let Some(reply) = wait.steer_reply {
                        let _ = reply.send(SteerResult::Delivery(Delivery::Queued));
                    }
                    if let Some(prompt) = wait.prompt_request {
                        if pending_prompt.is_none() {
                            *pending_prompt = Some(prompt);
                        } else {
                            let _ = prompt.reply.send(Err(anyhow!(
                                "another prompt is already queued behind background work"
                            )));
                        }
                    }
                }
                _ => {
                    let mut record = background_record(
                        generation,
                        anchor_turn,
                        turn_key.clone(),
                        format!("{turn_key}:steer:{}:unconfirmed", wait.rpc_id),
                        BackgroundKind::Notice,
                        BackgroundStatus::Completed,
                    );
                    record.body = "Steering unconfirmed; the message was not resent.".into();
                    sink.background(record)?;
                    if let Some(reply) = wait.steer_reply {
                        let _ = reply.send(SteerResult::Delivery(Delivery::Unconfirmed));
                    }
                    if let Some(prompt) = wait.prompt_request {
                        let _ = prompt.reply.send(Err(anyhow!(
                            "OpenCode steering delivery unconfirmed; message not resent"
                        )));
                    }
                }
            }
        }
        return Ok(());
    }
    let params = msg["params"].clone();
    if params["sessionId"] != session.session_id {
        if msg.get("id").is_some() {
            client.unsupported(&msg["id"]).await?;
        }
        return Ok(());
    }
    // Provider request: permission, form, or unsupported.
    if msg.get("id").is_some() {
        let provider_id = provider_turn_id(&params["toolCall"], &params);
        match AcpDialog::new_for(
            Provider::OpenCode,
            &msg,
            approval.effective,
            view.read_only,
            &view.cwd,
        ) {
            Ok(Some(mut dialog)) => {
                let turn = ensure_active_turn(session, view, active, next_ordinal, provider_id);
                let turn_key = turn.key.clone();
                dialog.bind_form(
                    view.session_file.as_deref(),
                    &view.cwd,
                    &session.session_id,
                    Some(anchor_turn),
                )?;
                let mut record = background_record(
                    generation,
                    anchor_turn,
                    turn_key.clone(),
                    dialog_item_key(&session.session_id, &dialog),
                    BackgroundKind::Dialog,
                    BackgroundStatus::Pending,
                );
                record.body = crate::log_redaction::redact_secrets(&dialog.question.question);
                sink.background(record)?;
                dialogs.push_back((dialog, turn_key));
            }
            Ok(None) => client.unsupported(&msg["id"]).await?,
            Err(_) => {
                client
                    .send(json!({"id":msg["id"],"error":{
                        "code":-32602,"message":"Invalid ACP form schema. Supply an object schema with local references."
                    }}))
                    .await?;
            }
        }
        return Ok(());
    }
    if msg["method"] != "session/update" {
        return Ok(());
    }
    let update = params["update"].clone();
    let update_kind = update["sessionUpdate"].as_str();
    if params["_meta"].get("opencode/child-session").is_some()
        || update["_meta"].get("opencode/child-session").is_some()
        || update["content"]["_meta"]
            .get("opencode/child-session")
            .is_some()
    {
        // Child-session updates do not advance the enclosing provider turn.
        let turn_key = active
            .as_ref()
            .map(|turn| turn.key.clone())
            .unwrap_or_default();
        let mut host = bg_host(view, sink, generation, anchor_turn, turn_key, String::new());
        let _ = opencode::child_update(&mut host, child_tools, &update)?;
        return Ok(());
    }
    let retry_notice = update_kind == Some("session_info_update")
        && update["_meta"].get("opencode/retry").is_some();
    let activity = matches!(
        update_kind,
        Some(
            "agent_message_chunk"
                | "tool_call"
                | "tool_call_update"
                | "usage_update"
                | "compaction_update"
        )
    ) || retry_notice;
    let provider_id = provider_turn_id(&update, &params);
    if let Some(id) = &provider_id
        && seen_turns.contains(&format!("bg:{}:{id}", session.session_id))
    {
        if active
            .as_ref()
            .is_some_and(|turn| turn.provider_id.is_none())
        {
            // Drop a synthetic turn created by replayed tool updates before
            // their identifying usage arrived; it has no live work.
            *active = None;
        }
        return Ok(());
    }
    if active.is_none()
        && update_kind == Some("tool_call_update")
        && is_terminal_tool_status(update["status"].as_str())
        && let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty())
        && seen_tools.contains(&tool_item_key(&session.session_id, id))
    {
        return Ok(());
    }
    if update_kind == Some("usage_update") {
        let key = provider_id
            .as_ref()
            .map(|id| format!("bg:{}:{id}", session.session_id))
            .or_else(|| active.as_ref().map(|turn| turn.key.clone()));
        if key.is_some_and(|key| seen_usage.contains(&format!("{key}:usage"))) {
            return Ok(());
        }
    }
    let turn_key = if activity {
        // A new identified provider turn finalizes the previous one.
        if let (Some(current), Some(incoming)) = (active.as_ref(), &provider_id)
            && current
                .provider_id
                .as_ref()
                .is_some_and(|existing| existing != incoming)
        {
            complete_active_turn(
                session,
                view,
                sink,
                generation,
                anchor_turn,
                active,
                tools,
                BackgroundStatus::Completed,
            )
            .await?;
        }
        ensure_active_turn(session, view, active, next_ordinal, provider_id)
            .key
            .clone()
    } else {
        active
            .as_ref()
            .map(|turn| turn.key.clone())
            .unwrap_or_default()
    };
    if activity || active.is_some() {
        // Child-session activity.
        {
            let mut host = bg_host(
                view,
                sink,
                generation,
                anchor_turn,
                turn_key.clone(),
                String::new(),
            );
            if opencode::child_update(&mut host, child_tools, &update)? {
                return Ok(());
            }
        }
        // Provider retry notices.
        if retry_notice {
            if let Some(Some((_, note))) = opencode::retry(&update) {
                let mut host = bg_host(
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    turn_key.clone(),
                    String::new(),
                );
                host.event(TranscriptEvent::tool_output(
                    Some("opencode/retry".into()),
                    Some("OpenCode".into()),
                    note,
                ))?;
            }
            return Ok(());
        }
        // Compaction completions.
        if let Some(turn) = active.as_ref() {
            let outstanding = BTreeMap::from([(turn.synth_id, PromptKind::Primary)]);
            let mut host = bg_host(
                view,
                sink,
                generation,
                anchor_turn,
                turn_key.clone(),
                turn.key.clone(),
            );
            let usage_ptr = active.as_mut().expect("active turn");
            handle_compaction(
                &msg,
                &outstanding,
                &view.turn("", &[], false, CancellationToken::new(), None),
                session,
                &mut usage_ptr.usage,
                &mut usage_ptr.outcome,
                &mut host,
            )
            .await?;
        }
    }
    match update_kind {
        Some("agent_message_chunk") => {
            let content = update["content"].clone();
            let image = content["type"] == "image";
            let text = content["text"].as_str().filter(|text| {
                !text.is_empty() && matches!(content["type"].as_str(), None | Some("text"))
            });
            if (!image && text.is_none())
                || [params.clone(), update.clone(), content.clone()]
                    .iter()
                    .any(|value| {
                        value["_meta"].get("opencode/child-session").is_some()
                            || value
                                .get("sessionId")
                                .is_some_and(|id| id != session.session_id.as_str())
                    })
            {
                return Ok(());
            }
            let turn = ensure_active_turn(session, view, active, next_ordinal, None);
            let message_id = update["messageId"].as_str().map(str::to_owned);
            let switch = match (&message_id, &turn.message_id) {
                (Some(incoming), Some(current)) => incoming != current,
                (Some(_), None) => turn.message_item.is_some(),
                _ => false,
            };
            if switch {
                let old_item = turn.message_item.clone().unwrap_or_default();
                let mut host = bg_host(
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    turn_key.clone(),
                    old_item,
                );
                complete_current_message(turn, &mut host)?;
                turn.markdown.key = None;
            }
            if turn.message_item.is_none() {
                let item = match &message_id {
                    Some(id) => message_item_key(&session.session_id, id),
                    None => {
                        turn.block_ordinal += 1;
                        format!("{}:block{}", turn.key, turn.block_ordinal)
                    }
                };
                turn.markdown.key = Some(item.clone());
                turn.message_item = Some(item);
                turn.message_id = message_id;
            }
            let item = turn.message_item.clone().expect("message item");
            turn.note_item(&item);
            if image {
                let image_item = image_item_key(&item);
                if seen_messages.contains_key(&image_item) {
                    return Ok(());
                }
                if let Some(store) = sink.images() {
                    let offset = turn.markdown.image_offset(
                        &store,
                        &turn.body.clone(),
                        &turn.pending_text.clone(),
                        None,
                    );
                    if crate::log_redaction::can_split_at_image(&turn.pending_text)
                        && turn.markdown.published.is_none()
                    {
                        let mut host = bg_host(
                            view,
                            sink,
                            generation,
                            anchor_turn,
                            turn_key.clone(),
                            item.clone(),
                        );
                        let mut pending = std::mem::take(&mut turn.pending_text);
                        flush_agent_text(&mut host, &mut pending)?;
                        turn.pending_text = pending;
                    }
                    if let Some(event) = turn.direct.acp_keyed(
                        &store,
                        "OpenCode",
                        &content,
                        offset,
                        image_item.clone(),
                    ) {
                        if let Some(id) = crate::tui::image_history::reference(&event) {
                            turn.markdown.direct.push((id, turn.body.len(), offset));
                        }
                        let mut host =
                            bg_host(view, sink, generation, anchor_turn, turn_key, image_item);
                        host.event(event)?;
                    }
                }
                return Ok(());
            }
            let Some(raw) = text else { return Ok(()) };
            turn.received_text.push_str(raw);
            let seen = seen_messages.get(&item).cloned().unwrap_or_default();
            let redacted_received = crate::log_redaction::redact_secrets(&turn.received_text);
            let skip = if redacted_received.starts_with(&seen) {
                replayed_raw_prefix_len(&turn.received_text, &seen)
            } else {
                0
            };
            let from = turn.emitted_len.max(skip);
            if from < turn.received_text.len() {
                let emit = turn.received_text[from..].to_owned();
                turn.emitted_len = turn.received_text.len();
                turn.body.push_str(&emit);
                let mut host = bg_host(view, sink, generation, anchor_turn, turn_key, item);
                let body = turn.body.clone();
                turn.markdown
                    .chunk(&mut host, &mut turn.pending_text, &body, &emit)?;
                turn.body = body;
            } else {
                turn.emitted_len = turn.received_text.len();
            }
        }
        Some("tool_call" | "tool_call_update") => {
            let turn = ensure_active_turn(session, view, active, next_ordinal, None);
            if update["sessionUpdate"] == "tool_call" {
                let old_item = turn.message_item.clone().unwrap_or_default();
                let mut host = bg_host(
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    turn_key.clone(),
                    old_item,
                );
                complete_current_message(turn, &mut host)?;
            }
            let (item_key, provider_id_string) =
                match update["toolCallId"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => (tool_item_key(&session.session_id, id), id.to_owned()),
                    None => {
                        turn.tool_ordinal += 1;
                        let item = format!("{}:tool{}", turn.key, turn.tool_ordinal);
                        (item.clone(), item)
                    }
                };
            turn.note_item(&item_key);
            let state = turn
                .tools
                .entry(item_key.clone())
                .or_insert_with(|| json!({}));
            merge_tool_update(state, &update);
            let state_clone = state.clone();
            let status = state_clone["status"].as_str().map(str::to_owned);
            let name = state_clone["title"]
                .as_str()
                .map(crate::log_redaction::redact_secrets);
            let track = tools.entry(item_key.clone()).or_insert_with(|| ToolTrack {
                provider_id: provider_id_string.clone(),
                status: None,
                name: None,
            });
            track.status = status.clone().or_else(|| track.status.clone());
            track.name = name.clone().or_else(|| track.name.clone());
            let mut host = bg_host(
                view,
                sink,
                generation,
                anchor_turn,
                turn_key,
                item_key.clone(),
            );
            host.event(tool_event(&item_key, &state_clone))?;
            let _ = prev_tools;
            let turn = active.as_ref().expect("active turn");
            if turn.boundary_clean() {
                complete_active_turn(
                    session,
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    active,
                    tools,
                    BackgroundStatus::Completed,
                )
                .await?;
            }
        }
        Some("usage_update") => {
            let turn = ensure_active_turn(session, view, active, next_ordinal, None);
            turn.usage_seen = true;
            let synth = turn.synth_id;
            let outstanding = BTreeMap::from([(synth, PromptKind::Primary)]);
            let context = record_opencode_context(session, &update);
            if context.as_ref().is_some_and(|(changed, _)| *changed) {
                save_session_file(view, session)?;
                set_state(state, |snapshot| {
                    snapshot.session = Some(session.clone());
                });
            }
            let turn_ref = view.turn("", &[], false, CancellationToken::new(), None);
            // Provider prompt identities are opaque strings; attribute this
            // update to the background turn's synthetic usage key.
            let mut usage_msg = msg.clone();
            usage_msg["params"]["update"]["promptId"] = json!(synth);
            let turn = active.as_mut().expect("active turn");
            turn.usage
                .observe_message(&usage_msg, &outstanding, session);
            let mut host = bg_host(
                view,
                sink,
                generation,
                anchor_turn,
                turn_key,
                turn.key.clone(),
            );
            turn.usage
                .publish(&mut turn.outcome, &turn_ref, session, &mut host)
                .await?;
            let turn = active.as_ref().expect("active turn");
            if turn.boundary_clean() {
                complete_active_turn(
                    session,
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    active,
                    tools,
                    BackgroundStatus::Completed,
                )
                .await?;
            }
        }
        Some("available_commands_update") => {
            session.commands = update["availableCommands"].clone();
            save_session_file(view, session)?;
            set_state(state, |snapshot| {
                snapshot.session = Some(session.clone());
            });
        }
        Some("config_option_update") => {
            let previous_model = session.current_value("model").map(str::to_owned);
            session.config = update["configOptions"].clone();
            if session.provider() == Provider::OpenCode {
                let next_model = session.current_value("model").map(str::to_owned);
                if next_model != previous_model
                    && session.opencode_context.as_ref().is_some_and(|context| {
                        next_model.as_deref() != Some(context.model_id.as_str())
                    })
                {
                    session.opencode_context = None;
                }
            }
            save_session_file(view, session)?;
            set_state(state, |snapshot| {
                snapshot.session = Some(session.clone());
            });
        }
        _ => {}
    }
    Ok(())
}

impl<W, Rd, H, S, Rq, F> Worker<W, Rd, H, S, Rq, F>
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    H: Host + Send,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
    F: FnMut(&Rq) -> (H, S),
{
    async fn run_foreground_inner(&mut self, mut request: Rq) -> Result<Outcome> {
        self.view = TurnView::from_request(&request);
        self.anchor_turn = request.anchor_turn();
        let (host, sink) = (self.factory)(&request);
        self.sink = sink;
        let mut observed = ObservedHost {
            inner: host,
            last_session: None,
            tools: BTreeMap::new(),
        };
        set_state(&self.state, |snapshot| {
            snapshot.status = HostStatus::Foreground;
            snapshot.failed = None;
        });
        let steer = request.take_steer();
        let cancellation = request.cancellation();
        let turn = Turn {
            approval: request.approval().clone(),
            cwd: request.cwd(),
            repo_temp_root: request.repo_temp_root(),
            environment: request.environment(),
            options: request.options(),
            read_only: request.read_only(),
            plan: request.plan(),
            prompt: request.prompt(),
            images: request.images(),
            resume: request.resume(),
            session_file: request.session_file(),
            cancellation,
            steer,
        };
        // Session-applied selections are validated and applied over the
        // already-open session (model, effort, agent/mode). The first turn
        // arriving through `serve_chat_host` was already configured during
        // `client.open`, so reuse the opened approval without re-emitting
        // the writable warning or approval notice.
        let skip_configure = std::mem::replace(&mut self.skip_next_configure, false);
        let approval = if skip_configure {
            self.approval.clone()
        } else {
            match self.configure_turn(&turn, &mut observed).await {
                Ok(approval) => approval,
                Err(error) => {
                    if is_crash_error(&error) {
                        let message = format!("{error:#}");
                        self.mark_dead(message.clone()).await;
                        return Err(anyhow!("{HOST_CRASHED_BEFORE_DISPATCH}: {message}"));
                    }
                    if let Some(path) = &self.view.session_file
                        && let Ok(saved) = read_json::<Session>(path)
                    {
                        self.session = saved;
                    }
                    set_state(&self.state, |snapshot| {
                        snapshot.status = HostStatus::Ready;
                    });
                    return Err(error);
                }
            }
        };
        self.approval = approval.clone();
        let opened = Some((self.session.clone(), self.image_cap, approval));
        let mut pending_text = String::new();
        let result = run_prompt(
            &mut self.client,
            turn,
            &mut pending_text,
            &mut observed,
            opened,
            None,
        )
        .await;
        let flush = flush_agent_text(&mut observed, &mut pending_text);
        let last_session = observed.last_session.clone();
        let unfinished = observed.unfinished();
        let (host, _) = observed.finish();
        drop(host);
        if let Some(session) = last_session {
            self.session = session;
        }
        set_state(&self.state, |snapshot| {
            snapshot.session = Some(self.session.clone());
            snapshot.status = HostStatus::Ready;
        });
        let result = match (result, flush) {
            (result, Ok(())) => result,
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
        };
        if let Err(error) = &result
            && is_crash_error(error)
        {
            let message = format!("{error:#}");
            self.mark_dead(message.clone()).await;
            return Err(anyhow!("{HOST_CRASHED_AFTER_ACCEPT}: {message}"));
        }
        self.rehome_unfinished(unfinished).await;
        self.publish_state();
        result
    }

    async fn configure_turn(
        &mut self,
        turn: &Turn<'_>,
        observed: &mut ObservedHost<H>,
    ) -> Result<Resolution> {
        let approval = self
            .client
            .configure_mode(turn, &mut self.session, &Value::Null, &[])
            .await?;
        if !turn.read_only && !self.warning_emitted {
            observed.opencode_writable_warning()?;
            self.warning_emitted = true;
        }
        if approval.effective.is_provider_auto() || approval.reason.is_some() {
            observed.event(TranscriptEvent::tool_output(
                Some("approval".into()),
                Some(self.client.provider.command_name().into()),
                approval.notice_for_provider(true, self.client.provider.display_name()),
            ))?;
        }
        observed.approval(&approval)?;
        let effort = turn.options.effort.clone().or_else(|| {
            if self.session.changes_model(turn.options.model.as_deref()) {
                Some("default".into())
            } else {
                None
            }
        });
        let mut mode_updates = Vec::new();
        self.client
            .configure_opencode_selection(
                turn.options.model.as_deref(),
                effort.as_deref(),
                &mut self.session,
                &mut mode_updates,
            )
            .await?;
        ensure!(
            self.session.current_value("mode") == Some(approval.provider_setting.as_str()),
            "OpenCode changed its primary agent during model configuration"
        );
        if self.session.opencode_context.is_some()
            && !self.session.opencode_context_matches_current_model()
        {
            self.session.opencode_context = None;
        }
        save_session(turn, observed, &self.session)?;
        Ok(approval)
    }

    async fn rehome_unfinished(&mut self, unfinished: Vec<(String, ObservedTool)>) {
        if unfinished.is_empty() {
            return;
        }
        let Worker {
            session,
            view,
            sink,
            generation,
            anchor_turn,
            active,
            tools,
            next_ordinal,
            ..
        } = self;
        let turn = ensure_active_turn(session, view, active, next_ordinal, None);
        let turn_key = turn.key.clone();
        for (provider_id, tool) in unfinished {
            let item_key = tool_item_key(&session.session_id, &provider_id);
            let turn = active.as_mut().expect("active turn");
            turn.note_item(&item_key);
            let state = turn
                .tools
                .entry(item_key.clone())
                .or_insert_with(|| json!({}));
            if let Some(name) = &tool.name {
                state["title"] = json!(name);
            }
            if let Some(status) = &tool.status {
                state["status"] = json!(status);
            }
            let track = tools.entry(item_key.clone()).or_insert_with(|| ToolTrack {
                provider_id: provider_id.clone(),
                status: None,
                name: None,
            });
            track.status = tool.status.clone().or_else(|| track.status.clone());
            track.name = tool.name.clone().or_else(|| track.name.clone());
            let mut record = background_record(
                *generation,
                *anchor_turn,
                turn_key.clone(),
                item_key,
                BackgroundKind::Tool,
                BackgroundStatus::Continued,
            );
            record.name = tool.name.clone();
            record.state = tool.status.clone();
            record.body = crate::log_redaction::redact_secrets(&tool.body);
            let _ = sink.background(record);
        }
    }

    async fn run_pending(&mut self, prompt: PendingPrompt<Rq>) {
        let PendingPrompt { request, reply, .. } = prompt;
        let result = self.run_foreground_inner(request).await;
        let _ = reply.send(result);
    }

    async fn serve(&mut self) {
        loop {
            if self.dead {
                match self.cmd_rx.recv().await {
                    None => break,
                    Some(Command::Prompt { reply, .. }) => {
                        let _ = reply.send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
                    }
                    Some(Command::Steer { reply, .. }) => {
                        let _ = reply.send(SteerResult::Delivery(Delivery::NotSent));
                    }
                    Some(Command::StopBackground { reply }) => {
                        let _ = reply.send(());
                    }
                    Some(Command::Shutdown { reply }) => {
                        self.shutdown().await;
                        let _ = reply.send(());
                        break;
                    }
                }
                continue;
            }
            if let Some(msg) = self.client.deferred.pop_front() {
                let mut surface_error = None;
                {
                    let Worker {
                        client,
                        session,
                        view,
                        sink,
                        generation,
                        anchor_turn,
                        active,
                        tools,
                        dialogs,
                        pending_dialog,
                        pending_prompt,
                        steering_wait,
                        child_tools,
                        seen_messages,
                        seen_usage,
                        seen_turns,
                        seen_tools,
                        next_ordinal,
                        approval,
                        state,
                        ..
                    } = self;
                    let mut prev = 0usize;
                    match handle_drain_message(
                        client,
                        session,
                        view,
                        sink,
                        *generation,
                        *anchor_turn,
                        active,
                        tools,
                        dialogs,
                        child_tools,
                        seen_messages,
                        seen_usage,
                        seen_turns,
                        seen_tools,
                        next_ordinal,
                        steering_wait,
                        pending_prompt,
                        approval,
                        &mut prev,
                        state,
                        msg,
                    )
                    .await
                    {
                        Ok(()) => {
                            if let Err(error) = surface_next_dialog(
                                session,
                                sink,
                                *generation,
                                *anchor_turn,
                                dialogs,
                                pending_dialog,
                            ) {
                                surface_error = Some(format!("{error:#}"));
                            }
                        }
                        Err(error) => surface_error = Some(format!("{error:#}")),
                    }
                }
                if let Some(error) = surface_error {
                    self.mark_dead(error).await;
                }
                self.publish_state();
                continue;
            }
            if self.pending_prompt.is_some()
                && !self.background_active()
                && self.pending_dialog.is_none()
                && self.steering_wait.is_none()
            {
                let prompt = self.pending_prompt.take().expect("pending prompt");
                self.run_pending(prompt).await;
                self.publish_state();
                continue;
            }
            if self.active.is_none() && self.steering_wait.is_some() {
                let deadline = crate::workflow_steering::receipt_deadline(None);
                loop {
                    if self.steering_wait.is_none() || self.active.is_some() {
                        break;
                    }
                    let msg = if let Some(msg) = self.client.deferred.pop_front() {
                        msg
                    } else {
                        match tokio::time::timeout_at(deadline, self.client.read()).await {
                            Err(_) => {
                                self.settle_steering_wait_unconfirmed();
                                break;
                            }
                            Ok(Err(error)) => {
                                self.mark_dead(format!("{error:#}")).await;
                                break;
                            }
                            Ok(Ok(msg)) => msg,
                        }
                    };
                    let result = {
                        let Worker {
                            client,
                            session,
                            view,
                            sink,
                            generation,
                            anchor_turn,
                            active,
                            tools,
                            dialogs,
                            pending_dialog,
                            child_tools,
                            seen_messages,
                            seen_usage,
                            seen_turns,
                            seen_tools,
                            next_ordinal,
                            steering_wait,
                            pending_prompt,
                            approval,
                            state,
                            ..
                        } = self;
                        let mut prev = 0usize;
                        match handle_drain_message(
                            client,
                            session,
                            view,
                            sink,
                            *generation,
                            *anchor_turn,
                            active,
                            tools,
                            dialogs,
                            child_tools,
                            seen_messages,
                            seen_usage,
                            seen_turns,
                            seen_tools,
                            next_ordinal,
                            steering_wait,
                            pending_prompt,
                            approval,
                            &mut prev,
                            state,
                            msg,
                        )
                        .await
                        {
                            Ok(()) => surface_next_dialog(
                                session,
                                sink,
                                *generation,
                                *anchor_turn,
                                dialogs,
                                pending_dialog,
                            ),
                            Err(error) => Err(error),
                        }
                    };
                    if let Err(error) = result {
                        self.mark_dead(format!("{error:#}")).await;
                        break;
                    }
                }
                self.publish_state();
                continue;
            }
            let mut act = Act::<Rq>::None;
            let mut dirty: bool;
            {
                let Worker {
                    client,
                    session,
                    view,
                    sink,
                    generation,
                    anchor_turn,
                    active,
                    tools,
                    dialogs,
                    pending_dialog,
                    pending_prompt,
                    steering_wait,
                    child_tools,
                    seen_messages,
                    seen_usage,
                    seen_turns,
                    seen_tools,
                    next_ordinal,
                    approval,
                    state,
                    cmd_rx,
                    image_cap,
                    ..
                } = self;
                tokio::select! {
                    biased;
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            None => act = Act::Shutdown(None),
                            Some(Command::Shutdown { reply }) => act = Act::Shutdown(Some(reply)),
                            Some(Command::StopBackground { reply }) => act = Act::StopBackground(reply),
                            Some(Command::Prompt { request, ack, reply }) => {
                                let _ = ack.send(());
                                let prompt = PendingPrompt { request, reply };
                                if active.is_none()
                                    && steering_wait.is_none()
                                    && pending_dialog.is_none()
                                {
                                    act = Act::RunForeground(prompt);
                                } else if pending_prompt.is_some() {
                                    let _ = prompt.reply.send(Err(anyhow!(
                                        "another prompt is already queued behind background work"
                                    )));
                                } else {
                                    match self_start_steering(client, session, view, sink, *generation, *anchor_turn, active, *image_cap, steering_wait, prompt, state).await {
                                        Ok(()) => {}
                                        Err(SteerStart::Queued(prompt)) => *pending_prompt = Some(prompt),
                                        Err(SteerStart::Failed(error)) => {
                                            if is_crash_error(&error) {
                                                act = Act::MarkDead(format!("{error:#}"));
                                            }
                                        }
                                    }
                                }
                            }
                            Some(Command::Steer { steer, reply }) => {
                                match self_start_steering_steer(client, session, view, sink, *generation, *anchor_turn, active, *image_cap, steering_wait, steer, reply).await {
                                    Ok(()) => {}
                                    Err(error) => {
                                        if is_crash_error(&error) {
                                            act = Act::MarkDead(format!("{error:#}"));
                                        }
                                    }
                                }
                            }
                        }
                        dirty = true;
                    }
                    msg = client.read() => {
                        match msg {
                            Ok(msg) => {
                                let mut prev = 0usize;
                                match handle_drain_message(client, session, view, sink, *generation, *anchor_turn, active, tools, dialogs, child_tools, seen_messages, seen_usage, seen_turns, seen_tools, next_ordinal, steering_wait, pending_prompt, approval, &mut prev, state, msg).await {
                                    Ok(()) => {
                                        if let Err(error) = surface_next_dialog(session, sink, *generation, *anchor_turn, dialogs, pending_dialog) {
                                            act = Act::MarkDead(format!("{error:#}"));
                                        }
                                    }
                                    Err(error) => act = Act::MarkDead(format!("{error:#}")),
                                }
                            }
                            Err(error) => act = Act::MarkDead(format!("{error:#}")),
                        }
                        dirty = true;
                    }
                    answer = async { pending_dialog.as_mut().expect("pending dialog").2.as_mut().await }, if pending_dialog.is_some() => {
                        let (dialog, turn_key, _) = pending_dialog.take().expect("pending dialog");
                        match answer {
                            Ok(DialogAnswer::Reply(value)) => {
                                let status = if dialog.permission_denied(&value) || value["action"].as_str() == Some("decline") {
                                    BackgroundStatus::Cancelled
                                } else {
                                    BackgroundStatus::Completed
                                };
                                let mut record = background_record(*generation, *anchor_turn, turn_key.clone(), dialog_item_key(&session.session_id, &dialog), BackgroundKind::Dialog, status);
                                record.body = if status == BackgroundStatus::Cancelled {
                                    "Declined by user.".into()
                                } else {
                                    "Answered by user.".into()
                                };
                                let _ = sink.background(record);
                                let mut host = bg_host(view, sink, *generation, *anchor_turn, turn_key.clone(), dialog_item_key(&session.session_id, &dialog));
                                let mut outcome = Outcome::default();
                                if let Err(error) = client.reply_dialog(&dialog, value, &mut outcome, &mut host).await {
                                    act = Act::MarkDead(format!("{error:#}"));
                                }
                            }
                            Ok(DialogAnswer::Pause(_)) => {
                                let value = dialog_cancelled_reply(&dialog);
                                let mut record = background_record(*generation, *anchor_turn, turn_key.clone(), dialog_item_key(&session.session_id, &dialog), BackgroundKind::Dialog, BackgroundStatus::Cancelled);
                                record.body = "Cancelled.".into();
                                let _ = sink.background(record);
                                let mut host = bg_host(view, sink, *generation, *anchor_turn, turn_key.clone(), dialog_item_key(&session.session_id, &dialog));
                                let mut outcome = Outcome::default();
                                if let Err(error) = client.reply_dialog(&dialog, value, &mut outcome, &mut host).await {
                                    act = Act::MarkDead(format!("{error:#}"));
                                }
                            }
                            Err(_) => {
                                let mut record = background_record(*generation, *anchor_turn, turn_key.clone(), dialog_item_key(&session.session_id, &dialog), BackgroundKind::Dialog, BackgroundStatus::Interrupted);
                                record.body = "Dialog withdrawn.".into();
                                let _ = sink.background(record);
                            }
                        }
                        if let Err(error) = surface_next_dialog(session, sink, *generation, *anchor_turn, dialogs, pending_dialog) {
                            act = Act::MarkDead(format!("{error:#}"));
                        }
                        dirty = true;
                    }
                }
            }
            match act {
                Act::None => {}
                Act::RunForeground(prompt) => {
                    self.run_pending(prompt).await;
                    dirty = true;
                }
                Act::StopBackground(reply) => {
                    self.stop_background().await;
                    let _ = reply.send(());
                    dirty = true;
                }
                Act::Shutdown(reply) => {
                    self.shutdown().await;
                    if let Some(reply) = reply {
                        let _ = reply.send(());
                    }
                    break;
                }
                Act::MarkDead(error) => {
                    self.mark_dead(error).await;
                }
            }
            if dirty {
                self.publish_state();
            }
        }
    }
}

enum SteerStart<Rq> {
    Queued(PendingPrompt<Rq>),
    Failed(anyhow::Error),
}

enum SteeringOutcome {
    Started,
    Queued,
    Unsupported,
}

fn selection_changed(request: &impl ChatPromptRequest, view: &TurnView) -> bool {
    let requested = request.options();
    let active = &view.options;
    requested.model != active.model
        || requested.effort != active.effort
        || requested.opencode_agent != active.opencode_agent
        || requested.approval_policy != active.approval_policy
        || requested.codex_sandbox != active.codex_sandbox
        || requested.codex_service_tier != active.codex_service_tier
}

/// Pre-flight checks that do not consume the caller's prompt/reply.
/// Returns `Queued` when steering cannot be attempted right now.
fn steering_precheck<W, Rd>(
    client: &Connection<W, Rd>,
    active: &Option<ActiveTurn>,
    image_cap: bool,
    steering_wait: &Option<SteeringWait<impl ChatPromptRequest>>,
    images: &[HarnessImageAttachment],
) -> SteeringOutcome
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
{
    if !client.steering || active.is_none() || steering_wait.is_some() {
        return SteeringOutcome::Queued;
    }
    if !images.is_empty() && !image_cap {
        return SteeringOutcome::Unsupported;
    }
    SteeringOutcome::Started
}

#[allow(clippy::too_many_arguments)]
async fn self_start_steering<W, Rd, S, Rq>(
    client: &mut Connection<W, Rd>,
    session: &Session,
    view: &TurnView,
    _sink: &mut S,
    _generation: u64,
    _anchor_turn: u64,
    active: &Option<ActiveTurn>,
    image_cap: bool,
    steering_wait: &mut Option<SteeringWait<Rq>>,
    prompt: PendingPrompt<Rq>,
    state: &Arc<Mutex<HostSnapshot>>,
) -> Result<(), SteerStart<Rq>>
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
{
    let _ = state;
    if !prompt.request.background_steer_eligible() || selection_changed(&prompt.request, view) {
        return Err(SteerStart::Queued(prompt));
    }
    let text = prompt.request.prompt().to_owned();
    let images = prompt.request.images().to_vec();
    match steering_precheck(client, active, image_cap, steering_wait, &images) {
        SteeringOutcome::Queued | SteeringOutcome::Unsupported => Err(SteerStart::Queued(prompt)),
        SteeringOutcome::Started => {
            let Ok(blocks) = prompt_blocks(&text, &images) else {
                let _ = prompt
                    .reply
                    .send(Err(anyhow!("OpenCode steering input unavailable")));
                return Ok(());
            };
            let image_count = images.len();
            match client
                .start(
                    "_session/steering",
                    json!({"sessionId":session.session_id,"prompt":blocks}),
                )
                .await
            {
                Ok(rpc_id) => {
                    *steering_wait = Some(SteeringWait {
                        rpc_id,
                        prompt_request: Some(prompt),
                        steer_reply: None,
                        text,
                        images: image_count,
                    });
                    Ok(())
                }
                Err(error) => {
                    let _ = prompt
                        .reply
                        .send(Err(anyhow!("{HOST_CRASHED_AFTER_ACCEPT}: {error:#}")));
                    Err(SteerStart::Failed(error))
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn self_start_steering_steer<W, Rd, S, Rq>(
    client: &mut Connection<W, Rd>,
    session: &Session,
    _view: &TurnView,
    _sink: &mut S,
    _generation: u64,
    _anchor_turn: u64,
    active: &Option<ActiveTurn>,
    image_cap: bool,
    steering_wait: &mut Option<SteeringWait<Rq>>,
    steer: Steer,
    reply: tokio::sync::oneshot::Sender<SteerResult>,
) -> Result<(), anyhow::Error>
where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
{
    let text = steer.prompt.clone();
    let images = steer.images.clone();
    match steering_precheck(client, active, image_cap, steering_wait, &images) {
        SteeringOutcome::Queued => {
            let _ = reply.send(SteerResult::Delivery(Delivery::Queued));
            Ok(())
        }
        SteeringOutcome::Unsupported => {
            let _ = reply.send(SteerResult::Delivery(Delivery::NotSent));
            Ok(())
        }
        SteeringOutcome::Started => {
            let Ok(blocks) = prompt_blocks(&text, &images) else {
                let _ = reply.send(SteerResult::Delivery(Delivery::NotSent));
                return Ok(());
            };
            let image_count = images.len();
            let rpc_id = match client
                .start(
                    "_session/steering",
                    json!({"sessionId":session.session_id,"prompt":blocks}),
                )
                .await
            {
                Ok(rpc_id) => rpc_id,
                Err(error) => {
                    let _ = reply.send(SteerResult::Delivery(Delivery::Unconfirmed));
                    return Err(error);
                }
            };
            *steering_wait = Some(SteeringWait {
                rpc_id,
                prompt_request: None,
                steer_reply: Some(reply),
                text,
                images: image_count,
            });
            Ok(())
        }
    }
}

/// Run the worker loop over an already-spawned connection with an opened
/// session. Used by [`spawn_chat_host`] and by ACP unit tests with duplex
/// wires.
#[allow(clippy::too_many_arguments)]
pub(super) async fn serve_chat_host<W, Rd, H, S, Rq, F>(
    mut client: Connection<W, Rd>,
    opened: (Session, bool, Resolution),
    sink: S,
    first: Option<(
        Rq,
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Sender<Result<Outcome>>,
    )>,
    factory: F,
    cmd_rx: mpsc::UnboundedReceiver<Command<Rq>>,
    state: Arc<Mutex<HostSnapshot>>,
    generation: u64,
    posture: LaunchPosture,
    seen: SeenBackground,
) where
    W: tokio::io::AsyncWrite + Unpin,
    Rd: tokio::io::AsyncRead + Unpin,
    H: Host + Send,
    S: ChatHostSink,
    Rq: ChatPromptRequest,
    F: FnMut(&Rq) -> (H, S),
{
    let (session, image_cap, approval) = opened;
    client.defer_background = true;
    let steering = client.steering;
    set_state(&state, |snapshot| {
        snapshot.status = HostStatus::Ready;
        snapshot.session = Some(session.clone());
        snapshot.steering = steering;
    });
    let view = match &first {
        Some((request, _, _)) => TurnView::from_request(request),
        None => TurnView {
            cwd: session.cwd.clone(),
            repo_temp_root: None,
            environment: ProjectCommandEnvironment::default(),
            options: HarnessOptions::default(),
            read_only: false,
            plan: false,
            approval: approval.clone(),
            session_file: None,
            role: None,
            provider: Provider::OpenCode,
        },
    };
    let warning_emitted = match &first {
        // The first turn was already configured during `client.open`, which
        // emitted the writable warning only when that turn was writable.
        Some((request, _, _)) => request.opencode_warning_emitted() || !request.read_only(),
        None => false,
    };
    let mut worker = Worker::<W, Rd, H, S, Rq, F> {
        client,
        session,
        image_cap,
        approval,
        factory,
        sink,
        state,
        generation,
        posture,
        view,
        anchor_turn: 0,
        cmd_rx,
        tools: BTreeMap::new(),
        active: None,
        next_ordinal: seen.provider_turns + 1,
        dialogs: VecDeque::new(),
        pending_dialog: None,
        pending_prompt: None,
        steering_wait: None,
        child_tools: BTreeMap::new(),
        seen_messages: seen.messages,
        seen_usage: seen.usage_items,
        seen_turns: seen.turn_keys,
        seen_tools: seen.terminal_tools,
        dead: false,
        dead_error: None,
        warning_emitted,
        skip_next_configure: false,
        last_published: (false, 0, false, None, Vec::new()),
        _host: std::marker::PhantomData,
    };
    if let Some((request, ack, reply)) = first {
        worker.skip_next_configure = true;
        let _ = ack.send(());
        let result = worker.run_foreground_inner(request).await;
        let _ = reply.send(result);
        worker.publish_state();
    }
    worker.serve().await;
    set_state(&worker.state, |snapshot| {
        if snapshot.status != HostStatus::Failed {
            snapshot.status = HostStatus::Stopped;
        }
        snapshot.background_active = false;
        snapshot.pending_dialog = false;
    });
}

/// Spawn the persistent host worker thread, spawn the provider process,
/// and open (or resume) the saved session once. The first prompt runs
/// immediately after opening; later prompts arrive via the handle.
pub(crate) fn spawn_chat_host<H, S, Rq, F>(
    mut factory: F,
    first: Rq,
    posture: LaunchPosture,
    generation: u64,
    seen: SeenBackground,
) -> (
    ChatHostHandle<Rq>,
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Receiver<Result<Outcome>>,
)
where
    H: Host + Send + 'static,
    S: ChatHostSink + 'static,
    Rq: ChatPromptRequest,
    F: FnMut(&Rq) -> (H, S) + Send + 'static,
{
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(HostSnapshot {
        status: HostStatus::Starting,
        posture: Some(posture.clone()),
        ..HostSnapshot::default()
    }));
    let handle = ChatHostHandle {
        cmd: cmd_tx,
        state: state.clone(),
        generation,
        posture: posture.clone(),
    };
    let (ack, ack_rx) = tokio::sync::oneshot::channel();
    let (reply, reply_rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                set_state(&state, |snapshot| {
                    snapshot.status = HostStatus::Failed;
                    snapshot.failed = Some(format!("{error:#}"));
                });
                drop(ack);
                let _ = reply.send(Err(anyhow!(error).context("OpenCode chat host runtime")));
                drain_dead_commands(cmd_rx);
                return;
            }
        };
        runtime.block_on(async move {
            let (mut host, sink) = factory(&first);
            let view = TurnView::from_request(&first);
            let open_turn = view.turn(
                first.prompt(),
                &[],
                first.resume(),
                first.cancellation(),
                None,
            );
            let startup = async {
                let mut client =
                    Connection::<ChildStdin, ChildStdout>::spawn(&open_turn, &mut host).await?;
                let opened = client.open(&open_turn, &mut host).await?;
                Ok::<_, anyhow::Error>((client, opened))
            }
            .await;
            match startup {
                Ok((client, opened)) => {
                    drop(host);
                    serve_chat_host::<ChildStdin, ChildStdout, H, S, Rq, F>(
                        client,
                        opened,
                        sink,
                        Some((first, ack, reply)),
                        factory,
                        cmd_rx,
                        state,
                        generation,
                        posture,
                        seen,
                    )
                    .await;
                }
                Err(error) => {
                    set_state(&state, |snapshot| {
                        snapshot.status = HostStatus::Failed;
                        snapshot.failed = Some(format!("{error:#}"));
                    });
                    let mut sink = sink;
                    let _ = sink.state(HostSnapshotView {
                        active: false,
                        tools: 0,
                        labels: Vec::new(),
                        pending_dialog: false,
                        failed: Some(format!("{error:#}")),
                        session: None,
                    });
                    drop(ack);
                    let _ = reply.send(Err(error));
                    drain_dead_commands_async(cmd_rx).await;
                }
            }
        });
    });
    (handle, ack_rx, reply_rx)
}

async fn drain_dead_commands_async<Rq>(mut cmd_rx: mpsc::UnboundedReceiver<Command<Rq>>) {
    loop {
        match cmd_rx.recv().await {
            None => break,
            Some(Command::Prompt { reply, .. }) => {
                let _ = reply.send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
            }
            Some(Command::Steer { reply, .. }) => {
                let _ = reply.send(SteerResult::Delivery(Delivery::NotSent));
            }
            Some(Command::StopBackground { reply }) => {
                let _ = reply.send(());
            }
            Some(Command::Shutdown { reply }) => {
                let _ = reply.send(());
                break;
            }
        }
    }
}

fn drain_dead_commands<Rq>(mut cmd_rx: mpsc::UnboundedReceiver<Command<Rq>>) {
    loop {
        match cmd_rx.blocking_recv() {
            None => break,
            Some(Command::Prompt { reply, .. }) => {
                let _ = reply.send(Err(anyhow!(HOST_CRASHED_BEFORE_DISPATCH)));
            }
            Some(Command::Steer { reply, .. }) => {
                let _ = reply.send(SteerResult::Delivery(Delivery::NotSent));
            }
            Some(Command::StopBackground { reply }) => {
                let _ = reply.send(());
            }
            Some(Command::Shutdown { reply }) => {
                let _ = reply.send(());
                break;
            }
        }
    }
}
