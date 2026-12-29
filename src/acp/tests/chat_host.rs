use super::*;
use crate::acp::chat_host::{
    BackgroundKind, BackgroundRecord, ChatHostSink, ChatPromptRequest, HostSnapshotView,
    LaunchPosture, SeenBackground, SteerResult, launch_posture, serve_chat_host, test_channel_pair,
};
use crate::acp::{DialogAnswer, Host, PendingAnswer, Session};
use anyhow::anyhow;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct FgLog {
    events: Arc<Mutex<Vec<TranscriptEvent>>>,
    immediate_calls: Arc<Mutex<usize>>,
}

struct FgHost {
    log: FgLog,
    trust: Option<Utf8PathBuf>,
}

impl Host for FgHost {
    fn provider(&self) -> Provider {
        Provider::OpenCode
    }
    fn trust_root(&self) -> Option<Utf8PathBuf> {
        self.trust.clone()
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        self.log.events.lock().unwrap().push(event);
        Ok(())
    }
    fn session(&mut self, _session: &Session) -> Result<()> {
        Ok(())
    }
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<Value>> {
        *self.log.immediate_calls.lock().unwrap() += 1;
        Ok(dialog.automatic.clone())
    }
    async fn usage(
        &mut self,
        _usage: StepUsageMetrics,
        _records: &[RequestUsageRecord],
    ) -> Result<()> {
        Ok(())
    }
    fn question(&mut self, _dialog: &AcpDialog) -> Result<PendingAnswer> {
        bail!("unexpected question in chat host test")
    }
}

#[derive(Clone, Default)]
struct SinkLog {
    records: Arc<Mutex<Vec<BackgroundRecord>>>,
    states: Arc<Mutex<Vec<HostSnapshotView>>>,
    dialogs: Arc<Mutex<Vec<AcpDialog>>>,
    answer_senders: Arc<Mutex<Vec<oneshot::Sender<Result<DialogAnswer>>>>>,
}

struct TestSink {
    log: SinkLog,
}

impl ChatHostSink for TestSink {
    fn background(&mut self, record: BackgroundRecord) -> Result<()> {
        self.log.records.lock().unwrap().push(record);
        Ok(())
    }
    fn dialog(&mut self, dialog: &AcpDialog, _turn: &str) -> Result<PendingAnswer> {
        self.log.dialogs.lock().unwrap().push(dialog.clone());
        let (sender, receiver) = oneshot::channel();
        self.log.answer_senders.lock().unwrap().push(sender);
        Ok(Box::pin(async move {
            receiver
                .await
                .unwrap_or_else(|_| Err(anyhow!("dialog withdrawn")))
        }))
    }
    fn state(&mut self, snapshot: HostSnapshotView) -> Result<()> {
        self.log.states.lock().unwrap().push(snapshot);
        Ok(())
    }
}

struct TestRequest {
    cwd: Utf8PathBuf,
    environment: ProjectCommandEnvironment,
    options: HarnessOptions,
    prompt: String,
    approval: Resolution,
    cancellation: CancellationToken,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    posture: LaunchPosture,
    revoked: Arc<std::sync::atomic::AtomicBool>,
}

impl ChatPromptRequest for TestRequest {
    fn cwd(&self) -> &Utf8Path {
        &self.cwd
    }
    fn environment(&self) -> &ProjectCommandEnvironment {
        &self.environment
    }
    fn options(&self) -> &HarnessOptions {
        &self.options
    }
    fn read_only(&self) -> bool {
        true
    }
    fn plan(&self) -> bool {
        false
    }
    fn prompt(&self) -> &str {
        &self.prompt
    }
    fn images(&self) -> &[HarnessImageAttachment] {
        &[]
    }
    fn resume(&self) -> bool {
        false
    }
    fn session_file(&self) -> Option<&Utf8Path> {
        None
    }
    fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }
    fn approval(&self) -> &Resolution {
        &self.approval
    }
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        None
    }
    fn opencode_scope(&self) -> Option<crate::opencode_trust::chat::Authorization> {
        None
    }
    fn trust_root(&self) -> Option<Utf8PathBuf> {
        Some(self.cwd.clone())
    }
    fn auth_check(&self) -> Arc<dyn Fn() -> Result<()> + Send + Sync> {
        let revoked = self.revoked.clone();
        Arc::new(move || {
            anyhow::ensure!(
                !revoked.load(std::sync::atomic::Ordering::SeqCst),
                "authorization revoked"
            );
            Ok(())
        })
    }
    fn review_full_access(&self) -> bool {
        false
    }
    fn background_steer_eligible(&self) -> bool {
        true
    }
    fn posture(&self) -> &LaunchPosture {
        &self.posture
    }
    fn anchor_turn(&self) -> u64 {
        7
    }
    fn opencode_warning_emitted(&self) -> bool {
        true
    }
    fn take_steer(&mut self) -> Option<mpsc::UnboundedReceiver<Steer>> {
        self.steer.take()
    }
}

fn opencode_wire(stream: DuplexStream) -> Wire {
    let (read, input) = tokio::io::split(stream);
    Connection {
        writable_scope: None,
        input,
        lines: BufReader::new(read).lines(),
        process: None,
        next_id: 0,
        provider: Provider::OpenCode,
        steering: false,
        embedded: false,
        setup: Default::default(),
        deferred: Default::default(),
        defer_background: false,
    }
}

fn opencode_wires() -> (Wire, FakeServer) {
    let (a, b) = tokio::io::duplex(16384);
    (opencode_wire(a), FakeServer::new(opencode_wire(b)))
}

async fn boot_opencode(server: &mut FakeServer, log: &Arc<Mutex<Vec<String>>>) {
    let init = server.read().await.unwrap();
    assert_eq!(init["method"], "initialize");
    log.lock().unwrap().push("initialize".into());
    server
        .send(json!({"id":init["id"],"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},
            "_meta":{"steering":{"supported":true}}},
            "_meta":{"steering":{"supported":true}}}}))
        .await
        .unwrap();
    let new = server.read().await.unwrap();
    assert_eq!(new["method"], "session/new");
    log.lock().unwrap().push("session/new".into());
    server
        .send(json!({"id":new["id"],"result":{"sessionId":"s",
            "modes":{"currentModeId":"forgra-readonly","availableModes":[{"id":"forgra-readonly"}]},
            "configOptions":[{"id":"mode","name":"Agent","category":"mode","type":"enum",
                "currentValue":"forgra-readonly",
                "options":[{"value":"forgra-readonly","name":"Read-only"},{"value":"build","name":"Build"}]},
                {"id":"model","name":"Model","category":"model","type":"enum",
                "currentValue":"m1","options":[{"value":"m1","name":"M1"}]}]}}))
        .await
        .unwrap();
}

async fn read_until(server: &mut FakeServer, log: &Arc<Mutex<Vec<String>>>, method: &str) -> Value {
    loop {
        let msg = server.read().await.unwrap();
        let Some(actual) = msg["method"].as_str().map(str::to_owned) else {
            continue;
        };
        log.lock().unwrap().push(actual.clone());
        if actual == method {
            return msg;
        }
        if let Some(id) = msg.get("id").cloned() {
            server.send(json!({"id":id,"result":{}})).await.unwrap();
        }
    }
}

async fn wait_until(mut probe: impl FnMut() -> bool) {
    for _ in 0..300 {
        if probe() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not met in time");
}

fn test_posture(root: &Utf8Path) -> LaunchPosture {
    LaunchPosture {
        provider: Provider::OpenCode,
        cwd: root.to_string(),
        trust_root: Some(root.to_string()),
        read_only: true,
        writable_scope: None,
        role: None,
        full_access: false,
        executable: "opencode".into(),
        args: vec!["acp".into()],
        env: Vec::new(),
        environment: None,
    }
}

fn test_request(root: &Utf8Path, prompt: &str) -> TestRequest {
    test_request_with_revoked(
        root,
        prompt,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )
}

fn test_request_with_revoked(
    root: &Utf8Path,
    prompt: &str,
    revoked: Arc<std::sync::atomic::AtomicBool>,
) -> TestRequest {
    let options = HarnessOptions::default();
    TestRequest {
        cwd: root.to_owned(),
        environment: ProjectCommandEnvironment::default(),
        approval: Resolution::resolve(
            &options,
            crate::harness_adapters::CodexSandboxMode::ReadOnly,
            false,
        ),
        options,
        prompt: prompt.to_owned(),
        cancellation: CancellationToken::new(),
        steer: None,
        posture: test_posture(root),
        revoked,
    }
}

fn install_fake_opencode_debug(root: &Utf8Path) -> PathEnvGuard {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let rules: Vec<Value> = std::iter::once(json!({"action":"*","resource":"*","effect":"deny"}))
        .chain(std::iter::once(
            json!({"action":"shell","resource":"*","effect":"ask"}),
        ))
        .chain(
            [
                "read",
                "grep",
                "glob",
                "webfetch",
                "websearch",
                "question",
                "skill",
            ]
            .into_iter()
            .map(|action| json!({"action":action,"resource":"*","effect":"allow"})),
        )
        .collect();
    let agents = json!([{
        "id": "forgra-readonly",
        "mode": "primary",
        "hidden": false,
        "permissions": rules,
    }]);
    std::fs::write(bin.join("agents.json"), agents.to_string()).unwrap();
    #[cfg(windows)]
    std::fs::write(
        bin.join("opencode.cmd"),
        "@echo off\r\ntype \"%~dp0agents.json\"\r\n",
    )
    .unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = bin.join("opencode");
        std::fs::write(&exe, "#!/bin/sh\ncat \"$(dirname \"$0\")/agents.json\"\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    PathEnvGuard::prepend(&bin)
}

#[tokio::test]
async fn persistent_host_reuses_process_and_routes_background_activity() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let _guard = install_fake_opencode_debug(&root);
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let server_eof: Arc<Mutex<bool>> = Arc::default();
    let script = {
        let methods = methods.clone();
        let server_eof = server_eof.clone();
        async move {
            boot_opencode(&mut server, &methods).await;
            let prompt = read_until(&mut server, &methods, "session/prompt").await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"bg-tool-1","title":"sleep 30","kind":"execute","status":"in_progress"}),
            )
            .await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"first reply"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt,
                json!({"inputTokens":10,"outputTokens":5,"totalTokens":15}),
            )
            .await;
            let steer = read_until(&mut server, &methods, "_session/steering").await;
            server
                .send(json!({"id":steer["id"],"result":{"outcome":"injected"}}))
                .await
                .unwrap();
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"bg-tool-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"done"}}]}),
            )
            .await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","promptId":"bg-prompt-1","update":{"sessionUpdate":"agent_message_chunk","messageId":"bgm1","content":{"type":"text","text":"background reply"}}}}))
                .await
                .unwrap();
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","promptId":"bg-prompt-1","update":{"sessionUpdate":"usage_update","usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15},"cost":{"total":"0.25","currency":"USD"}}}}))
                .await
                .unwrap();
            let prompt2 = read_until(&mut server, &methods, "session/prompt").await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"second reply"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt2,
                json!({"inputTokens":3,"outputTokens":2,"totalTokens":5}),
            )
            .await;
            loop {
                match server.read().await {
                    Ok(msg) => {
                        if let Some(method) = msg["method"].as_str() {
                            methods.lock().unwrap().push(method.to_owned());
                        }
                    }
                    Err(_) => {
                        *server_eof.lock().unwrap() = true;
                        break;
                    }
                }
            }
        }
    };
    let server_task = tokio::spawn(script);
    let fg_log = FgLog::default();
    let sink_log = SinkLog::default();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let mut boot_host = FgHost {
        log: fg_log.clone(),
        trust: Some(root.clone()),
    };
    let opened = client.open(&turn, &mut boot_host).await.unwrap();
    drop(boot_host);
    let posture = test_posture(&root);
    let (handle, cmd_rx, state) = test_channel_pair::<TestRequest>(1, posture.clone());
    let factory = {
        let fg_log = fg_log.clone();
        let sink_log = sink_log.clone();
        move |_request: &TestRequest| {
            (
                FgHost {
                    log: fg_log.clone(),
                    trust: None,
                },
                TestSink {
                    log: sink_log.clone(),
                },
            )
        }
    };
    let worker = tokio::spawn(serve_chat_host(
        client,
        opened,
        TestSink {
            log: sink_log.clone(),
        },
        None,
        factory,
        cmd_rx,
        state,
        1,
        posture,
        SeenBackground::default(),
    ));
    let (ack, reply) = handle.prompt(test_request(&root, "first")).unwrap();
    ack.await.unwrap();
    let outcome = reply.await.unwrap().unwrap();
    assert_eq!(outcome.text, "first reply");
    // The unfinished tool continues as background work; steering stays
    // background-owned.
    let delivery_receiver = handle
        .steer(Steer {
            id: uuid::Uuid::new_v4(),
            prompt: "steer me".into(),
            images: Vec::new(),
        })
        .unwrap();
    assert_eq!(
        delivery_receiver.await.unwrap(),
        SteerResult::Delivery(Delivery::Accepted)
    );
    wait_until(|| {
        sink_log
            .records
            .lock()
            .unwrap()
            .iter()
            .any(|record| record.kind == BackgroundKind::Usage)
    })
    .await;
    let (ack, reply) = handle.prompt(test_request(&root, "second")).unwrap();
    ack.await.unwrap();
    let outcome = reply.await.unwrap().unwrap();
    assert_eq!(outcome.text, "second reply");
    let count = |method: &str| {
        methods
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.as_str() == method)
            .count()
    };
    assert_eq!(count("initialize"), 1);
    assert_eq!(count("session/new"), 1);
    assert_eq!(count("session/prompt"), 2);
    assert_eq!(count("_session/steering"), 1);
    let records = sink_log.records.lock().unwrap().clone();
    let tool_records: Vec<_> = records
        .iter()
        .filter(|record| record.kind == BackgroundKind::Tool)
        .collect();
    assert!(
        tool_records
            .iter()
            .any(|record| { record.status == crate::acp::chat_host::BackgroundStatus::Continued }),
        "expected a continued tool record: {records:?}"
    );
    assert!(
        tool_records
            .iter()
            .any(|record| { record.status == crate::acp::chat_host::BackgroundStatus::Completed }),
        "expected a completed tool record: {records:?}"
    );
    assert!(
        records
            .iter()
            .any(|record| record.kind == BackgroundKind::Message
                && record.body.contains("background reply")),
        "expected background message: {records:?}"
    );
    assert!(
        records
            .iter()
            .any(|record| record.kind == BackgroundKind::Injected
                && record.body.contains("steer me")),
        "expected injected record: {records:?}"
    );
    assert!(
        records
            .iter()
            .all(|record| !record.body.contains("second reply")),
        "second reply must stay foreground-owned: {records:?}"
    );
    assert!(
        !*server_eof.lock().unwrap(),
        "host must not shut down stdin between turns"
    );
    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    server_task.abort();
}

struct PathEnvGuard {
    saved_path: Option<String>,
    saved_pathext: Option<String>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl PathEnvGuard {
    fn prepend(dir: &Utf8Path) -> Self {
        static PATH_LOCK: Mutex<()> = Mutex::new(());
        let lock = PATH_LOCK.lock().unwrap();
        let saved_path = std::env::var("PATH").ok();
        let saved_pathext = std::env::var("PATHEXT").ok();
        let old = saved_path.as_deref().unwrap_or_default();
        // SAFETY: PATH_LOCK is held for the whole mutation window.
        unsafe {
            std::env::set_var("PATH", format!("{dir};{old}"));
            #[cfg(windows)]
            std::env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
        }
        Self {
            saved_path,
            saved_pathext,
            _lock: lock,
        }
    }
}

impl Drop for PathEnvGuard {
    fn drop(&mut self) {
        // SAFETY: PATH_LOCK is held until this guard drops.
        unsafe {
            match &self.saved_path {
                Some(value) => std::env::set_var("PATH", value),
                None => std::env::remove_var("PATH"),
            }
            match &self.saved_pathext {
                Some(value) => std::env::set_var("PATHEXT", value),
                None => std::env::remove_var("PATHEXT"),
            }
        }
    }
}

#[tokio::test]
async fn revoked_authorization_blocks_background_steering_without_sending() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let _guard = install_fake_opencode_debug(&root);
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let server_task = {
        let methods = methods.clone();
        tokio::spawn(async move {
            boot_opencode(&mut server, &methods).await;
            let prompt = read_until(&mut server, &methods, "session/prompt").await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"bg-tool-1","title":"sleep 30","kind":"execute","status":"in_progress"}),
            )
            .await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"reply"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
            while let Ok(msg) = server.read().await {
                if let Some(method) = msg["method"].as_str() {
                    methods.lock().unwrap().push(method.to_owned());
                }
            }
        })
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let mut boot_host = FgHost {
        log: FgLog::default(),
        trust: Some(root.clone()),
    };
    let opened = client.open(&turn, &mut boot_host).await.unwrap();
    drop(boot_host);
    let posture = test_posture(&root);
    let (handle, cmd_rx, state) = test_channel_pair::<TestRequest>(1, posture.clone());
    let sink_log = SinkLog::default();
    let factory = {
        let sink_log = sink_log.clone();
        move |_request: &TestRequest| {
            (
                FgHost {
                    log: FgLog::default(),
                    trust: None,
                },
                TestSink {
                    log: sink_log.clone(),
                },
            )
        }
    };
    let worker = tokio::spawn(serve_chat_host(
        client,
        opened,
        TestSink {
            log: sink_log.clone(),
        },
        None,
        factory,
        cmd_rx,
        state,
        1,
        posture,
        SeenBackground::default(),
    ));
    let revoked = Arc::new(AtomicBool::new(false));
    let (ack, reply) = handle
        .prompt(test_request_with_revoked(&root, "first", revoked.clone()))
        .unwrap();
    ack.await.unwrap();
    assert_eq!(reply.await.unwrap().unwrap().text, "reply");
    wait_until(|| handle.snapshot().background_tools > 0).await;
    revoked.store(true, Ordering::SeqCst);
    let result = handle
        .steer(Steer {
            id: uuid::Uuid::new_v4(),
            prompt: "blocked steering".into(),
            images: Vec::new(),
        })
        .unwrap()
        .await
        .unwrap();
    assert_eq!(result, SteerResult::AuthorizationRevoked);
    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), server_task)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !methods
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "_session/steering"),
        "revoked steering must not reach the provider: {:?}",
        methods.lock().unwrap()
    );
}

#[tokio::test]
async fn background_host_failure_is_journaled_and_marks_host_failed() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let _guard = install_fake_opencode_debug(&root);
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let (close_tx, close_rx) = tokio::sync::oneshot::channel::<()>();
    let server_task = {
        let methods = methods.clone();
        tokio::spawn(async move {
            boot_opencode(&mut server, &methods).await;
            let prompt = read_until(&mut server, &methods, "session/prompt").await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"bg-tool-1","title":"sleep 30","kind":"execute","status":"in_progress"}),
            )
            .await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"reply"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
            let _ = close_rx.await;
            drop(server);
        })
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let mut boot_host = FgHost {
        log: FgLog::default(),
        trust: Some(root.clone()),
    };
    let opened = client.open(&turn, &mut boot_host).await.unwrap();
    drop(boot_host);
    let posture = test_posture(&root);
    let (handle, cmd_rx, state) = test_channel_pair::<TestRequest>(1, posture.clone());
    let sink_log = SinkLog::default();
    let factory = {
        let sink_log = sink_log.clone();
        move |_request: &TestRequest| {
            (
                FgHost {
                    log: FgLog::default(),
                    trust: None,
                },
                TestSink {
                    log: sink_log.clone(),
                },
            )
        }
    };
    let worker = tokio::spawn(serve_chat_host(
        client,
        opened,
        TestSink {
            log: sink_log.clone(),
        },
        None,
        factory,
        cmd_rx,
        state,
        1,
        posture,
        SeenBackground::default(),
    ));
    let (ack, reply) = handle.prompt(test_request(&root, "first")).unwrap();
    ack.await.unwrap();
    assert_eq!(reply.await.unwrap().unwrap().text, "reply");
    wait_until(|| handle.snapshot().background_tools > 0).await;
    close_tx.send(()).unwrap();
    wait_until(|| {
        let snapshot = handle.snapshot();
        snapshot.status == crate::acp::chat_host::HostStatus::Failed && snapshot.failed.is_some()
    })
    .await;
    wait_until(|| {
        let records = sink_log.records.lock().unwrap();
        records.iter().any(|record| {
            record.kind == BackgroundKind::Notice
                && record.status == crate::acp::chat_host::BackgroundStatus::Failed
                && record.body.contains("OpenCode host failed")
        }) && records.iter().any(|record| {
            record.kind == BackgroundKind::Tool
                && record.status == crate::acp::chat_host::BackgroundStatus::Interrupted
        })
    })
    .await;
    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), server_task)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn launch_posture_changes_with_scope_and_cwd() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    #[cfg(windows)]
    let exe = bin.join("opencode.cmd");
    #[cfg(windows)]
    std::fs::write(&exe, "@echo off\r\n").unwrap();
    #[cfg(not(windows))]
    let exe = bin.join("opencode");
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _guard = PathEnvGuard::prepend(&bin);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let host = FgHost {
        log: FgLog::default(),
        trust: Some(root.clone()),
    };
    let mut turn = test_turn(&root, &env, &opts);
    let base = launch_posture(&turn, &host).unwrap();
    let same = launch_posture(&turn, &host).unwrap();
    assert_eq!(base, same);
    turn.read_only = false;
    // Writable requires repository trust; the posture computation must
    // fail closed rather than reuse the read-only host silently.
    assert!(launch_posture(&turn, &host).is_err());
}
