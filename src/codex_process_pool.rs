use std::collections::BTreeMap;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use tokio::sync::{Mutex as TokioMutex, OwnedMutexGuard, mpsc, oneshot};
use uuid::Uuid;

use crate::artifacts::normalize_existing_dir;
use crate::codex_app_server::{
    CODEX_APP_SERVER_SHUTDOWN_TIMEOUT, CodexAppServerClient, CodexAppServerInterleavedError,
    CodexAppServerMessage, CodexAppServerMethodTimeout, CodexAppServerRawJsonlTail,
    CodexAppServerResponseWithInterleaved, CodexAppServerStderrTail, CodexInitializeInfo,
    PendingThreadRead, codex_app_server_bounded_fatal_text,
};
use crate::project_environment::ProjectCommandEnvironment;

const CODEX_WORKER_SHUTDOWN_REPLY_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexProcessInfo {
    pub(crate) key: String,
    pub(crate) cwd: Utf8PathBuf,
    pub(crate) environment: ProjectCommandEnvironment,
    pub(crate) pid: Option<u32>,
    pub(crate) pool_instance_id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexProcessCheckoutKind {
    Spawned,
    Reused,
}

impl CodexProcessCheckoutKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Spawned => "spawned",
            Self::Reused => "reused",
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodexProcessPoolStats {
    pub(crate) entries: usize,
    pub(crate) live_workers: usize,
    pub(crate) owners: usize,
    pub(crate) borrowers: usize,
}

#[derive(Debug)]
pub(crate) struct CodexProcessPool {
    inner: Mutex<BTreeMap<String, CodexProcessPoolEntry>>,
    instance_id: Uuid,
}

#[derive(Debug)]
struct CodexProcessPoolEntry {
    cwd: Utf8PathBuf,
    environment: ProjectCommandEnvironment,
    owners: usize,
    borrowers: usize,
    worker: Option<Arc<CodexWorkerHandle>>,
}

#[derive(Debug)]
pub struct CodexProcessOwner {
    // An interactive chat can own a private pool. Entries only count leases, so
    // retaining the pool here cannot form a reference cycle.
    pool: Arc<CodexProcessPool>,
    key: String,
    lease: CodexProcessPoolLease,
}

pub(crate) struct CodexPooledClient {
    pub(crate) codex_home: Option<camino::Utf8PathBuf>,
    owner: Arc<CodexProcessOwner>,
    worker: Arc<CodexWorkerHandle>,
    checkout_kind: CodexProcessCheckoutKind,
    _serialization: OwnedMutexGuard<()>,
    poisoned: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum CodexProcessPoolLease {
    Owner,
    Borrower,
}

impl CodexProcessPoolEntry {
    fn new(cwd: Utf8PathBuf, environment: ProjectCommandEnvironment) -> Self {
        Self {
            cwd,
            environment,
            owners: 0,
            borrowers: 0,
            worker: None,
        }
    }

    fn retain(&mut self, lease: CodexProcessPoolLease) {
        match lease {
            CodexProcessPoolLease::Owner => {
                self.owners = self.owners.saturating_add(1);
            }
            CodexProcessPoolLease::Borrower => {
                self.borrowers = self.borrowers.saturating_add(1);
            }
        }
    }

    fn release(&mut self, lease: CodexProcessPoolLease) -> bool {
        match lease {
            CodexProcessPoolLease::Owner => {
                self.owners = self.owners.saturating_sub(1);
            }
            CodexProcessPoolLease::Borrower => {
                self.borrowers = self.borrowers.saturating_sub(1);
            }
        }
        self.owners == 0 && self.borrowers == 0
    }
}

#[derive(Debug)]
struct CodexWorkerHandle {
    sender: mpsc::UnboundedSender<CodexWorkerCommand>,
    lock: Arc<TokioMutex<()>>,
}

type CodexWorkerReply<T> = oneshot::Sender<Result<T>>;

enum CodexWorkerCommand {
    Initialize {
        reply: CodexWorkerReply<CodexInitializeInfo>,
    },
    ReadAccount {
        refresh_token: bool,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ReadRateLimits {
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ConsumeResetCredit {
        credit_id: String,
        idempotency_key: Uuid,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ListModels {
        include_hidden: bool,
        limit: Option<u64>,
        cursor: Option<String>,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ThreadStart {
        params: Value,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ThreadResume {
        params: Value,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    ThreadRead {
        thread_id: String,
        timeout: Duration,
        pending: Option<PendingThreadRead>,
        yield_on: fn(&CodexAppServerMessage) -> bool,
        reply: CodexWorkerReply<CodexAppServerResponseWithInterleaved>,
    },
    ThreadUnsubscribe {
        thread_id: String,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    CompactStart {
        thread_id: String,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    TurnStart {
        params: Value,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    TurnInterrupt {
        thread_id: String,
        turn_id: String,
        timeout: Duration,
        reply: CodexWorkerReply<Value>,
    },
    BeginTurnSteer {
        thread_id: String,
        turn_id: String,
        input: Vec<Value>,
        reply: CodexWorkerReply<u64>,
    },
    BeginTurnInterrupt {
        thread_id: String,
        turn_id: String,
        reply: CodexWorkerReply<u64>,
    },
    ReadMessage {
        timeout: Duration,
        reply: CodexWorkerReply<Option<CodexAppServerMessage>>,
    },
    RespondResult {
        id: Value,
        result: Value,
        reply: CodexWorkerReply<()>,
    },
    RespondUnsupported {
        id: Value,
        method: String,
        reply: CodexWorkerReply<()>,
    },
    TakeRawJsonl {
        reply: CodexWorkerReply<CodexAppServerRawJsonlTail>,
    },
    TakeStderr {
        reply: CodexWorkerReply<CodexAppServerStderrTail>,
    },
    ProcessInfo {
        reply: CodexWorkerReply<CodexProcessInfo>,
    },
    Shutdown {
        reply: std_mpsc::Sender<Result<CodexAppServerStderrTail>>,
    },
}

impl CodexProcessPool {
    pub(crate) fn global() -> Arc<Self> {
        static GLOBAL: OnceLock<Arc<CodexProcessPool>> = OnceLock::new();
        GLOBAL.get_or_init(Self::new).clone()
    }

    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(BTreeMap::new()),
            instance_id: Uuid::new_v4(),
        })
    }

    #[cfg(test)]
    pub(crate) fn acquire_owner(
        self: &Arc<Self>,
        cwd: &Utf8Path,
    ) -> Result<Arc<CodexProcessOwner>> {
        self.acquire_owner_with_environment(cwd, ProjectCommandEnvironment::default())
    }

    pub(crate) fn acquire_owner_with_environment(
        self: &Arc<Self>,
        cwd: &Utf8Path,
        environment: ProjectCommandEnvironment,
    ) -> Result<Arc<CodexProcessOwner>> {
        self.retain_entry(cwd, environment, CodexProcessPoolLease::Owner)
    }

    fn retain_entry(
        self: &Arc<Self>,
        cwd: &Utf8Path,
        environment: ProjectCommandEnvironment,
        lease: CodexProcessPoolLease,
    ) -> Result<Arc<CodexProcessOwner>> {
        let normalized = normalize_codex_process_cwd(cwd)?;
        let key = codex_process_key_for_normalized_with_environment(&normalized, &environment);
        self.inner
            .lock()
            .expect("codex process pool lock")
            .entry(key.clone())
            .or_insert_with(|| CodexProcessPoolEntry::new(normalized, environment))
            .retain(lease);
        Ok(Arc::new(CodexProcessOwner {
            pool: self.clone(),
            key,
            lease,
        }))
    }

    async fn checkout_owned(
        self: &Arc<Self>,
        owner: Arc<CodexProcessOwner>,
    ) -> Result<CodexPooledClient> {
        let (worker, serialization) = self.checkout_current_worker(&owner.key).await?;
        Ok(CodexPooledClient {
            codex_home: None,
            owner,
            worker: worker.handle,
            checkout_kind: worker.kind,
            _serialization: serialization,
            poisoned: None,
        })
    }

    pub(crate) async fn borrow(self: &Arc<Self>, cwd: &Utf8Path) -> Result<CodexPooledClient> {
        self.borrow_with_environment(cwd, ProjectCommandEnvironment::default())
            .await
    }

    pub(crate) async fn borrow_with_environment(
        self: &Arc<Self>,
        cwd: &Utf8Path,
        environment: ProjectCommandEnvironment,
    ) -> Result<CodexPooledClient> {
        // Own the counted lease before waiting so cancellation releases it too.
        let borrower = self.retain_entry(cwd, environment, CodexProcessPoolLease::Borrower)?;
        self.checkout_owned(borrower).await
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CodexProcessPoolStats {
        let entries = self.inner.lock().expect("codex process pool lock");
        CodexProcessPoolStats {
            entries: entries.len(),
            live_workers: entries
                .values()
                .filter(|entry| entry.worker.is_some())
                .count(),
            owners: entries.values().map(|entry| entry.owners).sum(),
            borrowers: entries.values().map(|entry| entry.borrowers).sum(),
        }
    }

    fn ensure_worker_locked(
        &self,
        key: &str,
        entry: &mut CodexProcessPoolEntry,
    ) -> Result<CodexWorkerCheckout> {
        if let Some(worker) = entry.worker.as_ref() {
            return Ok(CodexWorkerCheckout {
                handle: worker.clone(),
                kind: CodexProcessCheckoutKind::Reused,
            });
        }
        let info = CodexProcessInfo {
            key: key.to_owned(),
            cwd: entry.cwd.clone(),
            environment: entry.environment.clone(),
            pid: None,
            pool_instance_id: self.instance_id,
        };
        let worker = CodexWorkerHandle::spawn(info)?;
        entry.worker = Some(worker.clone());
        Ok(CodexWorkerCheckout {
            handle: worker,
            kind: CodexProcessCheckoutKind::Spawned,
        })
    }

    fn evict_worker(&self, key: &str, worker: &Arc<CodexWorkerHandle>) {
        let shutdown = {
            let mut entries = self.inner.lock().expect("codex process pool lock");
            let Some(entry) = entries.get_mut(key) else {
                return;
            };
            if entry
                .worker
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, worker))
            {
                entry.worker.take()
            } else {
                None
            }
        };
        if let Some(worker) = shutdown {
            worker.shutdown_detached();
        }
    }

    fn shutdown_owner_worker(&self, key: &str) -> Result<CodexAppServerStderrTail> {
        let shutdown = {
            let mut entries = self.inner.lock().expect("codex process pool lock");
            entries.get_mut(key).and_then(|entry| entry.worker.take())
        };
        match shutdown {
            Some(worker) => worker.shutdown_blocking(),
            None => Ok(CodexAppServerStderrTail::default()),
        }
    }

    fn release_entry(&self, key: &str, lease: CodexProcessPoolLease) {
        let shutdown = {
            let mut entries = self.inner.lock().expect("codex process pool lock");
            let Some(entry) = entries.get_mut(key) else {
                return;
            };
            if entry.release(lease) {
                entries.remove(key).and_then(|entry| entry.worker)
            } else {
                None
            }
        };
        if let Some(worker) = shutdown
            && let Err(error) = worker.shutdown_blocking()
        {
            tracing::error!(error = %error, "Codex worker shutdown failed");
        }
    }

    async fn checkout_current_worker(
        self: &Arc<Self>,
        key: &str,
    ) -> Result<(CodexWorkerCheckout, OwnedMutexGuard<()>)> {
        loop {
            let worker = {
                let mut entries = self.inner.lock().expect("codex process pool lock");
                let entry = entries.get_mut(key).ok_or_else(|| {
                    anyhow!("codex process pool entry disappeared during checkout")
                })?;
                self.ensure_worker_locked(key, entry)?
            };
            let serialization = worker.handle.lock.clone().lock_owned().await;
            if self.worker_is_current(key, &worker.handle)? {
                return Ok((worker, serialization));
            }
        }
    }

    fn worker_is_current(&self, key: &str, worker: &Arc<CodexWorkerHandle>) -> Result<bool> {
        let entries = self.inner.lock().expect("codex process pool lock");
        let entry = entries
            .get(key)
            .ok_or_else(|| anyhow!("codex process pool entry disappeared during checkout"))?;
        Ok(entry
            .worker
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, worker)))
    }
}

#[derive(Debug)]
struct CodexWorkerCheckout {
    handle: Arc<CodexWorkerHandle>,
    kind: CodexProcessCheckoutKind,
}

impl CodexProcessOwner {
    pub(crate) async fn checkout(self: &Arc<Self>) -> Result<CodexPooledClient> {
        self.pool.checkout_owned(self.clone()).await
    }

    pub(crate) fn shutdown_worker(&self) -> Result<()> {
        self.pool.shutdown_owner_worker(&self.key).map(drop)
    }

    pub(crate) fn release_detached(self: Arc<Self>) {
        // Dropping the last owner waits for app-server shutdown.
        thread::spawn(move || drop(self));
    }
}

impl Drop for CodexProcessOwner {
    fn drop(&mut self) {
        self.pool.release_entry(&self.key, self.lease);
    }
}

impl CodexPooledClient {
    pub(crate) fn checkout_kind(&self) -> CodexProcessCheckoutKind {
        self.checkout_kind
    }

    pub(crate) async fn initialize(&mut self) -> Result<CodexInitializeInfo> {
        let info = self
            .call(|reply| CodexWorkerCommand::Initialize { reply })
            .await?;
        self.codex_home.clone_from(&info.codex_home);
        Ok(info)
    }

    pub(crate) async fn read_account(
        &mut self,
        refresh_token: bool,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ReadAccount {
            refresh_token,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn read_rate_limits(&mut self, timeout: Duration) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ReadRateLimits { timeout, reply })
            .await
    }

    pub(crate) async fn consume_reset_credit(
        &mut self,
        credit_id: String,
        idempotency_key: Uuid,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ConsumeResetCredit {
            credit_id,
            idempotency_key,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn list_models(
        &mut self,
        include_hidden: bool,
        limit: Option<u64>,
        cursor: Option<&str>,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ListModels {
            include_hidden,
            limit,
            cursor: cursor.map(str::to_owned),
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn thread_start(&mut self, params: Value, timeout: Duration) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ThreadStart {
            params,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn thread_resume(
        &mut self,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ThreadResume {
            params,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn thread_read(
        &mut self,
        thread_id: &str,
        timeout: Duration,
        pending: Option<PendingThreadRead>,
        yield_on: fn(&CodexAppServerMessage) -> bool,
    ) -> Result<CodexAppServerResponseWithInterleaved> {
        self.call_with_fatal_policy(
            |reply| CodexWorkerCommand::ThreadRead {
                thread_id: thread_id.to_owned(),
                timeout,
                pending,
                yield_on,
                reply,
            },
            codex_thread_read_error_is_fatal,
        )
        .await
    }

    pub(crate) async fn thread_unsubscribe(
        &mut self,
        thread_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::ThreadUnsubscribe {
            thread_id: thread_id.to_owned(),
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn compact_start(
        &mut self,
        thread_id: String,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::CompactStart {
            thread_id,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn turn_start(&mut self, params: Value, timeout: Duration) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::TurnStart {
            params,
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn turn_interrupt(
        &mut self,
        thread_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.call(|reply| CodexWorkerCommand::TurnInterrupt {
            thread_id: thread_id.to_owned(),
            turn_id: turn_id.to_owned(),
            timeout,
            reply,
        })
        .await
    }

    pub(crate) async fn begin_turn_steer(
        &mut self,
        thread_id: &str,
        turn_id: &str,
        input: Vec<Value>,
    ) -> Result<u64> {
        self.call(|reply| CodexWorkerCommand::BeginTurnSteer {
            thread_id: thread_id.to_owned(),
            turn_id: turn_id.to_owned(),
            input,
            reply,
        })
        .await
    }

    pub(crate) async fn begin_turn_interrupt(
        &mut self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<u64> {
        self.call(|reply| CodexWorkerCommand::BeginTurnInterrupt {
            thread_id: thread_id.to_owned(),
            turn_id: turn_id.to_owned(),
            reply,
        })
        .await
    }

    pub(crate) async fn read_message(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<CodexAppServerMessage>> {
        self.call(|reply| CodexWorkerCommand::ReadMessage { timeout, reply })
            .await
    }

    pub(crate) async fn respond_result(&mut self, id: &Value, result: Value) -> Result<()> {
        self.call(|reply| CodexWorkerCommand::RespondResult {
            id: id.clone(),
            result,
            reply,
        })
        .await
    }

    pub(crate) async fn respond_unsupported(&mut self, id: &Value, method: &str) -> Result<()> {
        self.call(|reply| CodexWorkerCommand::RespondUnsupported {
            id: id.clone(),
            method: method.to_owned(),
            reply,
        })
        .await
    }

    pub(crate) async fn take_raw_jsonl(&mut self) -> Result<CodexAppServerRawJsonlTail> {
        self.call(|reply| CodexWorkerCommand::TakeRawJsonl { reply })
            .await
    }

    pub(crate) async fn take_stderr(&mut self) -> Result<CodexAppServerStderrTail> {
        self.call(|reply| CodexWorkerCommand::TakeStderr { reply })
            .await
    }

    pub(crate) async fn process_info(&mut self) -> Result<CodexProcessInfo> {
        self.call(|reply| CodexWorkerCommand::ProcessInfo { reply })
            .await
    }

    pub(crate) fn evict(&self) {
        self.owner.pool.evict_worker(&self.owner.key, &self.worker);
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        self.poisoned.is_some()
    }

    pub(crate) async fn restart(&mut self) -> Result<()> {
        self.evict();
        *self = self.owner.checkout().await?;
        self.initialize().await?;
        Ok(())
    }

    async fn call<T>(
        &mut self,
        command: impl FnOnce(CodexWorkerReply<T>) -> CodexWorkerCommand,
    ) -> Result<T> {
        self.call_with_fatal_policy(command, codex_process_error_is_fatal)
            .await
    }

    async fn call_with_fatal_policy<T>(
        &mut self,
        command: impl FnOnce(CodexWorkerReply<T>) -> CodexWorkerCommand,
        error_is_fatal: fn(&anyhow::Error) -> bool,
    ) -> Result<T> {
        if let Some(message) = &self.poisoned {
            return Err(anyhow!("{message}"));
        }
        let result = self.worker.call(command).await;
        if result.as_ref().err().is_some_and(error_is_fatal) {
            self.evict();
            self.poisoned = Some(match &result {
                Err(error) => {
                    format!(
                        "Codex app-server worker was evicted after a fatal error: {}",
                        codex_app_server_bounded_fatal_text(
                            "Codex app-server fatal error",
                            &format!("{error:#}")
                        )
                    )
                }
                Ok(_) => "Codex app-server worker was evicted after a fatal error".to_owned(),
            });
        }
        result
    }
}

impl CodexWorkerHandle {
    fn spawn(info: CodexProcessInfo) -> Result<Arc<Self>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let (startup_sender, startup_receiver) = std_mpsc::channel();
        let thread_name = format!("forgra-codex-{}", info.pool_instance_id);
        let handle = Arc::new(Self {
            sender,
            lock: Arc::new(TokioMutex::new(())),
        });
        thread::Builder::new()
            .name(thread_name)
            .spawn(move || run_codex_worker(info, receiver, startup_sender))
            .context("starting Codex app-server worker")?;
        match startup_receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(anyhow!("starting Codex worker runtime failed: {error}"));
            }
            Err(_) => {
                return Err(anyhow!("Codex app-server worker stopped during startup"));
            }
        }
        Ok(handle)
    }

    async fn call<T>(
        &self,
        command: impl FnOnce(CodexWorkerReply<T>) -> CodexWorkerCommand,
    ) -> Result<T> {
        let (reply, receiver) = oneshot::channel();
        self.sender
            .send(command(reply))
            .map_err(|_| anyhow!("Codex app-server worker stopped"))?;
        receiver
            .await
            .map_err(|_| anyhow!("Codex app-server worker stopped"))?
    }

    fn shutdown_detached(&self) {
        let (reply, _receiver) = std_mpsc::channel();
        let _ = self.sender.send(CodexWorkerCommand::Shutdown { reply });
    }

    fn shutdown_blocking(&self) -> Result<CodexAppServerStderrTail> {
        let (reply, receiver) = std_mpsc::channel();
        if self
            .sender
            .send(CodexWorkerCommand::Shutdown { reply })
            .is_err()
        {
            return Err(anyhow!("Codex app-server worker stopped before shutdown"));
        }
        receiver
            .recv_timeout(CODEX_APP_SERVER_SHUTDOWN_TIMEOUT + CODEX_WORKER_SHUTDOWN_REPLY_GRACE)
            .map_err(|error| anyhow!("Codex app-server worker shutdown did not finish: {error}"))?
    }
}

fn run_codex_worker(
    info: CodexProcessInfo,
    mut receiver: mpsc::UnboundedReceiver<CodexWorkerCommand>,
    startup: std_mpsc::Sender<std::io::Result<()>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = startup.send(Err(error));
            return;
        }
    };
    if startup.send(Ok(())).is_err() {
        return;
    }
    runtime.block_on(async move {
        let mut worker = CodexWorker::new(info);
        // Keep the current-thread runtime polling the stderr reader between commands.
        while let Some(command) = receiver.recv().await {
            let shutdown = matches!(command, CodexWorkerCommand::Shutdown { .. });
            worker.handle(command).await;
            if shutdown {
                break;
            }
        }
    });
}

struct CodexWorker {
    info: CodexProcessInfo,
    client: Option<CodexAppServerClient>,
    initialize_info: Option<CodexInitializeInfo>,
}

impl CodexWorker {
    fn new(info: CodexProcessInfo) -> Self {
        Self {
            info,
            client: None,
            initialize_info: None,
        }
    }

    async fn handle(&mut self, command: CodexWorkerCommand) {
        match command {
            CodexWorkerCommand::Initialize { reply } => {
                let result = self.initialize().await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ReadAccount {
                refresh_token,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .read_account(refresh_token, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ReadRateLimits { timeout, reply } => {
                let result =
                    async { self.client_mut().await?.read_rate_limits(timeout).await }.await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ConsumeResetCredit {
                credit_id,
                idempotency_key,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .consume_reset_credit(&credit_id, idempotency_key, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ListModels {
                include_hidden,
                limit,
                cursor,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .list_models(include_hidden, limit, cursor.as_deref(), timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ThreadStart {
                params,
                timeout,
                reply,
            } => {
                let result =
                    async { self.client_mut().await?.thread_start(params, timeout).await }.await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ThreadResume {
                params,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .thread_resume(params, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ThreadRead {
                thread_id,
                timeout,
                pending,
                yield_on,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .thread_read(&thread_id, timeout, pending, yield_on)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ThreadUnsubscribe {
                thread_id,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .thread_unsubscribe(&thread_id, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::CompactStart {
                thread_id,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .compact_start(thread_id, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::TurnStart {
                params,
                timeout,
                reply,
            } => {
                let result =
                    async { self.client_mut().await?.turn_start(params, timeout).await }.await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::TurnInterrupt {
                thread_id,
                turn_id,
                timeout,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .turn_interrupt(&thread_id, &turn_id, timeout)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::BeginTurnSteer {
                thread_id,
                turn_id,
                input,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .begin_turn_steer(&thread_id, &turn_id, input)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::BeginTurnInterrupt {
                thread_id,
                turn_id,
                reply,
            } => {
                let result = async {
                    self.client_mut()
                        .await?
                        .begin_turn_interrupt(&thread_id, &turn_id)
                        .await
                }
                .await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ReadMessage { timeout, reply } => {
                let result = self.read_message(timeout).await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::RespondResult { id, result, reply } => {
                let result = self.respond_result(id, result).await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::RespondUnsupported { id, method, reply } => {
                let result = self.respond_unsupported(id, method).await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::TakeRawJsonl { reply } => {
                let result = self.take_raw_jsonl().await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::TakeStderr { reply } => {
                let result = self.take_stderr().await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::ProcessInfo { reply } => {
                let result = self.process_info().await;
                send_worker_reply(reply, result);
            }
            CodexWorkerCommand::Shutdown { reply } => {
                let result = self.shutdown().await;
                let _ = reply.send(result);
            }
        }
    }

    async fn initialize(&mut self) -> Result<CodexInitializeInfo> {
        if let Some(info) = &self.initialize_info {
            return Ok(info.clone());
        }
        let info = self.client_mut().await?.initialize().await?;
        self.initialize_info = Some(info.clone());
        Ok(info)
    }

    async fn client_mut(&mut self) -> Result<&mut CodexAppServerClient> {
        if self.client.is_none() {
            self.client = Some(
                CodexAppServerClient::spawn_in_with_environment(
                    self.info.cwd.as_std_path(),
                    &self.info.environment,
                )
                .await?,
            );
        }
        self.client
            .as_mut()
            .ok_or_else(|| anyhow!("Codex app-server client unavailable"))
    }

    async fn read_message(&mut self, timeout: Duration) -> Result<Option<CodexAppServerMessage>> {
        let client = self.client_mut().await?;
        match tokio::time::timeout(timeout, client.read_message()).await {
            Ok(message) => message.map(Some),
            Err(_) => Ok(None),
        }
    }

    async fn respond_result(&mut self, id: Value, result: Value) -> Result<()> {
        self.client_mut().await?.respond_result(&id, result).await
    }

    async fn respond_unsupported(&mut self, id: Value, method: String) -> Result<()> {
        self.client_mut()
            .await?
            .respond_unsupported(&id, &method)
            .await
    }

    async fn take_raw_jsonl(&mut self) -> Result<CodexAppServerRawJsonlTail> {
        Ok(self.client_mut().await?.take_raw_jsonl())
    }

    async fn take_stderr(&mut self) -> Result<CodexAppServerStderrTail> {
        tokio::task::yield_now().await;
        Ok(self.client_mut().await?.take_stderr())
    }

    async fn process_info(&mut self) -> Result<CodexProcessInfo> {
        let mut info = self.info.clone();
        info.pid = self.client_mut().await?.process_id();
        Ok(info)
    }

    async fn shutdown(&mut self) -> Result<CodexAppServerStderrTail> {
        self.initialize_info = None;
        match self.client.take() {
            Some(client) => client.shutdown().await,
            None => Ok(CodexAppServerStderrTail::default()),
        }
    }
}

fn send_worker_reply<T>(reply: CodexWorkerReply<T>, result: Result<T>) {
    let _ = reply.send(result);
}

pub(crate) fn normalize_codex_process_cwd(cwd: &Utf8Path) -> Result<Utf8PathBuf> {
    normalize_existing_dir(cwd, "Codex process cwd")
}

#[cfg(test)]
pub(crate) fn codex_process_key_for_normalized(cwd: &Utf8Path) -> String {
    codex_process_key_for_normalized_with_environment(cwd, &ProjectCommandEnvironment::default())
}

pub(crate) fn codex_process_key_for_normalized_with_environment(
    cwd: &Utf8Path,
    environment: &ProjectCommandEnvironment,
) -> String {
    let key = cwd.to_string();
    let key = {
        #[cfg(windows)]
        {
            key.replace('\\', "/").to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            key
        }
    };
    if let Some(fingerprint) = environment.fingerprint() {
        format!("{key}#env={fingerprint}")
    } else {
        key
    }
}

pub(crate) fn codex_process_log_line(
    action: CodexProcessCheckoutKind,
    info: &CodexProcessInfo,
) -> String {
    format!(
        "Codex app-server process {}: key={} cwd={} env={} pid={} pool={}\n",
        action.label(),
        info.key,
        info.cwd,
        info.environment.fingerprint().unwrap_or("default"),
        info.pid
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "unknown".to_owned()),
        info.pool_instance_id
    )
}

fn codex_process_error_is_fatal(error: &anyhow::Error) -> bool {
    if error
        .downcast_ref::<CodexAppServerMethodTimeout>()
        .is_some()
        || error
            .downcast_ref::<CodexAppServerInterleavedError>()
            .is_some_and(CodexAppServerInterleavedError::timed_out_request)
    {
        return true;
    }
    let text = format!("{error:#}").to_ascii_lowercase();
    text.contains("app-server exited")
        || text.contains("broken pipe")
        || text.contains("pipe is being closed")
        || text.contains("worker stopped")
}

fn codex_thread_read_error_is_fatal(error: &anyhow::Error) -> bool {
    if error
        .downcast_ref::<CodexAppServerInterleavedError>()
        .is_some_and(CodexAppServerInterleavedError::timed_out_thread_read_with_recoverable_request)
    {
        return false;
    }
    codex_process_error_is_fatal(error)
}

#[cfg(test)]
pub(crate) use tests::CodexAppServerShim;

#[cfg(test)]
mod tests {
    use std::env;
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::MutexGuard;
    use std::time::Instant;

    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    use super::*;
    use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;
    use crate::test_support::ENV_LOCK;

    const DELAYED_CODEX_APP_SERVER_SOURCE: &str = r#"
use std::env;
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::thread;
use std::time::Duration;

const LARGE_DIAGNOSTIC_SIZE: usize = 1024 * 1024 + 8192;

fn json_string(value: &str) -> String {
    let mut escaped = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => escaped.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

fn json_field_string(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{}\":\"", field);
    let start = line.find(&marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn acp_config_options(model: &str, effort: &str) -> String {
    format!(
        "[{{\"id\":\"model\",\"category\":\"model\",\"type\":\"select\",\"currentValue\":{},\"options\":[{{\"value\":\"gemini-4-neon\",\"name\":\"Gemini Neon\"}},{{\"value\":\"gemini-4-helium\",\"name\":\"Gemini Helium\"}},{{\"value\":\"gemini-4-hydrogen\",\"name\":\"Gemini Hydrogen\"}},{{\"value\":\"gemini-4-carbon\",\"name\":\"Gemini Carbon\"}},{{\"value\":\"gemini-4-argon\",\"name\":\"Gemini Argon\"}}]}},{{\"id\":\"thought_level\",\"category\":\"thought_level\",\"type\":\"select\",\"currentValue\":{},\"options\":[{{\"value\":\"low\",\"name\":\"Low\"}},{{\"value\":\"medium\",\"name\":\"Medium\"}},{{\"value\":\"high\",\"name\":\"High\"}},{{\"value\":\"xhigh\",\"name\":\"XHigh\"}}]}}]",
        json_string(model),
        json_string(effort)
    )
}

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let ask = env::var("FORGRA_CODEX_PROCESS_POOL_MODE").as_deref()==Ok("ask-chat");
    let review_test = ask && std::path::Path::new("review-test").exists();
    let proposal_test = ask && std::path::Path::new("proposal-test").exists();
    let approval_test = ask && std::path::Path::new("approval-test").exists();
    let full_review = review_test && std::path::Path::new("full-review").exists();
    let copilot=ask && args.starts_with(&["--acp".into(),"--stdio".into()]);
    let acp = ask && (((full_review || approval_test) && args==["acp","--dangerously-skip-permissions"]) || args==["acp","--sandbox"] || ((review_test || proposal_test || approval_test || std::path::Path::new("image-output").exists()) && args==["acp"]));
    if !acp && !copilot && (args.len() != 2 || args[0] != "app-server" || args[1] != "--stdio") {
        std::process::exit(2);
    }
    let mode = env::var("FORGRA_CODEX_PROCESS_POOL_MODE").unwrap_or_else(|_| "default".to_owned());

    let record_path = env::var("FORGRA_CODEX_PROCESS_POOL_RECORD")
        .expect("FORGRA_CODEX_PROCESS_POOL_RECORD");
    let mut record = OpenOptions::new()
        .create(true)
        .append(true)
        .open(record_path)
        .expect("open process record");
    writeln!(record, "spawned").expect("record process");

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut pending_thread_read_id: Option<String> = None;
    let mut pending_ask = None::<String>;
    let mut loaded_settings = None;
    let mut first_steer = None::<String>;
    let mut acp_model = "gemini-4-neon".to_owned();
    let mut acp_effort = "high".to_owned();
    for line in stdin.lock().lines() {
        let line = line.expect("read stdin");
        if full_review && line.contains("\"id\":\"review-permission\"") {
            assert!(line.contains("\"optionId\":\"once\""));
            write_response(&mut stdout, &pending_ask.take().unwrap(), "{\"stopReason\":\"end_turn\"}");
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"native-denial\"") {
            assert!(line.contains("\"decision\":\"decline\"") || line.contains("\"permissions\":{}"));
            stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"No edits\"}]}}}\n").unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"cleanup\"") {
            assert!(line.contains("\"decision\":\"accept\""));
            stdout.write_all(b"{\"method\":\"item/commandExecution/outputDelta\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"delta\":\"cleanup-output\"}}\n").unwrap();
            stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"item\":{\"type\":\"commandExecution\",\"id\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\",\"status\":\"completed\",\"exitCode\":0}}}\n").unwrap();
            stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"total\":{\"inputTokens\":140,\"outputTokens\":11,\"cachedInputTokens\":0}}}}\n").unwrap();
            stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n").unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if ask && line.contains("\"id\":\"clarify\"") {
            if let Some(prompt_id) = pending_ask.take() {
                stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Final answer\"}}}}\n").unwrap();
                write_response(&mut stdout, &prompt_id, "{\"stopReason\":\"end_turn\"}");
            } else {
                stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"agentMessage\",\"text\":\"Final answer\"}}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n").unwrap();
            }
            stdout.flush().unwrap();
            continue;
        }
        if line.contains("\"id\":\"question_fake\"") && line.contains("\"result\"") {
            if let Some(thread_read_id) = pending_thread_read_id.take() {
                write_response(
                    &mut stdout,
                    &thread_read_id,
                    "{\"thread\":{\"id\":\"thread_fake\",\"status\":{\"type\":\"active\"}}}",
                );
            }
            stdout.flush().expect("flush stdout");
            continue;
        }
        let Some(method) = json_method(&line) else {
            continue;
        };
        let Some(id) = json_id(&line) else {
            continue;
        };
        if ask {
            let mut log=OpenOptions::new().append(true).create(true).open("requests.jsonl").unwrap();
            writeln!(log,"{line}").unwrap();
            if acp {
                match method.as_str() {
                    "session/set_config_option" => {
                        let value = json_field_string(&line, "value").unwrap_or_default();
                        if line.contains("\"configId\":\"model\"") {
                            acp_model = value;
                        } else if line.contains("\"configId\":\"thought_level\"") {
                            acp_effort = value;
                        }
                        let result = format!(
                            "{{\"configOptions\":{}}}",
                            acp_config_options(&acp_model, &acp_effort)
                        );
                        write_response(&mut stdout, &id, &result);
                        stdout.flush().unwrap();
                        continue;
                    }
                    "session/new" | "session/resume" if !line.contains("expired") => {
                        let modes = if approval_test {
                            "{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"auto\"},{\"id\":\"default\"}]}"
                        } else if proposal_test {
                            "{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"default\"}]}"
                        } else if std::path::Path::new("plan-mode").exists() {
                            "{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"}]}"
                        } else {
                            "{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"default\"}]}"
                        };
                        let result = format!(
                            "{{\"sessionId\":\"saved\",\"modes\":{},\"configOptions\":{}}}",
                            modes,
                            acp_config_options(&acp_model, &acp_effort)
                        );
                        write_response(&mut stdout, &id, &result);
                        if method == "session/resume" && std::path::Path::new("advertise-compact").exists() {
                            stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"available_commands_update\",\"availableCommands\":[{\"name\":\"compact\"}]}}}\n").unwrap();
                        }
                        stdout.flush().unwrap();
                        continue;
                    }
                    _ => {}
                }
            }
            let reply=match method.as_str() {
                "initialize" if copilot=>"{\"agentInfo\": {\"name\": \"Copilot\", \"version\": \"1.0.129\"}, \"protocolVersion\": 1, \"agentCapabilities\": {\"loadSession\": true, \"promptCapabilities\": {\"image\": true}}, \"_meta\": {\"github.com/copilot\": {\"approveReadOnlyShellCommands\": false}}}",
                "session/new"|"session/load"|"session/set_config_option" if copilot=>"{\"sessionId\": \"saved\", \"configOptions\": [{\"id\": \"mode\", \"currentValue\": \"https://agentclientprotocol.com/protocol/session-modes#agent\"}, {\"id\": \"model\", \"currentValue\": \"fixture\", \"options\": [{\"value\": \"fixture\", \"name\": \"Fixture\", \"_meta\": {\"supportsVision\": true}}]}, {\"id\": \"allow_all\", \"currentValue\": \"off\"}]}",
                "initialize" if args[0]=="acp"=>"{\"protocolVersion\":1,\"agentCapabilities\":{\"sessionCapabilities\":{\"resume\":{}}}}",
                "thread/start"|"thread/resume" if std::path::Path::new("native-policy").exists()=>{
                    let mode=std::fs::read_to_string("native-policy").unwrap();
                    let cwd=json_string(env::current_dir().unwrap().to_str().unwrap());
                    let requested=(line.contains("auto_review"),line.contains("read-only"));
                    if requested.0 && mode=="timeout" {
                        continue;
                    }else if requested.0 && mode=="reject"{
                        writeln!(stdout,"{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported reviewer\"}}}}").unwrap();
                    }else{
                        if method=="thread/start"{loaded_settings=None;}
                        let (native,read_only)=*loaded_settings.get_or_insert((requested.0 && mode!="missing",requested.1));
                        let reviewer=if native{"auto_review"}else{"user"};
                        let network=mode=="unsafe";
                        let sandbox=if read_only{"readOnly"}else{"workspaceWrite"};
                        let root=if mode=="other-root"{"\"elsewhere\""}else{&cwd};
                        let roots=if mode=="no-roots" {String::new()} else {format!(",\"runtimeWorkspaceRoots\":[{root}]")};
                        let policy=if mode=="no-policy" {""} else {",\"approvalPolicy\":\"on-request\""};
                        let reviewer=if mode=="no-reviewer" {String::new()} else {format!(",\"approvalsReviewer\":\"{reviewer}\"")};
                        let sandbox=if mode=="no-sandbox" {String::new()} else {format!(",\"sandbox\":{{\"type\":\"{sandbox}\",\"networkAccess\":{network},\"writableRoots\":[]}}")};
                        write_response(&mut stdout,&id,&format!("{{\"thread\":{{\"id\":\"saved\",\"cwd\":{cwd}}},\"cwd\":{cwd}{roots}{policy}{reviewer}{sandbox}}}"));
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("vanished") => return,
                "thread/start" | "thread/resume" if line.contains("reject-effort") => {
                    writeln!(stdout,"{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported effort token=hidden\"}}}}").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("reject-speed") => {
                    writeln!(stdout,"{{\"id\":{id},\"error\":{{\"code\":-32602,\"message\":\"unsupported serviceTier\"}}}}").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" if line.contains("mismatch") => {
                    let cwd = json_string(&env::current_dir().unwrap().to_string_lossy());
                    let reply = format!("{{\"cwd\":{cwd},\"thread\":{{\"id\":\"mismatch\",\"cwd\":\".forgra/worktrees/pool/released\"}}}}");
                    write_response(&mut stdout, &id, &reply);
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/resume" | "session/resume" if line.contains("expired")=>{
                    writeln!(stdout,"{{\"id\":{id},\"error\":{{\"code\":-1,\"message\":\"expired\"}}}}").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "session/set_mode" if approval_test=>{
                    let mode=json_field_string(&line,"modeId").unwrap();
                    write_response(&mut stdout,&id,&format!("{{\"currentModeId\":{}}}",json_string(&mode)));
                    stdout.flush().unwrap();
                    continue;
                }
                "session/resume" | "session/new" if proposal_test=>"{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"},{\"id\":\"default\"}]}}",
                "session/set_mode" if proposal_test=>"{\"currentModeId\":\"default\"}",
                "session/resume" | "session/new" if std::path::Path::new("plan-mode").exists()=>"{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"plan\",\"availableModes\":[{\"id\":\"plan\"}]}}",
                "session/resume" | "session/new"=>"{\"sessionId\":\"saved\",\"modes\":{\"currentModeId\":\"default\",\"availableModes\":[{\"id\":\"default\"}]}}",
                "thread/compact/start"=>{
                    stdout.write_all(b"{\"method\":\"turn/started\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"compact\"}}}\n").unwrap();
                    if !std::path::Path::new("unconfirmed").exists(){
                        stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"compact\",\"item\":{\"id\":\"ctx\",\"type\":\"contextCompaction\"}}}\n").unwrap();
                    }
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"compact\",\"status\":\"completed\"}}}\n").unwrap();
                    "{}"
                }
                "thread/resume"=>{
                    let cwd=if std::path::Path::new("report-cwd").exists(){
                        format!(",\"cwd\":{}",json_string(env::current_dir().unwrap().to_str().unwrap()))
                    }else{String::new()};
                    let tier=if line.contains("ultrafast"){",\"serviceTier\":\"priority\""}else{""};
                    let policy=if line.contains("\"approvalPolicy\":\"never\""){"never"}else{"on-request"};
                    let sandbox=if line.contains("read-only"){"readOnly"}else if line.contains("danger-full-access"){"dangerFullAccess"}else{"workspaceWrite"};
                    write_response(&mut stdout,&id,&format!("{{\"thread\":{{\"id\":\"saved\"{cwd}}}{tier},\"approvalsReviewer\":\"user\",\"approvalPolicy\":\"{policy}\",\"sandbox\":{{\"type\":\"{sandbox}\"}}}}"));
                    stdout.flush().unwrap();
                    continue;
                }
                "thread/start"=>"{\"thread\":{\"id\":\"saved\"}}",
                "session/prompt" | "turn/start" if line.contains("disconnect")=>return,
                "session/prompt" if line.contains("clarification") => {
                    pending_ask = Some(id);
                    stdout.write_all(b"{\"id\":\"clarify\",\"method\":\"session/request_input\",\"params\":{\"sessionId\":\"saved\",\"message\":\"Which?\",\"requestedSchema\":{\"type\":\"object\"}}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/steer" if line.contains("ack-after-completion")=>{
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Original handoff\"}]}}}\n").unwrap();
                    write_response(&mut stdout,&id,"{\"turnId\":\"reply\"}");
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/steer" if line.contains("complete-and-close")=>{
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n").unwrap();
                    stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"agentMessage\",\"text\":\"Late reply\"}}}\n").unwrap();
                    stdout.flush().unwrap();
                    return;
                }
                "turn/steer" if line.contains("hold-first")=>{
                    first_steer=Some(id);
                    continue;
                }
                "turn/steer"=>{
                    write_response(&mut stdout,&id,"{\"turnId\":\"reply\"}");
                    if let Some(previous)=first_steer.take(){
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":100,\"outputTokens\":2,\"cachedInputTokens\":0}}}}\n").unwrap();
                        writeln!(stdout,"{{\"id\":{previous},\"error\":{{\"code\":-32600,\"message\":\"no active turn to steer\"}}}}").unwrap();
                        stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n").unwrap();
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("async-ask-probe") => {
                    write_response(&mut stdout,&id,"{\"turn\":{\"id\":\"ask-race\"}}");
                    for method in ["item/started", "item/completed"] {
                        writeln!(stdout, "{{\"method\":\"{method}\",\"params\":{{\"turnId\":\"ask-race\",\"item\":{{\"type\":\"agentMessage\",\"id\":\"eta\",\"delivery\":\"async\",\"questions\":null,\"text\":\"ETA five minutes\"}}}}}}").unwrap();
                    }
                    stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"turnId\":\"ask-race\",\"item\":{\"type\":\"agentMessage\",\"id\":\"async-ask\",\"delivery\":\"async\",\"text\":\"Which color?\",\"questions\":[{\"title\":\"Which color?\",\"options\":[\"Blue\",\"Green\"]}]}}}\n").unwrap();
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"ask-race\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"async-ask\",\"delivery\":\"async\",\"text\":\"Which color?\",\"questions\":[{\"title\":\"Which color?\",\"options\":[\"Blue\",\"Green\"]}]}]}}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("probe-async") => {
                    write_response(&mut stdout,&id,"{\"turn\":{\"id\":\"interview\"}}");
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"stale\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"stale\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}]}}}\n").unwrap();
                    stdout.write_all(b"{\"method\":\"item/started\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"interview\",\"item\":{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}}}\n").unwrap();
                    stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"interview\",\"item\":{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/interrupt" if line.contains("interview") => {
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"interview\",\"status\":\"interrupted\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"call_1\",\"delivery\":\"async\",\"phase\":\"final_answer\",\"text\":\"Which scope?\\n- Audit\\n- Fix\",\"questions\":[{\"title\":\"Which scope?\",\"options\":[\"Audit\",\"Fix\"]},{\"title\":\"Anything else?\"}]}]}}}\n").unwrap();
                    "{}"
                }
                "turn/start" if line.contains("Which scope?") => {
                    write_response(&mut stdout,&id,"{\"turn\":{\"id\":\"followup\"}}");
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"followup\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"id\":\"call_2\",\"delivery\":\"async\",\"questions\":[{\"title\":\"Ship now?\",\"options\":[\"Yes\",\"No\"]}]}]}}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/start" if line.contains("Ship now?") => {
                    write_response(&mut stdout,&id,"{\"turn\":{\"id\":\"done\"}}");
                    stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"done\",\"item\":{\"type\":\"plan\",\"text\":\"Ship it\"}}}\n").unwrap();
                    stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"saved\",\"turn\":{\"id\":\"done\",\"status\":\"completed\",\"items\":[]}}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "turn/interrupt" => {
                    stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":120,\"outputTokens\":8,\"cachedInputTokens\":0}}}}\n").unwrap();
                    "{}"
                }
                "session/prompt" if proposal_test && line.contains("probe-plan") && (!copilot || args.iter().any(|a|a=="--available-tools"))=>{
                    if copilot {assert!(args.iter().any(|a|a=="--available-tools"));}else{assert_eq!(args, ["acp","--sandbox"]);}
                    assert!(line.contains("<proposed_plan>"));
                    if line.contains("probe-plan-question") {
                        stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Which option?\"}}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"promptId\":99999,\"content\":{\"type\":\"text\",\"text\":\"<proposed_plan>old</proposed_plan>\"}}}}\n").unwrap();
                    } else {
                        stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"progress\",\"content\":{\"type\":\"text\",\"text\":\"Preparing\"}}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"proposal\",\"content\":{\"type\":\"text\",\"text\":\"<proposed_\"}}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"plan>Ship it</proposed_plan>\"}}}}\n").unwrap();
                    }
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt" if full_review && line.contains("Inspect all staged")=>{
                    assert_eq!(args, ["acp","--dangerously-skip-permissions"]);
                    pending_ask=Some(id);
                    stdout.write_all(b"{\"id\":\"review-permission\",\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"saved\",\"toolCall\":{\"kind\":\"execute\",\"title\":\"Git\",\"rawInput\":{\"CommandLine\":\"git remote -v\"}},\"options\":[{\"kind\":\"allow_once\",\"optionId\":\"once\",\"name\":\"Allow once\"},{\"kind\":\"reject_once\",\"optionId\":\"deny\",\"name\":\"Deny\"}]}}\n").unwrap();
                    stdout.flush().unwrap();
                    continue;
                }
                "session/prompt" if review_test && line.contains("Inspect all staged")=>{
                    if copilot {assert!(args.iter().any(|a|a=="--available-tools"));}else{assert_eq!(args, ["acp","--sandbox"]);}
                    stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"1. First finding\\n2. Second finding\"}}}}\n").unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt" if line.contains("probe-images") => {
                    writeln!(stdout, "{}", std::fs::read_to_string("image-output").unwrap()).unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "session/prompt"=>{
                    if approval_test { std::fs::write("approval-args",args.join(" ")).unwrap(); }
                    if !copilot && (review_test || proposal_test) { assert_eq!(args, ["acp"]); }
                    if let Ok(status) = std::fs::read_to_string("compact-status") {
                        writeln!(stdout,"{{\"method\":\"session/update\",\"params\":{{\"sessionId\":\"saved\",\"update\":{{\"sessionUpdate\":\"compaction_update\",\"status\":{},\"compactionId\":\"maintenance\"}}}}}}",json_string(&status)).unwrap();
                    }
                    stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"ACP reply\"}}}}\n").unwrap();
                    "{\"stopReason\":\"end_turn\"}"
                }
                "turn/start"=>{
                    write_response(&mut stdout,&id,"{\"turn\":{\"id\":\"reply\"}}");
                    if line.contains("probe-images") {
                        writeln!(stdout, "{}", std::fs::read_to_string("image-output").unwrap()).unwrap();
                    } else if proposal_test && line.contains("probe-plan") {
                        if line.contains("probe-plan-question") {
                            stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"thread_id\":\"old\",\"item\":{\"type\":\"plan\",\"text\":\"stale\"}}}\n").unwrap();
                            stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"turn_id\":\"old\",\"item\":{\"type\":\"plan\",\"text\":\"stale\"}}}\n").unwrap();
                            stdout.write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"Which option?\"}}\n").unwrap();
                        } else {
                            stdout.write_all(b"{\"method\":\"item/plan/delta\",\"params\":{\"delta\":\"Ship \"}}\n").unwrap();
                            stdout.write_all(b"{\"method\":\"item/plan/delta\",\"params\":{\"delta\":\"draft\"}}\n").unwrap();
                            stdout.write_all(b"{\"method\":\"item/completed\",\"params\":{\"item\":{\"type\":\"plan\",\"text\":\"Ship it\"}}}\n").unwrap();
                        }
                        stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\"}}}\n").unwrap();
                    } else if review_test && line.contains("Inspect all staged") {
                        stdout.write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"1. First finding\\n2. Second finding\"}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"1. First finding\\n2. Second finding\"}]}}}\n").unwrap();
                    } else if line.contains("native-denial") {
                        if line.contains("auto_review") {
                            stdout.write_all(b"{\"id\":\"native-denial\",\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cmd\",\"command\":\"git status\"}}\n").unwrap();
                        } else {
                            stdout.write_all(b"{\"id\":\"native-denial\",\"method\":\"item/permissions/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"write\",\"permissions\":{\"fileSystem\":{\"write\":[\"file.txt\"]}}}}\n").unwrap();
                        }
                    } else if line.contains("cleanup-test") {
                        if line.contains("cleanup-test-id-only") {
                            stdout.write_all(b"{\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"reason\":\"cleanup-reason\"},\"id\":\"cleanup\"}\n").unwrap();
                        } else {
                            stdout.write_all(b"{\"method\":\"item/started\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"item\":{\"type\":\"commandExecution\",\"id\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\"}}}\n").unwrap();
                            stdout.write_all(b"{\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"itemId\":\"cleanup\",\"command\":\"Remove-Item scratch.tmp\",\"reason\":\"cleanup-reason\"},\"id\":\"cleanup\"}\n").unwrap();
                        }
                    } else if line.contains("clarification") {
                        stdout.write_all(b"{\"id\":\"clarify\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q\",\"question\":\"Which?\",\"options\":[]}]}}\n").unwrap();
                    } else if line.contains("interrupt-me") {
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":100,\"outputTokens\":2,\"cachedInputTokens\":0}}}}\n").unwrap();
                    } else if line.contains("terminal-only") {
                        stdout.write_all(b"{\"method\":\"turn/plan/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"plan\":[{\"step\":\"Check output\",\"status\":\"inProgress\"}]}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":80},\"modelContextWindow\":100}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/compacted\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\"}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":30},\"modelContextWindow\":100}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/settings/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"threadSettings\":{\"model\":\"another-model\"}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"reply\",\"tokenUsage\":{\"last\":{\"totalTokens\":42},\"modelContextWindow\":100}}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"turn/plan/updated\",\"params\":{\"threadId\":\"saved\",\"turnId\":\"stale\",\"plan\":[]}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/compacted\",\"params\":{\"threadId\":\"stale\",\"turnId\":\"reply\"}}\n").unwrap();
                        stdout.write_all(b"{\"method\":\"thread/tokenUsage/updated\",\"params\":{\"threadId\":\"saved\",\"tokenUsage\":{\"total\":{\"inputTokens\":140,\"outputTokens\":11,\"cachedInputTokens\":0}}}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Terminal answer\"}]}}}\n").unwrap();
                    } else {
                        stdout.write_all(b"{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"Codex reply\"}}\n{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"id\":\"reply\",\"status\":\"completed\",\"items\":[{\"type\":\"agentMessage\",\"text\":\"Codex reply\"}]}}}\n").unwrap();
                    }
                    stdout.flush().unwrap();
                    continue;
                }
                _=>"",
            };
            if !reply.is_empty(){
                write_response(&mut stdout,&id,reply);
                if method == "session/resume" && std::path::Path::new("advertise-compact").exists() {
                    stdout.write_all(b"{\"method\":\"session/update\",\"params\":{\"sessionId\":\"saved\",\"update\":{\"sessionUpdate\":\"available_commands_update\",\"availableCommands\":[{\"name\":\"compact\"}]}}}\n").unwrap();
                }
                stdout.flush().unwrap();
                continue;
            }
        }
        match method.as_str() {
            "account/read" => {
                if mode == "large-fatal-error" {
                    let noise = "fatal-error-noise"
                        .repeat(LARGE_DIAGNOSTIC_SIZE / "fatal-error-noise".len() + 1);
                    let message = format!(
                        "{} app-server exited fatal-error-tail",
                        &noise[..LARGE_DIAGNOSTIC_SIZE]
                    );
                    stdout
                        .write_all(
                            format!(
                                "{{\"id\":{},\"error\":{{\"code\":-32000,\"message\":{}}}}}\n",
                                id,
                                json_string(&message)
                            )
                            .as_bytes(),
                        )
                        .expect("write large fatal error");
                    stdout.flush().expect("flush stdout");
                    continue;
                }
                thread::sleep(Duration::from_millis(250));
                write_response(
                    &mut stdout,
                    &id,
                    "{\"account\":null,\"requiresOpenaiAuth\":false}",
                );
            }
            "initialize" => {
                write_response(
                    &mut stdout,
                    &id,
                    "{\"userAgent\":\"forgra-test\",\"codexHome\":null,\"platformFamily\":\"test\",\"platformOs\":\"test\"}",
                );
                if mode == "large-stderr" {
                    stdout.flush().unwrap();
                    while !std::path::Path::new("start-stderr").exists() {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let noise = "pooled-stderr"
                        .repeat(LARGE_DIAGNOSTIC_SIZE / "pooled-stderr".len() + 1);
                    eprint!("{}", &noise[..LARGE_DIAGNOSTIC_SIZE]);
                    eprintln!("useful stderr tail");
                    writeln!(record, "stderr written").unwrap();
                }
            }
            "account/rateLimits/read" | "account/rateLimitResetCredit/consume" if mode == "banked-reset" => {
                let mut log = OpenOptions::new().append(true).create(true).open("requests.jsonl").unwrap();
                writeln!(log, "{line}").unwrap();
                let path = if method == "account/rateLimits/read" { "limits.json" } else { "outcome.json" };
                let response = std::fs::read_to_string(path).unwrap();
                if method == "account/rateLimitResetCredit/consume" {
                    if response == "rejected" {
                        writeln!(stdout, "{{\"id\":{id},\"error\":{{\"code\":-1,\"message\":\"credit refused\"}}}}").unwrap();
                        stdout.flush().unwrap();
                        continue;
                    }
                    std::fs::copy("updated.json", "limits.json").unwrap();
                    if response == "disconnect" {
                        return;
                    }
                    if response == "timeout" {
                        continue;
                    }
                }
                write_response(&mut stdout, &id, &response);
            }
            "account/rateLimits/read" if ask => {
                write_response(&mut stdout, &id, "{\"rateLimits\":{\"primary\":{\"usedPercent\":25,\"windowDurationMins\":300}}}");
            }
            "account/rateLimits/read" => {
                write_response(&mut stdout, &id, "{\"rateLimitsByLimitId\":{}}");
            }
            "model/list" => {
                if mode == "notification-spam" {
                    for index in 0..20_000 {
                        writeln!(
                            stdout,
                            "{{\"method\":\"thread/status/changed\",\"params\":{{\"threadId\":\"thread_fake\",\"sequence\":{}}}}}",
                            index
                        )
                        .expect("write unrelated notification spam");
                    }
                } else {
                    stdout
                        .write_all(
                            b"{\"method\":\"thread/status/changed\",\"params\":{\"threadId\":\"thread_fake\"}}\n",
                        )
                        .expect("write unrelated notification");
                }
                write_response(&mut stdout, &id, "{\"models\":[]}");
            }
            "thread/read" => {
                if mode == "oversized-interleaved" {
                    let noise = "interleaved-noise"
                        .repeat(LARGE_DIAGNOSTIC_SIZE / "interleaved-noise".len() + 1);
                    writeln!(
                        stdout,
                        "{{\"method\":\"diagnostic/noise\",\"params\":{{\"message\":{}}}}}",
                        json_string(&noise[..LARGE_DIAGNOSTIC_SIZE])
                    )
                    .expect("write oversized interleaved notification");
                    stdout
                        .write_all(
                            b"{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{\"label\":\"First\",\"description\":\"first option\"},{\"label\":\"Second\",\"description\":\"second option\"}],\"isOther\":false}]}}\n",
                        )
                        .expect("write user-input request");
                    write_response(
                        &mut stdout,
                        &id,
                        "{\"thread\":{\"id\":\"thread_fake\",\"status\":{\"type\":\"active\"}}}",
                    );
                    stdout.flush().expect("flush stdout");
                    continue;
                }
                pending_thread_read_id = Some(id);
                stdout
                    .write_all(
                        b"{\"id\":\"question_fake\",\"method\":\"item/tool/requestUserInput\",\"params\":{\"questions\":[{\"id\":\"q1\",\"header\":\"Need input\",\"question\":\"Choose an answer\",\"options\":[{\"label\":\"First\",\"description\":\"first option\"},{\"label\":\"Second\",\"description\":\"second option\"}],\"isOther\":false}]}}\n",
                    )
                    .expect("write user-input request");
            }
            _ => {
                write_response(&mut stdout, &id, "{}");
            }
        }
        stdout.flush().expect("flush stdout");
    }
}

fn write_response(stdout: &mut std::io::Stdout, id: &str, result: &str) {
    stdout
        .write_all(b"{\"id\":")
        .expect("write response prefix");
    stdout.write_all(id.as_bytes()).expect("write response id");
    stdout
        .write_all(b",\"result\":")
        .expect("write response result key");
    stdout
        .write_all(result.as_bytes())
        .expect("write response result");
    stdout.write_all(b"}\n").expect("write response suffix");
}

fn json_method(line: &str) -> Option<String> {
    let marker = "\"method\":\"";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn json_id(line: &str) -> Option<String> {
    let marker = "\"id\":";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(format!("\"{}\"", &rest[..end]));
    }
    let end = rest.find(',').or_else(|| rest.find('}')).unwrap_or(rest.len());
    Some(rest[..end].trim().to_owned())
}
"#;

    #[test]
    fn chat_worktree_owner_release_returns_before_worker_shutdown_reply() {
        let temp = tempdir().unwrap();
        let pool = CodexProcessPool::new();
        let owner = pool
            .acquire_owner(Utf8Path::from_path(temp.path()).unwrap())
            .unwrap();
        let (sender, mut receiver) = mpsc::unbounded_channel();
        pool.inner
            .lock()
            .unwrap()
            .get_mut(&owner.key)
            .unwrap()
            .worker = Some(Arc::new(CodexWorkerHandle {
            sender,
            lock: Arc::new(TokioMutex::new(())),
        }));
        owner.release_detached();
        let Some(CodexWorkerCommand::Shutdown { reply }) = receiver.blocking_recv() else {
            panic!("expected shutdown command")
        };
        // A synchronous release would have timed out and dropped this receiver.
        reply.send(Ok(Default::default())).unwrap();
        assert_eq!(pool.stats().entries, 0);
    }

    #[test]
    fn explicit_worker_shutdown_propagates_reported_failure() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let worker = CodexWorkerHandle {
            sender,
            lock: Arc::new(TokioMutex::new(())),
        };
        let responder = thread::spawn(move || match receiver.blocking_recv().unwrap() {
            CodexWorkerCommand::Shutdown { reply } => {
                let _ = reply.send(Err(anyhow!("forced shutdown failure")));
            }
            _ => panic!("expected shutdown command"),
        });

        let error = worker.shutdown_blocking().unwrap_err();

        responder.join().unwrap();
        assert!(error.to_string().contains("forced shutdown failure"));
    }

    #[test]
    fn explicit_worker_shutdown_waits_for_result_after_app_server_deadline() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let worker = CodexWorkerHandle {
            sender,
            lock: Arc::new(TokioMutex::new(())),
        };
        let responder = thread::spawn(move || match receiver.blocking_recv().unwrap() {
            CodexWorkerCommand::Shutdown { reply } => {
                thread::sleep(CODEX_APP_SERVER_SHUTDOWN_TIMEOUT + Duration::from_millis(100));
                let _ = reply.send(Err(anyhow!("delayed shutdown failure")));
            }
            _ => panic!("expected shutdown command"),
        });

        let error = worker.shutdown_blocking().unwrap_err();

        responder.join().unwrap();
        assert!(error.to_string().contains("delayed shutdown failure"));
        assert!(!error.to_string().contains("timed out waiting on channel"));
    }

    pub(crate) struct CodexAppServerShim {
        _env_guard: PathEnvGuard,
        _temp: TempDir,
        record_path: PathBuf,
    }

    impl CodexAppServerShim {
        fn new_delayed_method_response() -> Self {
            Self::new_with_mode("default")
        }

        pub(crate) fn new_with_mode(mode: &'static str) -> Self {
            let temp = tempdir().unwrap();
            let executable = build_delayed_codex_executable(temp.path());
            expose_fake_codex(temp.path(), &executable);
            if mode == "ask-chat" {
                fs::copy(
                    &executable,
                    temp.path().join(format!("agy{}", env::consts::EXE_SUFFIX)),
                )
                .unwrap();
                fs::copy(
                    &executable,
                    temp.path()
                        .join(format!("copilot{}", env::consts::EXE_SUFFIX)),
                )
                .unwrap();
            }
            let record_path = temp.path().join("processes.txt");
            let env_guard = PathEnvGuard::prepend(temp.path(), &record_path, mode);

            Self {
                _env_guard: env_guard,
                _temp: temp,
                record_path,
            }
        }

        fn workdir(&self) -> Utf8PathBuf {
            let workdir = self._temp.path().join("work");
            fs::create_dir_all(&workdir).unwrap();
            let path = Utf8PathBuf::from_path_buf(workdir).unwrap();
            crate::artifacts::normalize_existing_dir(&path, "shim working directory").unwrap()
        }

        fn process_records(&self) -> Vec<String> {
            fs::read_to_string(&self.record_path)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn wait_for_process_records(&self, expected: usize) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let records = self.process_records();
                if records.len() >= expected || Instant::now() >= deadline {
                    return records;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    struct PathEnvGuard {
        _lock: MutexGuard<'static, ()>,
        originals: Vec<(&'static str, Option<OsString>)>,
    }

    impl PathEnvGuard {
        fn prepend(path: &Path, record_path: &Path, mode: &'static str) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let original_path = env::var_os("PATH");
            let mut paths = vec![path.to_path_buf()];
            if let Some(original_path) = &original_path {
                paths.extend(env::split_paths(original_path));
            }
            let joined_path = env::join_paths(paths).expect("join PATH entries");
            let originals = vec![
                #[cfg(windows)]
                ("PATHEXT", env::var_os("PATHEXT")),
                ("PATH", original_path),
                ("COPILOT_HOME", env::var_os("COPILOT_HOME")),
                (
                    "FORGRA_CODEX_PROCESS_POOL_RECORD",
                    env::var_os("FORGRA_CODEX_PROCESS_POOL_RECORD"),
                ),
                (
                    "FORGRA_CODEX_PROCESS_POOL_MODE",
                    env::var_os("FORGRA_CODEX_PROCESS_POOL_MODE"),
                ),
            ];

            // SAFETY: ENV_LOCK serializes environment mutation for tests and
            // this guard restores the original values before releasing it.
            unsafe {
                env::set_var("PATH", joined_path);
                env::set_var("COPILOT_HOME", path.join("copilot-home"));
                env::set_var("FORGRA_CODEX_PROCESS_POOL_RECORD", record_path);
                env::set_var("FORGRA_CODEX_PROCESS_POOL_MODE", mode);
            }

            #[cfg(windows)]
            {
                // SAFETY: Covered by the same serialized environment mutation.
                unsafe {
                    env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
                }
            }

            Self {
                _lock: lock,
                originals,
            }
        }
    }

    impl Drop for PathEnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.originals {
                restore_env(name, value.as_ref());
            }
        }
    }

    fn restore_env(name: &str, value: Option<&OsString>) {
        // SAFETY: PathEnvGuard holds ENV_LOCK while restoring the environment.
        unsafe {
            if let Some(value) = value {
                env::set_var(name, value);
            } else {
                env::remove_var(name);
            }
        }
    }

    fn build_delayed_codex_executable(dir: &Path) -> PathBuf {
        let source = dir.join("delayed_codex.rs");
        let executable = dir.join(format!("delayed-codex{}", env::consts::EXE_SUFFIX));
        fs::write(&source, DELAYED_CODEX_APP_SERVER_SOURCE).unwrap();

        let rustc = env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
        let output = std::process::Command::new(rustc)
            .arg("--edition=2021")
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "rustc failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        executable
    }

    fn expose_fake_codex(dir: &Path, executable: &Path) -> PathBuf {
        let shim = dir.join(format!("codex{}", env::consts::EXE_SUFFIX));
        fs::copy(executable, &shim).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = fs::metadata(&shim).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&shim, permissions).unwrap();
        }
        shim
    }

    #[test]
    fn process_key_normalization_uses_exact_directory() {
        let temp = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let child = root.join("child");
        std::fs::create_dir(&child).unwrap();

        let root_key =
            codex_process_key_for_normalized(&normalize_codex_process_cwd(&root).unwrap());
        let child_key =
            codex_process_key_for_normalized(&normalize_codex_process_cwd(&child).unwrap());

        assert_ne!(root_key, child_key);
        assert!(!root_key.trim().is_empty());
    }

    #[test]
    fn process_key_includes_project_environment_fingerprint() {
        let temp = tempdir().unwrap();
        let cwd = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let normalized = normalize_codex_process_cwd(&cwd).unwrap();
        let default_key = codex_process_key_for_normalized(&normalized);
        let env_key = codex_process_key_for_normalized_with_environment(
            &normalized,
            &ProjectCommandEnvironment::for_test_fingerprint("env-a"),
        );

        assert_ne!(default_key, env_key);
        assert!(env_key.ends_with("#env=env-a"));
    }

    #[test]
    fn owner_refcounting_does_not_spawn_until_checkout() {
        let temp = tempdir().unwrap();
        let cwd = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let pool = CodexProcessPool::new();

        let owner = pool.acquire_owner(&cwd).unwrap();
        assert_eq!(
            pool.stats(),
            CodexProcessPoolStats {
                entries: 1,
                live_workers: 0,
                owners: 1,
                borrowers: 0,
            }
        );

        let clone = owner.clone();
        drop(owner);
        assert_eq!(pool.stats().owners, 1);
        drop(clone);
        assert_eq!(
            pool.stats(),
            CodexProcessPoolStats {
                entries: 0,
                live_workers: 0,
                owners: 0,
                borrowers: 0,
            }
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn owned_checkout_release_removes_idle_worker() {
        let temp = tempdir().unwrap();
        let cwd = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let client = pool.checkout_owned(owner.clone()).await.unwrap();
        assert_eq!(pool.stats().live_workers, 1);

        drop(owner);
        assert_eq!(pool.stats().entries, 1);
        drop(client);

        assert_eq!(
            pool.stats(),
            CodexProcessPoolStats {
                entries: 0,
                live_workers: 0,
                owners: 0,
                borrowers: 0,
            }
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn same_key_checkout_serializes_until_previous_client_drops() {
        let temp = tempdir().unwrap();
        let cwd = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let first = pool.checkout_owned(owner.clone()).await.unwrap();
        let blocked = tokio::time::timeout(
            Duration::from_millis(25),
            pool.checkout_owned(owner.clone()),
        )
        .await;
        assert!(blocked.is_err());

        drop(first);
        let second =
            tokio::time::timeout(Duration::from_secs(1), pool.checkout_owned(owner.clone()))
                .await
                .unwrap()
                .unwrap();

        drop(second);
        drop(owner);
        assert_eq!(pool.stats().entries, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_approval_reopens_after_timeout_and_requires_resume_settings() {
        use crate::harness_adapters::{ApprovalPolicy, CodexSandboxMode, HarnessOptions, approval};

        let shim = CodexAppServerShim::new_with_mode("ask-chat");
        let cwd = shim.workdir();
        let owner = CodexProcessPool::new().acquire_owner(&cwd).unwrap();
        let mut client = owner.checkout().await.unwrap();
        client.initialize().await.unwrap();
        let mut params =
            json!({"cwd":cwd,"approvalPolicy":"on-request","sandbox":"workspace-write"});
        for (case, policy, resume) in [
            ("timeout", ApprovalPolicy::ProviderAuto, false),
            ("timeout", ApprovalPolicy::ProviderAuto, true),
            ("no-policy", ApprovalPolicy::Auto, true),
            ("no-reviewer", ApprovalPolicy::AskUser, true),
            ("no-sandbox", ApprovalPolicy::Auto, true),
        ] {
            fs::write(cwd.join("native-policy"), case).unwrap();
            if resume {
                params["threadId"] = json!("saved");
            }
            let mut resolution = approval::Resolution::resolve(
                &HarnessOptions {
                    approval_policy: Some(policy),
                    ..Default::default()
                },
                CodexSandboxMode::WorkspaceWrite,
                true,
            );
            let before = shim.process_records().len();
            let result = approval::open_codex(
                &mut client,
                params.clone(),
                &cwd,
                &mut resolution,
                Duration::from_millis(250),
            )
            .await;
            if case == "timeout" {
                assert_eq!(result.unwrap()["approvalsReviewer"], "user");
                assert_eq!(resolution.effective, ApprovalPolicy::Auto);
                assert_eq!(shim.process_records().len(), before + 1);
            } else {
                assert!(result.is_err());
            }
        }
        let log = fs::read_to_string(cwd.join("requests.jsonl")).unwrap();
        assert!(!log.contains("turn/start"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn method_timeout_evicts_worker_and_poisons_checked_out_client() {
        let shim = CodexAppServerShim::new_delayed_method_response();
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut first = pool.checkout_owned(owner.clone()).await.unwrap();
        assert_eq!(first.checkout_kind(), CodexProcessCheckoutKind::Spawned);
        first.initialize().await.unwrap();
        assert_eq!(shim.wait_for_process_records(1).len(), 1);

        let waiting = pool.checkout_owned(owner.clone());
        tokio::pin!(waiting);
        tokio::select! {
            result = &mut waiting => {
                drop(result);
                panic!("second checkout completed before first client dropped");
            }
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }

        let error = first
            .read_account(false, Duration::from_millis(50))
            .await
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("Codex app-server method account/read timed out"),
            "{message}"
        );
        assert_eq!(pool.stats().live_workers, 0);

        let poison_error = first
            .read_rate_limits(Duration::from_secs(1))
            .await
            .unwrap_err();
        let poison_message = format!("{poison_error:#}");
        assert!(
            poison_message.contains("Codex app-server worker was evicted after a fatal error"),
            "{poison_message}"
        );
        assert_eq!(shim.wait_for_process_records(1).len(), 1);

        drop(first);

        let mut second = tokio::time::timeout(Duration::from_secs(1), &mut waiting)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.checkout_kind(), CodexProcessCheckoutKind::Spawned);
        second.initialize().await.unwrap();
        assert_eq!(shim.wait_for_process_records(2).len(), 2);
        assert_eq!(pool.stats().live_workers, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn thread_read_timeout_with_recoverable_request_keeps_worker_for_response() {
        let shim = CodexAppServerShim::new_delayed_method_response();
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();
        assert_eq!(shim.wait_for_process_records(1).len(), 1);

        let error = client
            .thread_read("thread_fake", Duration::from_millis(50), None, |_| false)
            .await
            .unwrap_err();
        let interleaved = error
            .downcast_ref::<CodexAppServerInterleavedError>()
            .expect("interleaved thread/read timeout");
        assert!(interleaved.timed_out_request());
        assert!(interleaved.timed_out_thread_read_with_recoverable_request());
        assert!(matches!(
            interleaved.interleaved(),
            [CodexAppServerMessage::Request { method, .. }]
                if method == "item/tool/requestUserInput"
        ));
        assert_eq!(pool.stats().live_workers, 1);

        client
            .respond_result(
                &json!("question_fake"),
                json!({ "answers": [{ "questionId": "q1", "answer": "First" }] }),
            )
            .await
            .unwrap();
        let rate_limits = client
            .read_rate_limits(Duration::from_secs(1))
            .await
            .unwrap();

        assert_eq!(rate_limits, json!({"rateLimitsByLimitId": {}}));
        assert_eq!(pool.stats().live_workers, 1);
        assert_eq!(shim.wait_for_process_records(1).len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn idle_worker_drains_stderr_and_bounds_the_tail_with_a_marker() {
        let shim = CodexAppServerShim::new_with_mode("large-stderr");
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();
        assert_eq!(pool.stats().live_workers, 1);
        drop(client);
        fs::write(cwd.join("start-stderr"), "").unwrap();
        assert_eq!(
            shim.wait_for_process_records(2),
            ["spawned", "stderr written"]
        );
        // Shutdown joins the stderr reader. The initialize reply only synchronizes stdout.
        let stderr = pool
            .shutdown_owner_worker(&owner.key)
            .unwrap()
            .to_log_text();

        assert!(stderr.contains("Codex app-server stderr truncated/dropped"));
        assert!(stderr.contains("showing last 1048576 bytes"));
        assert!(stderr.contains("useful stderr tail"));
        assert!(stderr.len() <= HARNESS_OUTPUT_TAIL_CAP + 256);
        assert_eq!(pool.stats().live_workers, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pooled_worker_raw_jsonl_notification_spam_is_bounded_and_reused() {
        let shim = CodexAppServerShim::new_with_mode("notification-spam");
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();
        // The shim sends 20,000 notifications before replying. Allow for busy debug builds.
        let models = client
            .list_models(false, None, None, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(models, json!({"models": []}));

        let raw_jsonl = client.take_raw_jsonl().await.unwrap();
        let marker = raw_jsonl.truncation_marker_line().unwrap();
        let lines = raw_jsonl.into_lines();
        let retained_bytes = lines.iter().map(String::len).sum::<usize>();
        assert!(marker.contains("Codex app-server raw JSONL truncated/dropped"));
        assert!(marker.contains("showing last 1048576 bytes"));
        assert!(retained_bytes <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(
            lines
                .last()
                .is_some_and(|line| line.contains("\"sequence\":19999"))
        );

        let rate_limits = client
            .read_rate_limits(Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(rate_limits, json!({"rateLimitsByLimitId": {}}));
        assert_eq!(pool.stats().live_workers, 1);
        assert_eq!(shim.wait_for_process_records(1).len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn oversized_interleaved_non_control_message_is_dropped_before_replay() {
        let shim = CodexAppServerShim::new_with_mode("oversized-interleaved");
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();
        let response = client
            .thread_read("thread_fake", Duration::from_secs(2), None, |_| false)
            .await
            .unwrap();
        let replay = response.interleaved.into_replay_messages();

        assert!(matches!(
            replay.get(1),
            Some(CodexAppServerMessage::Request { method, .. })
                if method == "item/tool/requestUserInput"
        ));
        assert!(matches!(
            replay.first(),
            Some(CodexAppServerMessage::Invalid { raw })
                if raw.contains("Codex app-server interleaved JSON-RPC truncated/dropped")
                    && raw.contains("1 oversized")
        ));
        assert!(
            !replay
                .iter()
                .any(|message| message.raw().contains("interleaved-noise"))
        );
        assert_eq!(pool.stats().live_workers, 1);
        assert_eq!(shim.wait_for_process_records(1).len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn large_json_rpc_error_and_fatal_poison_text_are_bounded() {
        let shim = CodexAppServerShim::new_with_mode("large-fatal-error");
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();
        let error = client
            .read_account(false, Duration::from_secs(1))
            .await
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("Codex app-server JSON-RPC error truncated/dropped"));
        assert!(message.contains("fatal-error-tail"));
        assert!(message.len() <= 6 * 1024);

        let poison_error = client
            .read_rate_limits(Duration::from_secs(1))
            .await
            .unwrap_err();
        let poison_message = format!("{poison_error:#}");
        assert!(poison_message.contains("Codex app-server worker was evicted after a fatal error"));
        assert!(poison_message.contains("Codex app-server fatal error truncated/dropped"));
        assert!(poison_message.contains("fatal-error-tail"));
        assert!(poison_message.len() <= 7 * 1024);
        assert_eq!(pool.stats().live_workers, 0);
        assert_eq!(shim.wait_for_process_records(1).len(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn plain_request_drains_unrelated_raw_jsonl_once() {
        let shim = CodexAppServerShim::new_delayed_method_response();
        let cwd = shim.workdir();
        let pool = CodexProcessPool::new();
        let owner = pool.acquire_owner(&cwd).unwrap();

        let mut client = pool.checkout_owned(owner.clone()).await.unwrap();
        client.initialize().await.unwrap();

        let models = client
            .list_models(false, None, None, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(models, json!({"models": []}));

        let raw_jsonl = client.take_raw_jsonl().await.unwrap();
        assert_eq!(
            raw_jsonl.into_lines(),
            vec![r#"{"method":"thread/status/changed","params":{"threadId":"thread_fake"}}"#]
        );
        assert!(client.take_raw_jsonl().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelling_a_waiting_borrow_releases_its_lease() {
        let temp = tempdir().unwrap();
        let cwd = Utf8Path::from_path(temp.path()).unwrap();
        let pool = CodexProcessPool::new();
        let first = pool.borrow(cwd).await.unwrap();

        let mut waiting = Box::pin(pool.borrow(cwd));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(waiting.as_mut().poll(&mut context).is_pending());
        assert_eq!(pool.stats().borrowers, 2);
        drop(waiting);
        assert_eq!(pool.stats().borrowers, 1);
        drop(first);
        assert_eq!(pool.stats().entries, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn borrowed_checkout_discards_evicted_worker_waited_on_before_eviction() {
        let temp = tempdir().unwrap();
        let cwd = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let pool = CodexProcessPool::new();

        let first = pool.borrow(&cwd).await.unwrap();
        assert_eq!(first.checkout_kind(), CodexProcessCheckoutKind::Spawned);

        let waiting = pool.borrow(&cwd);
        tokio::pin!(waiting);
        tokio::select! {
            result = &mut waiting => {
                drop(result);
                panic!("borrowed checkout completed before first client dropped");
            }
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }

        first.evict();
        assert_eq!(pool.stats().live_workers, 0);
        drop(first);

        let second = tokio::time::timeout(Duration::from_secs(1), &mut waiting)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.checkout_kind(), CodexProcessCheckoutKind::Spawned);
        assert_eq!(pool.stats().live_workers, 1);

        drop(second);
        assert_eq!(pool.stats().entries, 0);
    }
}
