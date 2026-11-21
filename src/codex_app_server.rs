use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use crate::bounded_process::{AsyncProcessTree, ProcessTermination, configure_async_process_group};
use crate::commands::resolve_command;
use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
use crate::project_environment::ProjectCommandEnvironment;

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
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            return Self::Invalid { raw };
        };
        let Some(object) = value.as_object() else {
            return Self::Invalid { raw };
        };
        let id = object.get("id").cloned();
        let method = object
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match (id, method) {
            (Some(id), Some(method)) => Self::Request {
                id,
                method,
                params: object.get("params").cloned().unwrap_or(Value::Null),
                raw,
            },
            (Some(id), None) => Self::Response {
                id,
                result: object.get("result").cloned(),
                error: object.get("error").cloned(),
                raw,
            },
            (None, Some(method)) => Self::Notification {
                method,
                params: object.get("params").cloned().unwrap_or(Value::Null),
                raw,
            },
            (None, None) => Self::Invalid { raw },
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
        let text = self.to_log_text();
        codex_app_server_bounded_fatal_text("Codex app-server stderr", &text)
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
        if self.cap == 0 {
            self.dropped_bytes = self.dropped_bytes.saturating_add(text.len());
            self.text.clear();
            return;
        }
        self.text.push_str(text);
        let retained_cap = codex_app_server_retained_tail_cap(
            self.cap,
            self.dropped_bytes > 0 || self.text.len() > self.cap,
        );
        if self.text.len() <= retained_cap {
            return;
        }
        let mut start = self.text.len() - retained_cap;
        while start < self.text.len() && !self.text.is_char_boundary(start) {
            start += 1;
        }
        self.dropped_bytes = self.dropped_bytes.saturating_add(start);
        self.text.drain(..start);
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
    lines: Vec<String>,
    retained_bytes: usize,
    dropped: CodexAppServerDroppedMessageStats,
    cap: usize,
}

impl Default for CodexAppServerRawJsonlTail {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            retained_bytes: 0,
            dropped: CodexAppServerDroppedMessageStats::default(),
            cap: HARNESS_OUTPUT_TAIL_CAP,
        }
    }
}

impl CodexAppServerRawJsonlTail {
    fn push(&mut self, raw: String) {
        let raw_len = codex_app_server_jsonl_message_len(&raw);
        let oversized = raw_len > self.cap;
        if self.cap == 0 || oversized {
            self.dropped.record(raw_len, oversized);
            return;
        }
        let retained_cap =
            codex_app_server_retained_tail_cap(self.cap, !self.dropped.is_empty()).min(self.cap);
        let target_cap = if self.retained_bytes.saturating_add(raw_len) > self.cap {
            codex_app_server_retained_tail_cap(self.cap, true)
        } else {
            retained_cap
        };
        while self.retained_bytes.saturating_add(raw_len) > target_cap {
            if self.lines.is_empty() {
                self.dropped.record(raw_len, false);
                return;
            }
            let removed = self.lines.remove(0);
            let removed_len = codex_app_server_jsonl_message_len(&removed);
            self.retained_bytes = self.retained_bytes.saturating_sub(removed_len);
            self.dropped.record(removed_len, false);
        }
        self.retained_bytes = self.retained_bytes.saturating_add(raw_len);
        self.lines.push(raw);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.dropped.is_empty()
    }

    pub(crate) fn into_lines(self) -> Vec<String> {
        self.lines
    }

    pub(crate) fn truncation_marker_line(&self) -> Option<String> {
        self.dropped.marker_line("raw JSONL", self.cap)
    }
}

#[derive(Debug, Clone)]
pub struct CodexAppServerInterleavedMessages {
    messages: Vec<CodexAppServerMessage>,
    retained_bytes: usize,
    dropped: CodexAppServerDroppedMessageStats,
    cap: usize,
    recoverable_request_seen: bool,
}

impl Default for CodexAppServerInterleavedMessages {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            retained_bytes: 0,
            dropped: CodexAppServerDroppedMessageStats::default(),
            cap: HARNESS_OUTPUT_TAIL_CAP,
            recoverable_request_seen: false,
        }
    }
}

impl CodexAppServerInterleavedMessages {
    fn push(&mut self, message: CodexAppServerMessage) {
        if codex_app_server_message_is_recoverable_request(&message) {
            self.recoverable_request_seen = true;
        }
        let raw_len = message.raw_len();
        let control = codex_app_server_message_is_control(&message);
        let oversized = raw_len > self.cap;
        if !control && (self.cap == 0 || oversized) {
            self.dropped.record(raw_len, oversized);
            return;
        }
        let target_cap = if self.retained_bytes.saturating_add(raw_len) > self.cap {
            codex_app_server_retained_tail_cap(self.cap, true)
        } else {
            codex_app_server_retained_tail_cap(self.cap, !self.dropped.is_empty())
        };
        while !control && self.retained_bytes.saturating_add(raw_len) > target_cap {
            if !self.drop_oldest_non_control_message() {
                self.dropped.record(raw_len, false);
                return;
            }
        }
        self.retained_bytes = self.retained_bytes.saturating_add(raw_len);
        self.messages.push(message);
    }

    fn drop_oldest_non_control_message(&mut self) -> bool {
        let Some(index) = self
            .messages
            .iter()
            .position(|message| !codex_app_server_message_is_control(message))
        else {
            return false;
        };
        let removed = self.messages.remove(index);
        self.retained_bytes = self.retained_bytes.saturating_sub(removed.raw_len());
        self.dropped.record(removed.raw_len(), false);
        true
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.dropped.is_empty()
    }

    pub fn messages(&self) -> &[CodexAppServerMessage] {
        &self.messages
    }

    pub(crate) fn has_recoverable_request(&self) -> bool {
        self.recoverable_request_seen
            || self
                .messages
                .iter()
                .any(codex_app_server_message_is_recoverable_request)
    }

    pub(crate) fn into_replay_messages(self) -> Vec<CodexAppServerMessage> {
        let marker = self.truncation_marker_line();
        let mut control = Vec::new();
        let mut diagnostics = Vec::new();
        for message in self.messages {
            if codex_app_server_message_is_control(&message) {
                control.push(message);
            } else {
                diagnostics.push(message);
            }
        }
        if let Some(raw) = marker {
            control.push(CodexAppServerMessage::Invalid { raw });
        }
        control.extend(diagnostics);
        control
    }

    fn truncation_marker_line(&self) -> Option<String> {
        self.dropped.marker_line("interleaved JSON-RPC", self.cap)
    }
}

#[derive(Debug, Clone)]
pub struct CodexAppServerResponseWithInterleaved {
    pub result: Value,
    pub interleaved: CodexAppServerInterleavedMessages,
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
        CodexAppServerMessage::Notification { method, .. } => {
            matches!(method.as_str(), "turn/completed")
        }
        CodexAppServerMessage::Response { .. } | CodexAppServerMessage::Invalid { .. } => false,
    }
}

pub(crate) struct CodexAppServerClient {
    child: Child,
    process_tree: AsyncProcessTree,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    stderr_task: JoinHandle<Result<()>>,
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
        let stderr_task_buffer = stderr_buffer.clone();
        let stderr_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut buffer = [0_u8; 8192];
            loop {
                let read = reader.read(&mut buffer).await?;
                if read == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buffer[..read]);
                stderr_task_buffer
                    .lock()
                    .expect("codex app-server stderr buffer lock")
                    .push(&text);
            }
            Ok(())
        });

        Ok(Self {
            child,
            process_tree,
            stdin,
            lines: BufReader::new(stdout).lines(),
            stderr_task,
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
        Ok(CodexInitializeInfo {
            user_agent: result
                .get("userAgent")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            codex_home: result
                .get("codexHome")
                .and_then(Value::as_str)
                .map(Utf8PathBuf::from),
            platform_family: result
                .get("platformFamily")
                .and_then(Value::as_str)
                .map(str::to_owned),
            platform_os: result
                .get("platformOs")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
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

    pub(crate) async fn read_config(&mut self, cwd: &Utf8Path, timeout: Duration) -> Result<Value> {
        self.request(
            "config/read",
            Some(json!({ "cwd": cwd.as_str(), "includeLayers": false })),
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
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        self.request_with_interleaved(
            "thread/read",
            Some(json!({ "threadId": thread_id })),
            timeout,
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

    pub(crate) async fn turn_start(&mut self, params: Value, timeout: Duration) -> Result<Value> {
        self.request("turn/start", Some(params), timeout).await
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

    async fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_request_id();
        self.write_request(id, method, params).await?;
        self.wait_for_response(method, id, timeout, CodexAppServerRequestWaitMode::Plain)
            .await
            .map(|response| response.result)
    }

    async fn request_with_interleaved(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        let id = self.next_request_id();
        self.write_request(id, method, params).await?;
        let response = self
            .wait_for_response(
                method,
                id,
                timeout,
                CodexAppServerRequestWaitMode::Interleaved,
            )
            .await?;
        Ok(CodexAppServerResponseWithInterleaved {
            result: response.result,
            interleaved: response.interleaved,
        })
    }

    async fn wait_for_response(
        &mut self,
        method: &str,
        id: u64,
        timeout: Duration,
        mode: CodexAppServerRequestWaitMode,
    ) -> Result<CodexAppServerWaitResponse> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut interleaved = CodexAppServerInterleavedMessages::default();
        loop {
            let message = match self.read_message_before_deadline(method, deadline).await {
                Ok(message) => message,
                Err(error) => match mode {
                    CodexAppServerRequestWaitMode::Plain => return Err(error),
                    CodexAppServerRequestWaitMode::Interleaved => {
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
                                        method: method.to_owned(),
                                        message: codex_app_server_bounded_fatal_text(
                                            "Codex app-server JSON-RPC error",
                                            &error.to_string(),
                                        ),
                                    }
                                    .into())
                                }
                                CodexAppServerRequestWaitMode::Interleaved => {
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
                        return Ok(CodexAppServerWaitResponse {
                            result: result.unwrap_or(Value::Null),
                            interleaved,
                        });
                    }
                    _ => unreachable!("response id only matches response messages"),
                }
            }
            match mode {
                CodexAppServerRequestWaitMode::Plain => {
                    self.handle_plain_unmatched_message(message).await?;
                }
                CodexAppServerRequestWaitMode::Interleaved => interleaved.push(message),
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
        let stderr_buffer = self.stderr_buffer.clone();
        let result = tokio::time::timeout_at(deadline, &mut self.stderr_task)
            .await
            .context("Codex app-server stderr shutdown did not finish within 5 seconds")?
            .unwrap_or_else(|error| {
                Err(anyhow!("joining codex app-server stderr reader: {error}"))
            });
        result.map(|()| take_stderr_from_buffer(&stderr_buffer))
    }

    pub(crate) fn take_stderr(&mut self) -> CodexAppServerStderrTail {
        take_stderr_from_buffer(&self.stderr_buffer)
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
                match (&mut self.stderr_task).await {
                    Ok(Ok(())) => self.take_stderr(),
                    Ok(Err(error)) => CodexAppServerStderrTail::new(
                        codex_app_server_bounded_fatal_text(
                            "Codex app-server stderr reader error",
                            &format!("{error:#}"),
                        ),
                        0,
                        HARNESS_OUTPUT_TAIL_CAP,
                    ),
                    Err(error) => CodexAppServerStderrTail::new(
                        codex_app_server_bounded_fatal_text(
                            "Codex app-server stderr reader error",
                            &error.to_string(),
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

struct CodexAppServerWaitResponse {
    result: Value,
    interleaved: CodexAppServerInterleavedMessages,
}

#[derive(Clone, Copy)]
enum CodexAppServerRequestWaitMode {
    Plain,
    Interleaved,
}

fn take_stderr_from_buffer(
    stderr_buffer: &Arc<Mutex<CodexAppServerStderrBuffer>>,
) -> CodexAppServerStderrTail {
    stderr_buffer
        .lock()
        .expect("codex app-server stderr buffer lock")
        .take()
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
    let (tail, dropped_bytes) = bounded_utf8_tail(text, CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP);
    if dropped_bytes == 0 {
        tail.to_owned()
    } else {
        format!(
            "{label} truncated/dropped {dropped_bytes} bytes; showing last {CODEX_APP_SERVER_FATAL_DIAGNOSTIC_CAP} bytes\n{tail}"
        )
    }
}

fn bounded_utf8_tail(text: &str, cap: usize) -> (&str, usize) {
    if cap == 0 {
        return ("", text.len());
    }
    if text.len() <= cap {
        return (text, 0);
    }
    let mut start = text.len() - cap;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (&text[start..], start)
}

pub fn codex_app_server_command() -> Result<Command> {
    let invocation = codex_invocation()?;
    let mut command = Command::new(invocation.executable);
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
        assert_eq!(
            result.get("userAgent").and_then(Value::as_str),
            Some("forgra/0.1")
        );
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
            interleaved.push(CodexAppServerMessage::Invalid { raw: String::new() });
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
        interleaved.push(CodexAppServerMessage::Invalid {
            raw: "1234".to_owned(),
        });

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
