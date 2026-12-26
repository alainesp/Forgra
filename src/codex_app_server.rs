pub(crate) mod effort;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::Utf8PathBuf;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use crate::bounded_process::{AsyncProcessTree, ProcessTermination, configure_async_process_group};
use crate::codex_semantic::{codex_item_is_agent_or_plan_output, codex_notification_item};
use crate::commands::{background_harness_command, resolve_command};
use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
use crate::project_environment::ProjectCommandEnvironment;
use crate::workflows::types::HarnessKind;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const CODEX_APP_SERVER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP: usize = 4 * 1024;
const CODEX_APP_SERVER_TRUNCATION_MARKER_RESERVE: usize = 512;

#[derive(Debug, Clone)]
pub struct CodexCommandInvocation {
    pub executable: PathBuf,
    pub prefix_args: Vec<OsString>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexInitializeInfo {
    pub user_agent: String,
    pub codex_home: Option<Utf8PathBuf>,
    pub platform_family: Option<String>,
    pub platform_os: Option<String>,
}

impl CodexInitializeInfo {
    fn from_result(result: &Value) -> Self {
        let field = |key: &str| result.get(key).and_then(Value::as_str);
        Self {
            user_agent: field("userAgent").unwrap_or_default().to_owned(),
            codex_home: field("codexHome").map(Utf8PathBuf::from),
            platform_family: field("platformFamily").map(str::to_owned),
            platform_os: field("platformOs").map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone)]
pub enum CodexAppServerMessage {
    Response {
        id: Value,
        result: Option<Value>,
        error: Option<Value>,
        raw: String,
    },
    Notification {
        method: String,
        params: Value,
        raw: String,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
        raw: String,
    },
    Invalid {
        raw: String,
    },
}

impl CodexAppServerMessage {
    pub fn parse_raw_json_rpc(raw: String) -> Self {
        let Ok(Value::Object(mut object)) = serde_json::from_str(&raw) else {
            return Self::Invalid { raw };
        };
        match (object.remove("id"), object.remove("method")) {
            (Some(id), Some(Value::String(method))) => Self::Request {
                id,
                method,
                params: object.remove("params").unwrap_or(Value::Null),
                raw,
            },
            (Some(id), _) => Self::Response {
                id,
                result: object.remove("result"),
                error: object.remove("error"),
                raw,
            },
            (None, Some(Value::String(method)))
                if method.starts_with("item/autoApprovalReview/") =>
            {
                let mut params = object.remove("params").unwrap_or(Value::Null);
                crate::codex_semantic::redact_review(&mut params);
                let raw = serde_json::json!({"method":method,"params":params}).to_string();
                Self::Notification {
                    method,
                    params,
                    raw,
                }
            }
            (None, Some(Value::String(method))) => Self::Notification {
                method,
                params: object.remove("params").unwrap_or(Value::Null),
                raw,
            },
            _ => Self::Invalid { raw },
        }
    }

    pub fn raw(&self) -> &str {
        match self {
            Self::Response { raw, .. }
            | Self::Notification { raw, .. }
            | Self::Request { raw, .. }
            | Self::Invalid { raw } => raw,
        }
    }

    pub fn matches_response_id(&self, expected_id: u64) -> bool {
        matches!(
            self,
            Self::Response { id, .. } if id.as_u64() == Some(expected_id)
        )
    }

    fn raw_len(&self) -> usize {
        codex_app_server_jsonl_message_len(self.raw())
    }

    fn completed_generation(&self) -> bool {
        let Self::Notification { method, params, .. } = self else {
            return false;
        };
        let completed = |item: &Value| {
            item["type"] == "imageGeneration"
                && item["status"] == "completed"
                && item["failure"].is_null()
        };
        match method.as_str() {
            "item/completed" => codex_notification_item(params).is_some_and(completed),
            "turn/completed" => params["turn"]["items"]
                .as_array()
                .is_some_and(|items| items.iter().any(completed)),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexAppServerStderrTail {
    text: String,
    dropped_bytes: usize,
    cap: usize,
}

impl Default for CodexAppServerStderrTail {
    fn default() -> Self {
        Self {
            text: String::new(),
            dropped_bytes: 0,
            cap: HARNESS_OUTPUT_TAIL_CAP,
        }
    }
}

impl CodexAppServerStderrTail {
    fn new(text: String, dropped_bytes: usize, cap: usize) -> Self {
        Self {
            text,
            dropped_bytes,
            cap,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.dropped_bytes == 0
    }

    pub(crate) fn to_log_text(&self) -> String {
        codex_app_server_diagnostic_text(
            "Codex app-server stderr",
            &self.text,
            self.dropped_bytes,
            self.cap,
        )
    }

    fn to_fatal_error_text(&self) -> String {
        let cap = self.cap.min(CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP);
        let (tail, dropped) = bounded_utf8_tail(&self.text, cap);
        codex_app_server_diagnostic_text(
            "Codex app-server stderr",
            tail,
            self.dropped_bytes.saturating_add(dropped),
            cap,
        )
    }
}

#[derive(Debug)]
struct CodexAppServerStderrBuffer {
    text: String,
    dropped_bytes: usize,
    cap: usize,
}

impl Default for CodexAppServerStderrBuffer {
    fn default() -> Self {
        Self {
            text: String::new(),
            dropped_bytes: 0,
            cap: HARNESS_OUTPUT_TAIL_CAP,
        }
    }
}

impl CodexAppServerStderrBuffer {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        let retained_cap = codex_app_server_retained_tail_cap(
            self.cap,
            self.dropped_bytes > 0 || self.text.len() > self.cap,
        );
        let (_, dropped) = bounded_utf8_tail(&self.text, retained_cap);
        if dropped > 0 {
            self.dropped_bytes = self.dropped_bytes.saturating_add(dropped);
            self.text.drain(..dropped);
        }
    }

    fn take(&mut self) -> CodexAppServerStderrTail {
        let text = std::mem::take(&mut self.text);
        let dropped_bytes = std::mem::take(&mut self.dropped_bytes);
        CodexAppServerStderrTail::new(text, dropped_bytes, self.cap)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CodexAppServerDroppedMessageStats {
    messages: usize,
    bytes: usize,
    oversized_messages: usize,
}

impl CodexAppServerDroppedMessageStats {
    fn record(&mut self, bytes: usize, oversized: bool) {
        self.messages = self.messages.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if oversized {
            self.oversized_messages = self.oversized_messages.saturating_add(1);
        }
    }

    fn is_empty(&self) -> bool {
        self.messages == 0
    }

    fn marker_line(&self, label: &str, cap: usize) -> Option<String> {
        (!self.is_empty()).then(|| {
            format!(
                "Codex app-server {label} truncated/dropped {} bytes across {} messages ({} oversized); showing last {cap} bytes",
                self.bytes, self.messages, self.oversized_messages
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexAppServerRawJsonlTail {
    lines: VecDeque<String>,
    retained_bytes: usize,
    dropped: CodexAppServerDroppedMessageStats,
    cap: usize,
}

impl Default for CodexAppServerRawJsonlTail {
    fn default() -> Self {
        Self {
            lines: VecDeque::new(),
            retained_bytes: 0,
            dropped: CodexAppServerDroppedMessageStats::default(),
            cap: HARNESS_OUTPUT_TAIL_CAP,
        }
    }
}

impl CodexAppServerRawJsonlTail {
    fn push(&mut self, raw: String) {
        let raw_len = codex_app_server_jsonl_message_len(&raw);
        if raw_len > self.cap {
            self.dropped.record(raw_len, true);
        } else {
            self.retained_bytes += raw_len;
            self.lines.push_back(raw);
        }
        let target_cap = codex_app_server_retained_tail_cap(
            self.cap,
            self.retained_bytes > self.cap || !self.dropped.is_empty(),
        );
        while self.retained_bytes > target_cap {
            let removed = self.lines.pop_front().expect("retained raw JSONL line");
            let removed_len = codex_app_server_jsonl_message_len(&removed);
            self.retained_bytes -= removed_len;
            self.dropped.record(removed_len, false);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.dropped.is_empty()
    }

    pub(crate) fn into_lines(self) -> Vec<String> {
        self.lines.into()
    }

    pub(crate) fn truncation_marker_line(&self) -> Option<String> {
        self.dropped.marker_line("raw JSONL", self.cap)
    }
}

#[derive(Debug, Clone)]
pub struct CodexAppServerInterleavedMessages {
    messages: Vec<CodexAppServerMessage>,
    heartbeat: bool,
    retained_bytes: usize,
    image_bytes: usize,
    dropped: CodexAppServerDroppedMessageStats,
    cap: usize,
}

impl Default for CodexAppServerInterleavedMessages {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            heartbeat: false,
            retained_bytes: 0,
            image_bytes: 0,
            dropped: CodexAppServerDroppedMessageStats::default(),
            cap: HARNESS_OUTPUT_TAIL_CAP,
        }
    }
}

impl CodexAppServerInterleavedMessages {
    fn push(&mut self, message: CodexAppServerMessage) -> Result<(), Box<CodexAppServerMessage>> {
        let raw_len = message.raw_len();
        // turn/start cannot yield before acknowledgement. Keep completed
        // generations in arrival order without displacing the text tail.
        if !self.heartbeat && message.completed_generation() {
            let total = self.image_bytes.saturating_add(raw_len);
            if total > crate::tui::image_history::MAX_STREAM_BYTES {
                return Err(Box::new(message));
            }
            self.image_bytes = total;
            self.messages.push(message);
            return Ok(());
        }
        let oversized = raw_len > self.cap && !codex_app_server_message_is_control(&message);
        let total = self.retained_bytes + if oversized { 0 } else { raw_len };
        let target_cap = codex_app_server_retained_tail_cap(
            self.cap,
            self.retained_bytes + raw_len > self.cap || !self.dropped.is_empty(),
        );
        // With itemsView=notLoaded, even one missing delta can turn a suffix
        // into the final artifact. Hand the batch back intact before eviction.
        if (oversized && must_replay(&message, self.heartbeat))
            || (total > target_cap && self.would_drop_output(&message, total - target_cap))
        {
            return Err(Box::new(message));
        }
        if oversized {
            self.dropped.record(raw_len, true);
        } else {
            self.retained_bytes = total;
            self.messages.push(message);
        }
        if self.retained_bytes > target_cap {
            self.messages.retain(|message| {
                if self.retained_bytes <= target_cap
                    || codex_app_server_message_is_control(message)
                    || (!self.heartbeat && message.completed_generation())
                {
                    return true;
                }
                self.retained_bytes -= message.raw_len();
                self.dropped.record(message.raw_len(), false);
                false
            });
        }
        Ok(())
    }

    fn would_drop_output(&self, next: &CodexAppServerMessage, mut excess: usize) -> bool {
        for event in self.messages.iter().chain([next]) {
            if codex_app_server_message_is_control(event)
                || (!self.heartbeat && event.completed_generation())
            {
                continue;
            }
            if must_replay(event, self.heartbeat) {
                return true;
            }
            if event.raw_len() >= excess {
                break;
            }
            excess -= event.raw_len();
        }
        false
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.dropped.is_empty()
    }

    #[cfg(test)]
    pub fn messages(&self) -> &[CodexAppServerMessage] {
        &self.messages
    }

    pub(crate) fn has_recoverable_request(&self) -> bool {
        self.messages
            .iter()
            .any(codex_app_server_message_is_recoverable_request)
    }

    pub(crate) fn into_replay_messages(mut self) -> Vec<CodexAppServerMessage> {
        // Replay stops at turn completion or a pending question. Report any
        // truncation first and keep all retained events in arrival order.
        if let Some(raw) = self.truncation_marker_line() {
            self.messages
                .insert(0, CodexAppServerMessage::Invalid { raw });
        }
        self.messages
    }

    fn truncation_marker_line(&self) -> Option<String> {
        self.dropped.marker_line("interleaved JSON-RPC", self.cap)
    }
}

#[derive(Debug, Clone)]
pub struct CodexAppServerResponseWithInterleaved {
    pub result: Value,
    pub interleaved: CodexAppServerInterleavedMessages,
    pub(crate) live: Option<LiveThreadReadMessage>,
}

#[derive(Debug, Clone)]
pub(crate) struct LiveThreadReadMessage {
    pub message: CodexAppServerMessage,
    pub received_at: std::time::Instant,
    pub pending_read: PendingThreadRead,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingThreadRead {
    id: u64,
    deadline: tokio::time::Instant,
}

#[derive(Debug)]
pub(crate) struct CodexAppServerMethodTimeout {
    method: String,
}

impl CodexAppServerMethodTimeout {
    fn new(method: &str) -> Self {
        Self {
            method: method.to_owned(),
        }
    }
}

impl std::fmt::Display for CodexAppServerMethodTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex app-server method {} timed out", self.method)
    }
}

impl std::error::Error for CodexAppServerMethodTimeout {}

#[derive(Debug, thiserror::Error)]
#[error("Codex app-server method {method} failed: {message}")]
pub(crate) struct CodexAppServerMethodRejected {
    method: String,
    message: String,
    pub(crate) thread_unavailable: bool,
}

fn unavailable_thread_error(error: &Value) -> bool {
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return false;
    };
    let message = message.trim().to_ascii_lowercase();
    message == "expired"
        || [
            "thread not found",
            "thread expired",
            "thread unavailable",
            "unknown thread",
            "no rollout found",
        ]
        .iter()
        .any(|prefix| message.starts_with(prefix))
}

#[derive(Debug)]
pub struct CodexAppServerInterleavedError {
    method: String,
    message: String,
    interleaved: CodexAppServerInterleavedMessages,
    timed_out: bool,
}

impl CodexAppServerInterleavedError {
    fn failed(
        method: &str,
        message: impl Into<String>,
        interleaved: CodexAppServerInterleavedMessages,
    ) -> Self {
        Self {
            method: method.to_owned(),
            message: codex_app_server_bounded_fatal_text(
                "Codex app-server interleaved error",
                &message.into(),
            ),
            interleaved,
            timed_out: false,
        }
    }

    fn timed_out(method: &str, interleaved: CodexAppServerInterleavedMessages) -> Self {
        Self {
            method: method.to_owned(),
            message: "timed out".to_owned(),
            interleaved,
            timed_out: true,
        }
    }

    #[cfg(test)]
    pub fn interleaved(&self) -> &[CodexAppServerMessage] {
        self.interleaved.messages()
    }

    pub(crate) fn replay_interleaved(&self) -> Vec<CodexAppServerMessage> {
        self.interleaved.clone().into_replay_messages()
    }

    pub fn timed_out_request(&self) -> bool {
        self.timed_out
    }

    pub(crate) fn timed_out_thread_read_with_recoverable_request(&self) -> bool {
        self.timed_out && self.method == "thread/read" && self.interleaved.has_recoverable_request()
    }
}

impl std::fmt::Display for CodexAppServerInterleavedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.timed_out {
            write!(f, "Codex app-server method {} timed out", self.method)
        } else {
            write!(
                f,
                "Codex app-server method {} failed: {}",
                self.method, self.message
            )
        }
    }
}

impl std::error::Error for CodexAppServerInterleavedError {}

pub(crate) fn codex_app_server_message_is_recoverable_request(
    message: &CodexAppServerMessage,
) -> bool {
    matches!(
        message,
        CodexAppServerMessage::Request { method, .. }
            if codex_app_server_recoverable_request_method(method)
    )
}

fn codex_app_server_recoverable_request_method(method: &str) -> bool {
    matches!(
        method,
        "item/tool/requestUserInput"
            | "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
            | "mcpServer/elicitation/request"
    )
}

fn codex_app_server_message_is_control(message: &CodexAppServerMessage) -> bool {
    match message {
        CodexAppServerMessage::Request { .. } => true,
        CodexAppServerMessage::Notification { method, params, .. } => {
            method == "turn/completed"
                || method.starts_with("item/autoApprovalReview/")
                || (matches!(method.as_str(), "item/started" | "item/completed")
                    && codex_notification_item(params)
                        .is_some_and(crate::codex_semantic::async_message))
        }
        CodexAppServerMessage::Response { .. } | CodexAppServerMessage::Invalid { .. } => false,
    }
}

fn must_replay(message: &CodexAppServerMessage, heartbeat: bool) -> bool {
    let CodexAppServerMessage::Notification { method, params, .. } = message else {
        return false;
    };
    // Only thread/read can yield and resume. Leave scope, lifecycle and
    // snapshot checks to the turn handler while replaying in arrival order.
    if heartbeat {
        return method.starts_with("item/")
            || matches!(
                method.as_str(),
                "rawResponseItem/completed"
                    | "command/exec/outputDelta"
                    | "process/outputDelta"
                    | "turn/plan/updated"
                    | "turn/diff/updated"
            );
    }
    match method.as_str() {
        "item/plan/delta" | "item/agentMessage/delta" => params["delta"].is_string(),
        "item/completed" => codex_notification_item(params).is_some_and(|item| {
            codex_item_is_agent_or_plan_output(item) && item["text"].is_string()
        }),
        _ => false,
    }
}

pub(crate) struct CodexAppServerClient {
    child: Child,
    process_tree: AsyncProcessTree,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    pending_messages: VecDeque<CodexAppServerMessage>,
    abandoned_heartbeat: Option<u64>,
    stderr_task: Option<JoinHandle<Result<()>>>,
    stderr_buffer: Arc<Mutex<CodexAppServerStderrBuffer>>,
    next_id: u64,
    raw_jsonl: CodexAppServerRawJsonlTail,
}

impl CodexAppServerClient {
    pub(crate) async fn spawn_in_with_environment(
        cwd: &Path,
        environment: &ProjectCommandEnvironment,
    ) -> Result<Self> {
        Self::spawn_with_cwd_and_environment(Some(cwd), environment).await
    }

    async fn spawn_with_cwd_and_environment(
        cwd: Option<&Path>,
        environment: &ProjectCommandEnvironment,
    ) -> Result<Self> {
        Self::spawn_command_with_cwd_and_environment(codex_app_server_command()?, cwd, environment)
            .await
    }

    async fn spawn_command_with_cwd_and_environment(
        mut command: Command,
        cwd: Option<&Path>,
        environment: &ProjectCommandEnvironment,
    ) -> Result<Self> {
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        environment.apply_to_tokio_command(&mut command);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        command.kill_on_drop(true);
        configure_async_process_group(&mut command, ProcessTermination::ProcessTree);
        let mut child = command
            .spawn()
            .context("spawning codex app-server --stdio")?;
        let process_tree = AsyncProcessTree::attach(
            &child,
            "codex app-server --stdio",
            ProcessTermination::ProcessTree,
        );
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("codex app-server stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("codex app-server stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("codex app-server stderr unavailable"))?;
        let stderr_buffer = Arc::new(Mutex::new(CodexAppServerStderrBuffer::default()));
        let stderr_task = tokio::spawn(drain_stderr(stderr, stderr_buffer.clone()));

        Ok(Self {
            child,
            process_tree,
            stdin,
            lines: BufReader::new(stdout).lines(),
            pending_messages: VecDeque::new(),
            abandoned_heartbeat: None,
            stderr_task: Some(stderr_task),
            stderr_buffer,
            next_id: 1,
            raw_jsonl: CodexAppServerRawJsonlTail::default(),
        })
    }

    pub(crate) async fn initialize(&mut self) -> Result<CodexInitializeInfo> {
        let result = self
            .request(
                "initialize",
                Some(json!({
                    "clientInfo": {
                        "name": "forgra",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": {
                        "experimentalApi": true,
                        "requestAttestation": false
                    }
                })),
                INITIALIZE_TIMEOUT,
            )
            .await
            .context("initializing codex app-server")?;
        self.notify("initialized").await?;
        Ok(CodexInitializeInfo::from_result(&result))
    }

    pub(crate) fn process_id(&self) -> Option<u32> {
        self.child.id()
    }

    pub(crate) async fn read_account(
        &mut self,
        refresh_token: bool,
        timeout: Duration,
    ) -> Result<Value> {
        self.request(
            "account/read",
            Some(json!({ "refreshToken": refresh_token })),
            timeout,
        )
        .await
    }

    pub(crate) async fn read_rate_limits(&mut self, timeout: Duration) -> Result<Value> {
        self.request("account/rateLimits/read", None, timeout).await
    }

    pub(crate) async fn consume_reset_credit(
        &mut self,
        credit_id: &str,
        idempotency_key: uuid::Uuid,
        timeout: Duration,
    ) -> Result<Value> {
        self.request(
            "account/rateLimitResetCredit/consume",
            Some(json!({"creditId": credit_id, "idempotencyKey": idempotency_key})),
            timeout,
        )
        .await
    }

    pub(crate) async fn list_models(
        &mut self,
        include_hidden: bool,
        limit: Option<u64>,
        cursor: Option<&str>,
        timeout: Duration,
    ) -> Result<Value> {
        let mut params = serde_json::Map::new();
        params.insert("includeHidden".to_owned(), Value::Bool(include_hidden));
        if let Some(limit) = limit {
            params.insert("limit".to_owned(), Value::from(limit));
        }
        if let Some(cursor) = cursor {
            params.insert("cursor".to_owned(), Value::String(cursor.to_owned()));
        }
        self.request("model/list", Some(Value::Object(params)), timeout)
            .await
    }

    pub(crate) async fn thread_start(&mut self, params: Value, timeout: Duration) -> Result<Value> {
        self.request("thread/start", Some(params), timeout).await
    }

    pub(crate) async fn thread_resume(
        &mut self,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.request("thread/resume", Some(params), timeout).await
    }

    pub(crate) async fn thread_read(
        &mut self,
        thread_id: &str,
        timeout: Duration,
        pending: Option<PendingThreadRead>,
        yield_on: fn(&CodexAppServerMessage) -> bool,
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        if let Some(read) = pending {
            self.abandoned_heartbeat = None;
            return self
                .wait_for_response(
                    "thread/read",
                    read.id,
                    read.deadline,
                    CodexAppServerRequestWaitMode::Interleaved(yield_on),
                )
                .await;
        }
        self.request_with_interleaved(
            "thread/read",
            Some(json!({ "threadId": thread_id })),
            timeout,
            yield_on,
        )
        .await
    }

    pub(crate) async fn thread_unsubscribe(
        &mut self,
        thread_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.request(
            "thread/unsubscribe",
            Some(json!({ "threadId": thread_id })),
            timeout,
        )
        .await
    }

    pub(crate) async fn compact_start(
        &mut self,
        thread_id: String,
        timeout: Duration,
    ) -> Result<Value> {
        const METHOD: &str = "thread/compact/start";
        let deadline = tokio::time::Instant::now() + timeout;
        let response = self
            .request_with_interleaved(
                METHOD,
                Some(serde_json::json!({"threadId":thread_id})),
                timeout,
                |_| false,
            )
            .await?;
        // The acknowledgement carries no turn ID. Replay even notifications
        // received before the acknowledgement through the ordinary turn reader.
        self.pending_messages
            .extend(response.interleaved.into_replay_messages());
        let mut buffered = VecDeque::new();
        loop {
            let message = self.read_message_before_deadline(METHOD, deadline).await?;
            let turn = match &message {
                CodexAppServerMessage::Notification { method, params, .. }
                    if matches!(method.as_str(), "turn/started" | "turn/completed")
                        && params["threadId"] == thread_id
                        && params["turn"]["id"].is_string() =>
                {
                    Some(params.clone())
                }
                _ => None,
            };
            buffered.push_back(message);
            if let Some(turn) = turn {
                buffered.append(&mut self.pending_messages);
                self.pending_messages = buffered;
                return Ok(turn);
            }
            anyhow::ensure!(buffered.len() < 256, "Missing compaction turn ID");
        }
    }

    pub(crate) async fn turn_start(&mut self, params: Value, timeout: Duration) -> Result<Value> {
        // A server can emit requests and even completion before acknowledging
        // turn/start. Replay them on the next read, after the caller has the ID.
        let start = self
            .request_with_interleaved("turn/start", Some(params), timeout, |_| false)
            .await?;
        self.pending_messages
            .extend(start.interleaved.into_replay_messages());
        Ok(start.result)
    }

    pub(crate) async fn turn_interrupt(
        &mut self,
        thread_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.request(
            "turn/interrupt",
            Some(json!({ "threadId": thread_id, "turnId": turn_id })),
            timeout,
        )
        .await
    }

    // The workflow must still consume notifications (including usage and the
    // terminal turn) that can precede the interrupt acknowledgement.
    pub(crate) async fn begin_turn_steer(
        &mut self,
        thread_id: &str,
        turn_id: &str,
        input: Vec<Value>,
    ) -> Result<u64> {
        let id = self.next_request_id();
        self.write_request(
            id,
            "turn/steer",
            Some(json!({ "threadId": thread_id, "expectedTurnId": turn_id, "input": input })),
        )
        .await?;
        Ok(id)
    }

    pub(crate) async fn begin_turn_interrupt(
        &mut self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<u64> {
        let id = self.next_request_id();
        self.write_request(
            id,
            "turn/interrupt",
            Some(json!({ "threadId": thread_id, "turnId": turn_id })),
        )
        .await?;
        Ok(id)
    }

    async fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_request_id();
        self.write_request(id, method, params).await?;
        self.wait_for_response(
            method,
            id,
            tokio::time::Instant::now() + timeout,
            CodexAppServerRequestWaitMode::Plain,
        )
        .await
        .map(|response| response.result)
    }

    async fn request_with_interleaved(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
        yield_on: fn(&CodexAppServerMessage) -> bool,
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        let id = self.next_request_id();
        self.write_request(id, method, params).await?;
        self.wait_for_response(
            method,
            id,
            tokio::time::Instant::now() + timeout,
            CodexAppServerRequestWaitMode::Interleaved(yield_on),
        )
        .await
    }

    async fn wait_for_response(
        &mut self,
        method: &str,
        id: u64,
        deadline: tokio::time::Instant,
        mode: CodexAppServerRequestWaitMode,
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        let mut interleaved = CodexAppServerInterleavedMessages {
            heartbeat: method == "thread/read",
            ..Default::default()
        };
        loop {
            let message = match self.read_message_before_deadline(method, deadline).await {
                Ok(message) => message,
                Err(error) => match mode {
                    CodexAppServerRequestWaitMode::Plain => return Err(error),
                    CodexAppServerRequestWaitMode::Interleaved(_) => {
                        if error
                            .downcast_ref::<CodexAppServerMethodTimeout>()
                            .is_some()
                        {
                            return Err(CodexAppServerInterleavedError::timed_out(
                                method,
                                interleaved,
                            )
                            .into());
                        }
                        return Err(CodexAppServerInterleavedError::failed(
                            method,
                            format!("{error:#}"),
                            interleaved,
                        )
                        .into());
                    }
                },
            };
            if message.matches_response_id(id) {
                match message {
                    CodexAppServerMessage::Response { result, error, .. } => {
                        if let Some(error) = error {
                            return match mode {
                                CodexAppServerRequestWaitMode::Plain => {
                                    Err(CodexAppServerMethodRejected {
                                        thread_unavailable: method == "thread/resume"
                                            && unavailable_thread_error(&error),
                                        method: method.to_owned(),
                                        message: codex_app_server_bounded_fatal_text(
                                            "Codex app-server JSON-RPC error",
                                            &error.to_string(),
                                        ),
                                    }
                                    .into())
                                }
                                CodexAppServerRequestWaitMode::Interleaved(_) => {
                                    Err(CodexAppServerInterleavedError::failed(
                                        method,
                                        codex_app_server_bounded_fatal_text(
                                            "Codex app-server JSON-RPC error",
                                            &error.to_string(),
                                        ),
                                        interleaved,
                                    )
                                    .into())
                                }
                            };
                        }
                        return Ok(CodexAppServerResponseWithInterleaved {
                            result: result.unwrap_or(Value::Null),
                            interleaved,
                            live: None,
                        });
                    }
                    _ => unreachable!("response id only matches response messages"),
                }
            }
            match mode {
                CodexAppServerRequestWaitMode::Plain => {
                    self.handle_plain_unmatched_message(message).await?;
                }
                CodexAppServerRequestWaitMode::Interleaved(yield_on) => {
                    // Hand the live event to the turn after the bounded prefix.
                    // Discard the late reply unless the caller resumes this read.
                    let message = if yield_on(&message) {
                        message
                    } else {
                        match interleaved.push(message) {
                            Ok(()) => continue,
                            Err(pending) if method == "thread/read" => *pending,
                            Err(_) => {
                                bail!("Codex {method} exceeded the interleaved turn output limit")
                            }
                        }
                    };
                    // Only the turn handler can distinguish a current question
                    // or completion from stale or unsupported control traffic.
                    self.abandoned_heartbeat = Some(id);
                    return Ok(CodexAppServerResponseWithInterleaved {
                        result: Value::Null,
                        interleaved,
                        live: Some(LiveThreadReadMessage {
                            message,
                            received_at: std::time::Instant::now(),
                            pending_read: PendingThreadRead { id, deadline },
                        }),
                    });
                }
            }
        }
    }

    async fn read_message_before_deadline(
        &mut self,
        method: &str,
        deadline: tokio::time::Instant,
    ) -> Result<CodexAppServerMessage> {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(CodexAppServerMethodTimeout::new(method).into());
        }
        match tokio::time::timeout(deadline.saturating_duration_since(now), self.read_message())
            .await
        {
            Ok(message) => message,
            Err(_) => Err(CodexAppServerMethodTimeout::new(method).into()),
        }
    }

    async fn handle_plain_unmatched_message(
        &mut self,
        message: CodexAppServerMessage,
    ) -> Result<()> {
        match message {
            CodexAppServerMessage::Request { id, method, .. } => {
                self.respond_unsupported(&id, &method).await?;
            }
            message => self.raw_jsonl.push(message.raw().to_owned()),
        }
        Ok(())
    }

    async fn notify(&mut self, method: &str) -> Result<()> {
        self.write_json(json!({
            "jsonrpc": "2.0",
            "method": method
        }))
        .await
    }

    pub(crate) async fn read_message(&mut self) -> Result<CodexAppServerMessage> {
        if let Some(message) = self.pending_messages.pop_front() {
            return Ok(message);
        }
        loop {
            let message = self.read_next_message().await?;
            if self
                .abandoned_heartbeat
                .is_some_and(|id| message.matches_response_id(id))
            {
                self.abandoned_heartbeat = None;
                continue;
            }
            return Ok(message);
        }
    }

    async fn read_next_message(&mut self) -> Result<CodexAppServerMessage> {
        let Some(line) = self
            .lines
            .next_line()
            .await
            .context("reading codex app-server message")?
        else {
            let stderr = self.current_stderr().await;
            if stderr.is_empty() {
                bail!("codex app-server exited without a response");
            }
            bail!(
                "codex app-server exited without a response: {}",
                stderr.to_fatal_error_text().trim()
            );
        };
        Ok(CodexAppServerMessage::parse_raw_json_rpc(line))
    }

    pub(crate) async fn respond_result(&mut self, id: &Value, result: Value) -> Result<()> {
        self.write_json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }))
        .await
    }

    async fn respond_error(&mut self, id: &Value, code: i64, message: &str) -> Result<()> {
        self.write_json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message
            }
        }))
        .await
    }

    pub(crate) async fn respond_unsupported(&mut self, id: &Value, method: &str) -> Result<()> {
        self.respond_error(
            id,
            -32601,
            &format!("Forgra does not support Codex app-server request method '{method}'"),
        )
        .await
    }

    pub(crate) fn take_raw_jsonl(&mut self) -> CodexAppServerRawJsonlTail {
        std::mem::take(&mut self.raw_jsonl)
    }

    pub(crate) async fn shutdown(mut self) -> Result<CodexAppServerStderrTail> {
        let deadline = tokio::time::Instant::now() + CODEX_APP_SERVER_SHUTDOWN_TIMEOUT;
        let termination = self
            .process_tree
            .terminate(&mut self.child, "codex app-server --stdio");
        tokio::time::timeout_at(deadline, self.child.wait())
            .await
            .context("Codex app-server shutdown did not finish within 5 seconds")?
            .context("waiting for Codex app-server shutdown")?;
        self.process_tree
            .root_exited()
            .context("terminating surviving Codex app-server descendants")?;
        if let Err(error) = termination {
            return Err(error).context("terminating Codex app-server process tree");
        }
        tokio::time::timeout_at(deadline, self.join_stderr())
            .await
            .context("Codex app-server stderr shutdown did not finish within 5 seconds")??;
        Ok(self.take_stderr())
    }

    async fn join_stderr(&mut self) -> Result<()> {
        let Some(task) = &mut self.stderr_task else {
            return Ok(());
        };
        // A timed read may cancel this wait. Keep the handle until it completes.
        let result = task.await;
        self.stderr_task = None;
        result.context("joining codex app-server stderr reader")?
    }

    pub(crate) fn take_stderr(&mut self) -> CodexAppServerStderrTail {
        self.stderr_buffer
            .lock()
            .expect("codex app-server stderr buffer lock")
            .take()
    }

    async fn current_stderr(&mut self) -> CodexAppServerStderrTail {
        match self.child.try_wait() {
            Ok(Some(_)) => {
                if let Err(error) = self.process_tree.root_exited() {
                    return CodexAppServerStderrTail::new(
                        codex_app_server_bounded_fatal_text(
                            "Codex app-server descendant termination error",
                            &error.to_string(),
                        ),
                        0,
                        HARNESS_OUTPUT_TAIL_CAP,
                    );
                }
                match self.join_stderr().await {
                    Ok(()) => self.take_stderr(),
                    Err(error) => CodexAppServerStderrTail::new(
                        codex_app_server_bounded_fatal_text(
                            "Codex app-server stderr reader error",
                            &format!("{error:#}"),
                        ),
                        0,
                        HARNESS_OUTPUT_TAIL_CAP,
                    ),
                }
            }
            _ => CodexAppServerStderrTail::default(),
        }
    }

    fn next_request_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    async fn write_request(&mut self, id: u64, method: &str, params: Option<Value>) -> Result<()> {
        let mut request = serde_json::Map::new();
        request.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
        request.insert("id".to_owned(), Value::from(id));
        request.insert("method".to_owned(), Value::String(method.to_owned()));
        if let Some(params) = params {
            request.insert("params".to_owned(), params);
        }
        self.write_json(Value::Object(request)).await
    }

    async fn write_json(&mut self, value: Value) -> Result<()> {
        self.stdin
            .write_all(serde_json::to_string(&value)?.as_bytes())
            .await?;
        self.stdin.write_all(b"\n").await?;
        self.stdin.flush().await?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CodexAppServerRequestWaitMode {
    Plain,
    Interleaved(fn(&CodexAppServerMessage) -> bool),
}

async fn drain_stderr(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    stderr: Arc<Mutex<CodexAppServerStderrBuffer>>,
) -> Result<()> {
    let mut bytes = [0_u8; 8192];
    let mut pending = 0;
    let mut images = crate::log_redaction::ImageStream::default();
    let mut objects = crate::log_redaction::StderrObjects::default();
    loop {
        let read = reader.read(&mut bytes[pending..]).await?;
        let end = pending + read;
        // Keep an incomplete code point for the next read. Invalid bytes and
        // incomplete input at EOF still use the usual lossy replacement.
        pending = 0;
        if read != 0 {
            // Only the last three bytes can start an incomplete UTF-8 sequence.
            let mut rest = &bytes[end.saturating_sub(3)..end];
            while let Err(error) = std::str::from_utf8(rest) {
                rest = &rest[error.valid_up_to()..];
                let Some(len) = error.error_len() else {
                    pending = rest.len();
                    break;
                };
                rest = &rest[len..];
            }
        }
        let chunk = objects.filter(&String::from_utf8_lossy(&bytes[..end - pending]));
        let mut safe = images.filter(&chunk);
        if read == 0 {
            safe.push_str(&images.finish());
            safe.push_str(objects.finish());
        }
        stderr
            .lock()
            .expect("codex app-server stderr buffer lock")
            .push(&safe);
        if read == 0 {
            return Ok(());
        }
        bytes.copy_within(end - pending..end, 0);
    }
}

fn codex_app_server_diagnostic_text(
    label: &str,
    text: &str,
    dropped_bytes: usize,
    cap: usize,
) -> String {
    if dropped_bytes == 0 {
        return text.to_owned();
    }
    format!("{label} truncated/dropped {dropped_bytes} bytes; showing last {cap} bytes\n{text}")
}

fn codex_app_server_retained_tail_cap(cap: usize, has_marker: bool) -> usize {
    if has_marker {
        cap.saturating_sub(CODEX_APP_SERVER_TRUNCATION_MARKER_RESERVE)
    } else {
        cap
    }
}

fn codex_app_server_jsonl_message_len(raw: &str) -> usize {
    raw.len().saturating_add(1)
}

pub(crate) fn codex_app_server_bounded_fatal_text(label: &str, text: &str) -> String {
    let safe = crate::log_redaction::provider_log(text);
    let (tail, dropped_bytes) = bounded_utf8_tail(&safe, CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP);
    codex_app_server_diagnostic_text(
        label,
        tail,
        dropped_bytes,
        CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP,
    )
}

fn bounded_utf8_tail(text: &str, cap: usize) -> (&str, usize) {
    let start = text.ceil_char_boundary(text.len().saturating_sub(cap));
    (&text[start..], start)
}

pub fn codex_app_server_command() -> Result<Command> {
    let invocation = codex_invocation()?;
    let mut command = background_harness_command(HarnessKind::Codex, invocation.executable);
    command.args(invocation.prefix_args);
    command.args(["app-server", "--stdio"]);
    Ok(command)
}

pub fn codex_invocation() -> Result<CodexCommandInvocation> {
    let executable = resolve_command("codex")?;
    Ok(
        codex_invocation_for_resolved_command(executable.clone()).unwrap_or(
            CodexCommandInvocation {
                executable,
                prefix_args: Vec::new(),
            },
        ),
    )
}

pub fn codex_invocation_for_resolved_command(
    executable: PathBuf,
) -> Option<CodexCommandInvocation> {
    let parent = executable.parent()?;
    let script = parent
        .join("node_modules")
        .join("@openai")
        .join("codex")
        .join("bin")
        .join("codex.js");
    if !script.is_file() {
        return None;
    }
    let bundled_node = parent.join(format!("node{}", std::env::consts::EXE_SUFFIX));
    let node = if bundled_node.is_file() {
        bundled_node
    } else {
        resolve_command("node").ok()?
    };
    Some(CodexCommandInvocation {
        executable: node,
        prefix_args: vec![script.into_os_string()],
    })
}

pub fn codex_permission_approval_result(params: &Value) -> Value {
    let requested = &params["permissions"];
    if requested.get("fileSystem").is_some() || requested.get("network").is_some() {
        let mut grant = serde_json::json!({"permissions":{},"scope":"turn"});
        for key in ["fileSystem", "network"] {
            if requested[key].is_object() {
                grant["permissions"][key] = requested[key].clone();
            }
        }
        return grant;
    }
    let mut result = serde_json::Map::new();
    result.insert(
        "permissions".to_owned(),
        params
            .get("permissions")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
    );
    result.insert(
        "scope".to_owned(),
        params
            .get("scope")
            .cloned()
            .unwrap_or_else(|| Value::String("turn".to_owned())),
    );
    result.insert(
        "strictAutoReview".to_owned(),
        params
            .get("strictAutoReview")
            .cloned()
            .unwrap_or(Value::Bool(true)),
    );
    Value::Object(result)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn direct_and_npm_limit_reads_have_hidden_consoles() {
        use std::fs;

        let Some(record) = crate::test_support::fake_harness_record(
            "codex_app_server::tests::direct_and_npm_limit_reads_have_hidden_consoles",
            "codex",
            "console-probe",
        ) else {
            return;
        };
        let dir = record.parent().unwrap();
        for npm in [false, true] {
            if npm {
                let bin = dir.join("node_modules/@openai/codex/bin");
                fs::create_dir_all(&bin).unwrap();
                fs::write(bin.join("codex.js"), []).unwrap();
                fs::copy(dir.join("codex.exe"), dir.join("node.exe")).unwrap();
            }
            let mut client = CodexAppServerClient::spawn_in_with_environment(
                dir,
                &ProjectCommandEnvironment::default(),
            )
            .await
            .unwrap();
            client.initialize().await.unwrap();
            let timeout = Duration::from_secs(5);
            let limits = client.read_rate_limits(timeout).await.unwrap();
            assert_eq!(limits["rateLimits"]["primary"]["usedPercent"], 1);
            let error = client.read_rate_limits(timeout).await.unwrap_err();
            assert!(error.to_string().contains("limits unavailable"), "{error}");
            let error = client
                .read_rate_limits(Duration::from_millis(100))
                .await
                .unwrap_err();
            assert!(error.is::<CodexAppServerMethodTimeout>(), "{error}");
            client.shutdown().await.unwrap();
            let roles: &[&str] = if npm { &["node", "codex"] } else { &["codex"] };
            crate::test_support::assert_hidden_consoles(&record, roles);
        }
    }

    #[tokio::test]
    async fn unexpected_exit_can_collect_stderr_then_shutdown() {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "nonexistent_test"]);
        let mut client = CodexAppServerClient::spawn_command_with_cwd_and_environment(
            command,
            None,
            &ProjectCommandEnvironment::default(),
        )
        .await
        .unwrap();
        client.child.wait().await.unwrap();
        client.current_stderr().await;
        client.shutdown().await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn explicit_shutdown_releases_descendant_file_lock_before_returning() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = tempfile::tempdir().unwrap();
        let lock_path = temp.path().join("descendant.lock");
        let ready_path = temp.path().join("ready.txt");
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--ignored",
            "--exact",
            "codex_app_server::tests::fake_app_server_parent_helper",
        ]);
        command.env("FORGRA_CODEX_LOCK_PATH", &lock_path);
        command.env("FORGRA_CODEX_READY_PATH", &ready_path);
        let client = CodexAppServerClient::spawn_command_with_cwd_and_environment(
            command,
            Some(temp.path()),
            &ProjectCommandEnvironment::default(),
        )
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while !ready_path.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("descendant should acquire lock");
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&lock_path);
        assert!(locked.is_err(), "descendant did not hold the file lock");

        client.shutdown().await.unwrap();

        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&lock_path)
            .expect("descendant lock should be released before shutdown returns");
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn fake_app_server_parent_helper() {
        let Some(lock_path) = std::env::var_os("FORGRA_CODEX_LOCK_PATH") else {
            return;
        };
        let Some(ready_path) = std::env::var_os("FORGRA_CODEX_READY_PATH") else {
            return;
        };
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args([
            "--ignored",
            "--exact",
            "codex_app_server::tests::fake_app_server_descendant_helper",
        ]);
        child.env("FORGRA_CODEX_LOCK_PATH", lock_path);
        child.env("FORGRA_CODEX_READY_PATH", ready_path);
        child
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut child = child.spawn().unwrap();
        std::thread::sleep(Duration::from_secs(30));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn fake_app_server_descendant_helper() {
        use std::os::windows::fs::OpenOptionsExt;

        let Some(lock_path) = std::env::var_os("FORGRA_CODEX_LOCK_PATH") else {
            return;
        };
        let Some(ready_path) = std::env::var_os("FORGRA_CODEX_READY_PATH") else {
            return;
        };
        let _lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .share_mode(0)
            .open(lock_path)
            .unwrap();
        std::fs::write(ready_path, b"ready").unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn parses_json_rpc_shapes_and_exposes_raw_response_ids() {
        let response_raw = r#"{"id":1,"result":{"ok":true}}"#.to_owned();
        let response = CodexAppServerMessage::parse_raw_json_rpc(response_raw.clone());
        assert!(matches!(response, CodexAppServerMessage::Response { .. }));
        assert_eq!(response.raw(), response_raw);
        assert!(response.matches_response_id(1));
        assert!(!response.matches_response_id(2));

        assert!(matches!(
            CodexAppServerMessage::parse_raw_json_rpc(
                r#"{"id":"a","method":"item/tool/call","params":{}}"#.to_owned()
            ),
            CodexAppServerMessage::Request { .. }
        ));
        assert!(matches!(
            CodexAppServerMessage::parse_raw_json_rpc(
                r#"{"method":"warning","params":{"message":"x"}}"#.to_owned()
            ),
            CodexAppServerMessage::Notification { .. }
        ));
        assert!(matches!(
            CodexAppServerMessage::parse_raw_json_rpc("not-json".to_owned()),
            CodexAppServerMessage::Invalid { .. }
        ));
    }

    #[test]
    fn recoverable_request_predicate_covers_pending_user_requests() {
        for method in [
            "item/tool/requestUserInput",
            "item/commandExecution/requestApproval",
            "item/fileChange/requestApproval",
            "item/permissions/requestApproval",
            "mcpServer/elicitation/request",
        ] {
            assert!(codex_app_server_recoverable_request_method(method));
        }
        for method in ["execCommandApproval", "applyPatchApproval"] {
            assert!(!codex_app_server_recoverable_request_method(method));
        }
        assert!(!codex_app_server_recoverable_request_method("thread/read"));
    }

    #[test]
    fn codex_invocation_uses_node_direct_for_npm_shim() {
        let temp = tempfile::tempdir().unwrap();
        let shim = temp.path().join("codex.cmd");
        let node = temp
            .path()
            .join(format!("node{}", std::env::consts::EXE_SUFFIX));
        let script = temp
            .path()
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("bin")
            .join("codex.js");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&shim, "@echo off\r\n").unwrap();
        std::fs::write(&node, "").unwrap();
        std::fs::write(&script, "").unwrap();

        let invocation = codex_invocation_for_resolved_command(shim).unwrap();

        assert_eq!(invocation.executable, node);
        assert_eq!(invocation.prefix_args, vec![script.into_os_string()]);
    }

    #[test]
    fn initialize_info_parses_optional_paths() {
        let result = json!({
            "userAgent": "forgra/0.1",
            "codexHome": "C:/Users/test/.codex",
            "platformFamily": "windows",
            "platformOs": "windows"
        });
        let info = CodexInitializeInfo::from_result(&result);
        assert_eq!(info.user_agent, "forgra/0.1");
        assert_eq!(
            info.codex_home.as_deref(),
            Some(camino::Utf8Path::new("C:/Users/test/.codex"))
        );
        assert_eq!(info.platform_family.as_deref(), Some("windows"));
        assert_eq!(info.platform_os.as_deref(), Some("windows"));
        let missing = CodexInitializeInfo::from_result(&json!({"codexHome": null}));
        assert!(missing.user_agent.is_empty());
        assert_eq!(missing.codex_home, None);
        assert_eq!(missing.platform_family, None);
        assert_eq!(missing.platform_os, None);
    }

    #[tokio::test]
    async fn stderr_preserves_split_utf8_and_replaces_invalid_and_incomplete_input() {
        let stderr = Arc::new(Mutex::new(CodexAppServerStderrBuffer::default()));
        let prefix = "a".repeat(8191);
        let mut bytes = format!("{prefix}🦀").into_bytes();
        bytes.extend_from_slice(b"\xff!\xe2\x82");
        drain_stderr(bytes.as_slice(), stderr.clone())
            .await
            .unwrap();
        assert_eq!(stderr.lock().unwrap().take().text, format!("{prefix}🦀�!�"));
    }

    #[test]
    fn fatal_stderr_counts_original_bytes_across_both_truncations() {
        let mut stderr = CodexAppServerStderrBuffer {
            cap: 5000,
            ..Default::default()
        };
        let suffix = "x".repeat(CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP - 1);
        stderr.push(&format!("{}é{suffix}", "a".repeat(1000)));
        let fatal = stderr.take().to_fatal_error_text();
        assert!(fatal.contains("truncated/dropped 1002 bytes"));
        assert!(fatal.ends_with(&suffix));
    }

    #[tokio::test]
    async fn image_history_stderr_scrubs_structured_errors_before_truncation() {
        let stderr = Arc::new(Mutex::new(CodexAppServerStderrBuffer {
            cap: 1024,
            ..Default::default()
        }));
        let raw = format!(
            "prefix {}\nnext failure",
            serde_json::to_string_pretty(&serde_json::json!({
                "nested":[{"type":"image","bytes":[241,242]}],
                "imageBase64":"privatepayload".repeat(800)
            }))
            .unwrap()
        );
        drain_stderr(raw.as_bytes(), stderr.clone()).await.unwrap();
        let text = stderr.lock().unwrap().take().to_log_text();
        assert!(!text.contains("241") && !text.contains("privatepayload"));
        assert!(text.starts_with("prefix ") && text.ends_with("next failure"));
    }

    #[tokio::test]
    async fn image_history_removes_fragments_before_fatal_tail_truncation() {
        let stderr = Arc::new(Mutex::new(CodexAppServerStderrBuffer {
            cap: 5000,
            ..Default::default()
        }));
        let raw = format!(
            "{}data:image/png;base64,{} hidden failure",
            ".".repeat(8188),
            "privatepayload".repeat(4096)
        );
        drain_stderr(raw.as_bytes(), stderr.clone()).await.unwrap();
        let tail = stderr.lock().unwrap().take();
        for text in [tail.to_log_text(), tail.to_fatal_error_text()] {
            assert!(!text.contains("privatepayload"));
            assert!(text.ends_with("hidden failure"));
        }
        let response = serde_json::json!({
            "data": [{"type":"imageGeneration", "result":"privatepayload".repeat(4096)}],
            "message":"failure"
        });
        let text = codex_app_server_bounded_fatal_text("RPC", &response.to_string());
        assert!(text.contains("failure") && !text.contains("privatepayload"));
    }

    #[test]
    fn replay_keeps_requests_and_completion_in_order_under_pressure() {
        let mut messages = CodexAppServerInterleavedMessages {
            cap: 1024,
            ..Default::default()
        };
        let request = r#"{"id":1,"method":"item/tool/requestUserInput"}"#;
        let completion = r#"{"method":"turn/completed"}"#;
        let output = r#"{"method":"item/agentMessage/delta"}"#;
        for raw in ["x".repeat(920).as_str(), request, output, completion] {
            messages
                .push(CodexAppServerMessage::parse_raw_json_rpc(raw.to_owned()))
                .unwrap();
        }
        assert!(messages.has_recoverable_request());
        let error = CodexAppServerInterleavedError::timed_out("thread/read", messages);
        assert!(error.timed_out_thread_read_with_recoverable_request());
        let replay = error.replay_interleaved();
        assert!(replay[0].raw().contains("truncated/dropped 921 bytes"));
        assert_eq!(replay[1].raw(), request);
        assert_eq!(replay[2].raw(), output);
        assert_eq!(replay[3].raw(), completion);
    }

    #[test]
    fn heartbeat_replay_protects_progress_under_pressure() {
        for raw in [
            r#"{"method":"item/started","params":{"threadId":"t","turnId":"u","item":{"id":"a","type":"commandExecution"}}}"#,
            r#"{"method":"item/updated","params":{"turnId":"u","item":{"type":"commandExecution","aggregated_output":"a"}}}"#,
            r#"{"method":"rawResponseItem/completed","params":{"turnId":"u","item":{"type":"function_call_output","call_id":"a"}}}"#,
            r#"{"method":"item/reasoning/textDelta","params":{"turnId":"u","delta":"step"}}"#,
            r#"{"method":"item/commandExecution/outputDelta","params":{"turnId":"u","delta":"work"}}"#,
            r#"{"method":"item/fileChange/patchUpdated","params":{"turnId":"u","changes":[{"path":"a"}]}}"#,
            r#"{"method":"turn/diff/updated","params":{"turnId":"u","diff":"diff"}}"#,
        ] {
            assert_replay_yields(raw, true);
        }
    }

    #[test]
    fn replay_yields_before_evicting_or_discarding_final_output() {
        for raw in [
            r#"{"method":"item/plan/delta","params":{"delta":"first"}}"#,
            r#"{"method":"item/agentMessage/delta","params":{"delta":"first"}}"#,
            r#"{"method":"item/completed","params":{"item":{"type":"plan","text":"full"}}}"#,
            r#"{"method":"item/completed","params":{"type":"agentMessage","text":"full"}}"#,
        ] {
            assert_replay_yields(raw, false);
            assert_replay_yields(raw, true);
        }
    }

    fn assert_replay_yields(raw: &str, heartbeat: bool) {
        let output = CodexAppServerMessage::parse_raw_json_rpc(raw.to_owned());
        let mut messages = CodexAppServerInterleavedMessages {
            cap: raw.len(),
            heartbeat,
            ..Default::default()
        };
        let pending = messages.push(output).unwrap_err();
        assert!(messages.is_empty());
        assert_eq!(pending.raw(), raw);

        messages.cap = 1024;
        messages.push(*pending).unwrap();
        let noise = CodexAppServerMessage::Invalid {
            raw: "x".repeat(1000),
        };
        let pending = messages.push(noise).unwrap_err();
        assert_eq!(pending.raw().len(), 1000);
        assert!(messages.dropped.is_empty());
        assert_eq!(messages.into_replay_messages()[0].raw(), raw);
    }

    #[test]
    fn image_history_turn_start_replays_oversized_generation_before_empty_summary() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (store, chart) = crate::tui::image_history::tests::execution(&root, "ask");
        let data = chart.split_once(',').unwrap().1.trim_end_matches(')');
        let mut bytes = STANDARD.decode(data).unwrap();
        bytes.resize(HARNESS_OUTPUT_TAIL_CAP, 0);
        let mut messages = CodexAppServerInterleavedMessages::default();
        for frame in [
            json!({"method":"item/completed","params":{"threadId":"t","turnId":"u","item":{
                "type":"imageGeneration","status":"completed","id":"i","result":STANDARD.encode(bytes)
            }}}),
            json!({"method":"turn/completed","params":{
                "threadId":"t","turn":{"id":"u","status":"completed"}
            }}),
        ] {
            let message = CodexAppServerMessage::parse_raw_json_rpc(frame.to_string());
            assert!(messages.push(message).is_ok());
        }
        let mut tracker = crate::codex_semantic::AssistantMessages::default();
        tracker.direct.bind("t", "u", None);
        for frame in messages.into_replay_messages() {
            if let CodexAppServerMessage::Notification { method, params, .. } = frame {
                tracker.observe_images(&method, &params, Some(&store));
            }
        }
        let answer = tracker.image_answer().unwrap();
        assert!(answer.starts_with("![Image](forgra:image/"));
    }

    #[test]
    fn image_history_turn_start_preserves_text_before_large_summary() {
        let mut messages = CodexAppServerInterleavedMessages::default();
        for frame in [
            json!({"method":"item/agentMessage/delta","params":{"delta":"before"}}),
            json!({"method":"turn/completed","params":{"turn":{"items":[
                {"type":"imageGeneration","status":"completed","result":"a".repeat(HARNESS_OUTPUT_TAIL_CAP)}
            ]}}}),
        ] {
            assert!(
                messages
                    .push(CodexAppServerMessage::parse_raw_json_rpc(frame.to_string()))
                    .is_ok()
            );
        }
        assert_eq!(messages.into_replay_messages().len(), 2);
    }

    #[test]
    fn controls_larger_than_the_budget_are_never_dropped() {
        let mut messages = CodexAppServerInterleavedMessages {
            cap: 1,
            ..Default::default()
        };
        for raw in [
            r#"{"id":1,"method":"future/request"}"#,
            r#"{"method":"item/started","params":{"item":{"type":"agentMessage","delivery":"async","questions":[{"title":"Choice?"}]}}}"#,
            r#"{"method":"item/started","params":{"item":{"type":"agentMessage","delivery":"async","questions":null,"text":"ETA"}}}"#,
            r#"{"method":"turn/completed"}"#,
        ] {
            messages
                .push(CodexAppServerMessage::parse_raw_json_rpc(raw.to_owned()))
                .unwrap();
        }
        assert_eq!(messages.messages().len(), 4);
        assert!(messages.dropped.is_empty());
    }

    #[test]
    fn permission_approval_result_carries_requested_permissions() {
        let params = json!({
            "permissions": {
                "networkAccess": true,
                "writeAccess": "workspace"
            },
            "scope": "session",
            "strictAutoReview": false
        });

        assert_eq!(
            codex_permission_approval_result(&params),
            json!({
                "permissions": {
                    "networkAccess": true,
                    "writeAccess": "workspace"
                },
                "scope": "session",
                "strictAutoReview": false
            })
        );
    }

    #[test]
    fn permission_approval_result_uses_turn_defaults() {
        assert_eq!(
            codex_permission_approval_result(&json!({})),
            json!({
                "permissions": {},
                "scope": "turn",
                "strictAutoReview": true
            })
        );
    }

    #[test]
    fn raw_jsonl_tail_accounts_blank_lines_as_retained_messages() {
        let mut tail = CodexAppServerRawJsonlTail {
            cap: 1024,
            ..Default::default()
        };

        for _ in 0..2000 {
            tail.push(String::new());
        }

        assert!(!tail.is_empty());
        assert_eq!(
            tail.truncation_marker_line().as_deref(),
            Some(
                "Codex app-server raw JSONL truncated/dropped 1488 bytes across 1488 messages (0 oversized); showing last 1024 bytes"
            )
        );
        assert_eq!(tail.retained_bytes, 512);
        assert_eq!(tail.into_lines(), vec![String::new(); 512]);
    }

    #[test]
    fn interleaved_tail_accounts_blank_invalid_messages() {
        let mut interleaved = CodexAppServerInterleavedMessages {
            cap: 1024,
            ..Default::default()
        };

        for _ in 0..2000 {
            interleaved
                .push(CodexAppServerMessage::Invalid { raw: String::new() })
                .unwrap();
        }

        assert!(!interleaved.is_empty());
        assert_eq!(
            interleaved.truncation_marker_line().as_deref(),
            Some(
                "Codex app-server interleaved JSON-RPC truncated/dropped 1488 bytes across 1488 messages (0 oversized); showing last 1024 bytes"
            )
        );
        assert_eq!(interleaved.retained_bytes, 512);
        assert_eq!(interleaved.messages().len(), 512);
    }

    #[test]
    fn oversized_line_reserves_room_for_the_marker_in_a_full_tail() {
        let mut raw = CodexAppServerRawJsonlTail {
            cap: 1024,
            ..Default::default()
        };
        let mut interleaved = CodexAppServerInterleavedMessages {
            cap: 1024,
            ..Default::default()
        };
        for line in ["x".repeat(511), "y".repeat(511), "z".repeat(1024)] {
            raw.push(line.clone());
            interleaved
                .push(CodexAppServerMessage::Invalid { raw: line })
                .unwrap();
        }
        assert_eq!(raw.retained_bytes, 512);
        assert_eq!(interleaved.retained_bytes, 512);
        assert_eq!(raw.dropped.bytes, 1025 + 512);
        assert_eq!(raw.dropped.messages, 2);
        assert_eq!(raw.dropped.oversized_messages, 1);
        assert_eq!(interleaved.dropped, raw.dropped);
        assert_eq!(raw.into_lines(), ["y".repeat(511)]);
    }

    #[test]
    fn raw_and_interleaved_tails_account_oversized_messages() {
        let mut raw = CodexAppServerRawJsonlTail {
            cap: 4,
            ..Default::default()
        };
        raw.push("1234".to_owned());

        assert!(!raw.is_empty());
        assert_eq!(
            raw.truncation_marker_line().as_deref(),
            Some(
                "Codex app-server raw JSONL truncated/dropped 5 bytes across 1 messages (1 oversized); showing last 4 bytes"
            )
        );
        assert!(raw.into_lines().is_empty());

        let mut interleaved = CodexAppServerInterleavedMessages {
            cap: 4,
            ..Default::default()
        };
        interleaved
            .push(CodexAppServerMessage::Invalid {
                raw: "1234".to_owned(),
            })
            .unwrap();

        assert!(!interleaved.is_empty());
        assert_eq!(
            interleaved.truncation_marker_line().as_deref(),
            Some(
                "Codex app-server interleaved JSON-RPC truncated/dropped 5 bytes across 1 messages (1 oversized); showing last 4 bytes"
            )
        );
        assert!(interleaved.messages().is_empty());
    }
}
