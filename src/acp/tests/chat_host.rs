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
    writable_warnings: Arc<Mutex<usize>>,
}

struct FgHost {
    log: FgLog,
}

impl Host for FgHost {
    fn provider(&self) -> Provider {
        Provider::OpenCode
    }
    fn event(&mut self, event: TranscriptEvent) -> Result<()> {
        self.log.events.lock().unwrap().push(event);
        Ok(())
    }
    fn opencode_writable_warning(&mut self) -> Result<()> {
        *self.log.writable_warnings.lock().unwrap() += 1;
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
    read_only: bool,
    warning_emitted: bool,
    approval: Resolution,
    cancellation: CancellationToken,
    steer: Option<mpsc::UnboundedReceiver<Steer>>,
    posture: LaunchPosture,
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
        self.read_only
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
        self.warning_emitted
    }
    fn take_steer(&mut self) -> Option<mpsc::UnboundedReceiver<Steer>> {
        self.steer.take()
    }
}

fn opencode_wire(stream: DuplexStream) -> Wire {
    let (read, input) = tokio::io::split(stream);
    Connection {
        claude_scope: None,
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
        native_compaction: false,
        compaction_watcher: antigravity_compaction::Watcher::disabled(),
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
        read_only: true,
        role: None,
        full_access: false,
        executable: "opencode".into(),
        args: vec!["acp".into()],
        env: Vec::new(),
        environment: None,
    }
}

fn test_request(root: &Utf8Path, prompt: &str) -> TestRequest {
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
        read_only: true,
        warning_emitted: true,
        cancellation: CancellationToken::new(),
        steer: None,
        posture: test_posture(root),
    }
}

#[tokio::test]
async fn persistent_host_reuses_process_and_routes_background_activity() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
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
async fn background_host_failure_is_journaled_and_marks_host_failed() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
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
    };
    let mut turn = test_turn(&root, &env, &opts);
    let base = launch_posture(&turn, &host).unwrap();
    let same = launch_posture(&turn, &host).unwrap();
    assert_eq!(base, same);
    turn.read_only = false;
    let writable = launch_posture(&turn, &host).unwrap();
    assert_ne!(base, writable);
}

#[tokio::test]
async fn orphaned_steering_wait_settles_unconfirmed_and_unblocks_next_foreground_turn() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let server_task = {
        let methods = methods.clone();
        tokio::spawn(async move {
            boot_opencode(&mut server, &methods).await;
            let prompt1 = read_until(&mut server, &methods, "session/prompt").await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"bg-1","title":"work","kind":"execute","status":"in_progress"}),
            )
            .await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"first"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt1,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;

            // Start a background turn that finishes BEFORE replying to `_session/steering`.
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"bg-1","status":"completed"}),
            )
            .await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","messageId":"bg-m1","content":{"type":"text","text":"bg done"}}),
            )
            .await;
            let steer_rpc = read_until(&mut server, &methods, "_session/steering").await;
            assert_eq!(steer_rpc["method"], "_session/steering");
            // Complete the background turn without answering `_session/steering`!
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","used":10,"size":1000,"_meta":{"opencode/usage":{"input":1,"output":1}}}),
            )
            .await;
            // After the 1s receipt grace window settles steering as Unconfirmed,
            // the next foreground turn must arrive and succeed cleanly.
            let prompt2 = read_until(&mut server, &methods, "session/prompt").await;
            server
                .send(json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"second"}}}}))
                .await
                .unwrap();
            finish(
                &mut server,
                &prompt2,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
        })
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let mut boot_host = FgHost {
        log: FgLog::default(),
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
    let (ack1, reply1) = handle.prompt(test_request(&root, "first")).unwrap();
    ack1.await.unwrap();
    assert_eq!(reply1.await.unwrap().unwrap().text, "first");
    wait_until(|| handle.snapshot().background_active).await;

    let (steer_ack, steer_reply) = handle.prompt(test_request(&root, "orphan steer")).unwrap();
    steer_ack.await.unwrap();
    let steer_err = tokio::time::timeout(Duration::from_secs(5), steer_reply)
        .await
        .expect("orphan steering wait must settle within bounded grace window")
        .unwrap()
        .err()
        .expect("orphan steering must return unconfirmed error");
    assert!(
        format!("{steer_err:#}").contains("unconfirmed"),
        "{steer_err:#}"
    );

    let (ack2, reply2) = handle.prompt(test_request(&root, "next fg")).unwrap();
    ack2.await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), reply2)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .text,
        "second"
    );
    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    server_task.abort();
}

#[tokio::test]
async fn first_turn_skips_duplicate_warning_and_readonly_turn1_preserves_writable_turn2_warning() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let server_task = {
        let methods = methods.clone();
        tokio::spawn(async move {
            boot_opencode(&mut server, &methods).await;
            let p1 = read_until(&mut server, &methods, "session/prompt").await;
            finish(
                &mut server,
                &p1,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
            // Turn 2 switches from read-only agent to writable "build" agent.
            let set_mode = read_until(&mut server, &methods, "session/set_config_option").await;
            server
                .send(json!({"id":set_mode["id"],"result":{"configOptions":[
                    {"id":"mode","name":"Agent","category":"mode","type":"enum",
                     "currentValue":"build",
                     "options":[{"value":"forgra-readonly","name":"Read-only"},{"value":"build","name":"Build"}]},
                    {"id":"model","name":"Model","category":"model","type":"enum",
                     "currentValue":"m1","options":[{"value":"m1","name":"M1"}]}
                ]}}))
                .await
                .unwrap();
            let p2 = read_until(&mut server, &methods, "session/prompt").await;
            finish(
                &mut server,
                &p2,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
        })
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let mut boot_host = FgHost {
        log: FgLog::default(),
    };
    let opened = client.open(&turn, &mut boot_host).await.unwrap();
    drop(boot_host);
    let posture = test_posture(&root);
    let (handle, cmd_rx, state) = test_channel_pair::<TestRequest>(1, posture.clone());
    let sink_log = SinkLog::default();
    let fg_log = FgLog::default();
    let factory = {
        let sink_log = sink_log.clone();
        let fg_log = fg_log.clone();
        move |_request: &TestRequest| {
            (
                FgHost {
                    log: fg_log.clone(),
                },
                TestSink {
                    log: sink_log.clone(),
                },
            )
        }
    };
    let mut first_req = test_request(&root, "turn 1 readonly");
    first_req.read_only = true;
    first_req.warning_emitted = false;
    let (ack1_tx, ack1_rx) = oneshot::channel();
    let (reply1_tx, reply1_rx) = oneshot::channel();
    let worker = tokio::spawn(serve_chat_host(
        client,
        opened,
        TestSink {
            log: sink_log.clone(),
        },
        Some((first_req, ack1_tx, reply1_tx)),
        factory,
        cmd_rx,
        state,
        1,
        posture,
        SeenBackground::default(),
    ));
    ack1_rx.await.unwrap();
    reply1_rx.await.unwrap().unwrap();
    // Turn 1 was skipped from re-configuring and was read-only: 0 writable warnings.
    assert_eq!(*fg_log.writable_warnings.lock().unwrap(), 0);

    // Turn 2 switches to writable: MUST emit the writable warning once!
    let mut second_req = test_request(&root, "turn 2 writable");
    second_req.read_only = false;
    second_req.warning_emitted = false;
    second_req.options.opencode_agent = Some("build".into());
    let (ack2, reply2) = handle.prompt(second_req).unwrap();
    ack2.await.unwrap();
    reply2.await.unwrap().unwrap();
    assert_eq!(*fg_log.writable_warnings.lock().unwrap(), 1);

    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    server_task.abort();
}

#[tokio::test]
async fn steering_write_failure_after_accept_returns_after_accept_error() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = opencode_wires();
    let methods: Arc<Mutex<Vec<String>>> = Arc::default();
    let (close_tx, close_rx) = oneshot::channel::<()>();
    let server_task = {
        let methods = methods.clone();
        tokio::spawn(async move {
            boot_opencode(&mut server, &methods).await;
            let p1 = read_until(&mut server, &methods, "session/prompt").await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"bg-1","title":"work","kind":"execute","status":"in_progress"}),
            )
            .await;
            finish(
                &mut server,
                &p1,
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            )
            .await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","messageId":"bg-m1","content":{"type":"text","text":"bg working"}}),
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
    let (ack1, reply1) = handle.prompt(test_request(&root, "first")).unwrap();
    ack1.await.unwrap();
    reply1.await.unwrap().unwrap();
    wait_until(|| handle.snapshot().background_active).await;
    close_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), server_task)
        .await
        .unwrap()
        .unwrap();
    let (ack2, reply2) = handle
        .prompt(test_request(&root, "steer after close"))
        .unwrap();
    let _ = ack2.await;
    let err = reply2
        .await
        .unwrap()
        .err()
        .expect("steering write failure must return error");
    let msg = format!("{err:#}");
    assert!(
        msg.contains(crate::acp::chat_host::HOST_CRASHED_AFTER_ACCEPT)
            || msg.contains(crate::acp::chat_host::HOST_CRASHED_BEFORE_DISPATCH),
        "{msg}"
    );
    let _ = handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
}
