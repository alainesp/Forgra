use super::*;
use crate::harness_adapters::{ApprovalPolicy, HarnessLiveAnswer};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::oneshot;

type Wire = Connection<WriteHalf<DuplexStream>, ReadHalf<DuplexStream>>;
fn wire(stream: DuplexStream) -> Wire {
    let (read, input) = tokio::io::split(stream);
    Connection {
        writable_scope: None,
        input,
        lines: BufReader::new(read).lines(),
        process: None,
        next_id: 0,
        provider: Provider::Antigravity,
        steering: false,
        embedded: false,
        setup: Default::default(),
    }
}

fn wires() -> (Wire, Wire) {
    let (a, b) = tokio::io::duplex(16384);
    (wire(a), wire(b))
}

fn test_host() -> (TestHost, mpsc::UnboundedReceiver<(Value, ReplySender)>) {
    let (questions, rx) = mpsc::unbounded_channel();
    let host = TestHost {
        trust_root: None,
        scope: None,
        primary_status: None,
        revoke_on_dispatch: None,
        review_revoked: Default::default(),
        provider_defaults: false,
        live: None,
        idle_timeout: None,
        recoveries: vec![],
        idle_warnings: vec![],
        opened: false,
        first_model: None,
        continuation: None,
        progress: Default::default(),
        live_tools: vec![],
        snapshots: vec![],
        counts: vec![],
        usage_receipts: None,
        deliveries: None,
        events: vec![],
        questions,
    };
    (host, rx)
}

fn test_turn<'a>(
    cwd: &'a Utf8Path,
    environment: &'a ProjectCommandEnvironment,
    options: &'a HarnessOptions,
) -> Turn<'a> {
    Turn {
        approval: Resolution::resolve(
            options,
            crate::harness_adapters::CodexSandboxMode::ReadOnly,
            false,
        ),
        cwd,
        environment,
        options,
        read_only: true,
        plan: false,
        prompt: "start",
        images: &[],
        session_file: None,
        resume: false,
        cancellation: CancellationToken::new(),
        steer: None,
    }
}

type ReplySender = oneshot::Sender<Value>;
type DeliveryLog = std::sync::Arc<std::sync::Mutex<Vec<(uuid::Uuid, Delivery)>>>;
struct TestHost {
    trust_root: Option<Utf8PathBuf>,
    scope: Option<String>,
    primary_status: Option<Delivery>,
    revoke_on_dispatch: Option<&'static str>,
    review_revoked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    provider_defaults: bool,
    continuation: Option<String>,
    progress: crate::agent_progress::Progress,
    live_tools: Vec<Value>,
    live: Option<live_usage::LiveUsageHandle>,
    idle_timeout: Option<Duration>,
    recoveries: Vec<(u32, Duration)>,
    idle_warnings: Vec<tokio::time::Instant>,
    opened: bool,
    first_model: Option<String>,
    snapshots: Vec<Vec<RequestUsageRecord>>,
    counts: Vec<u64>,
    usage_receipts: Option<mpsc::UnboundedSender<oneshot::Sender<()>>>,
    deliveries: Option<DeliveryLog>,
    events: Vec<TranscriptEvent>,
    questions: mpsc::UnboundedSender<(Value, ReplySender)>,
}
impl Host for TestHost {
    fn trust_root(&self) -> Option<Utf8PathBuf> {
        self.trust_root.clone()
    }
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        self.trust_root
            .as_ref()
            .map(|_| crate::workflows::types::HarnessRole::ImplementMedium)
    }
    fn opencode_scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    fn verified_full_review(&self) -> Result<bool> {
        ensure!(
            !self
                .review_revoked
                .load(std::sync::atomic::Ordering::SeqCst),
            "Review authorization revoked"
        );
        Ok(false)
    }

    fn provider_defaults(&self) -> bool {
        self.provider_defaults
    }

    async fn primary_response(&mut self, status: Delivery) -> Result<()> {
        self.primary_status = Some(status);
        Ok(())
    }

    async fn delivery(&mut self, id: uuid::Uuid, state: Delivery) -> Result<()> {
        if let Some(deliveries) = &self.deliveries {
            deliveries.lock().unwrap().push((id, state));
        }
        if state == Delivery::Dispatched
            && let Some(profile) = self.revoke_on_dispatch.take()
        {
            crate::opencode_trust::revoke_opencode_profile_trust(
                self.trust_root.as_ref().unwrap(),
                profile,
            )?;
        }
        Ok(())
    }

    async fn finish_prompt(&mut self, _: &mut String) -> Result<PromptAction> {
        Ok(self
            .continuation
            .take()
            .map_or(PromptAction::Complete, |input| {
                PromptAction::Continue(input, crate::agent_progress::Update::Reset)
            }))
    }

    fn live_tool(&mut self, update: &Value) {
        self.live_tools.push(update.clone());
    }

    fn progress(&mut self, update: crate::agent_progress::Update) {
        self.progress.apply(update);
    }

    fn live_usage(&self) -> Option<live_usage::LiveUsageHandle> {
        self.live.clone()
    }

    fn idle_timeout(&self) -> Option<Duration> {
        self.idle_timeout
    }
    fn recover_idle(&mut self, prior: u32, timeout: Duration) -> Result<String> {
        self.recoveries.push((prior, timeout));
        ensure!(prior == 0, "test idle stall");
        Ok("continue".into())
    }
    fn session(&mut self, session: &Session) -> Result<()> {
        if !self.opened {
            self.first_model = session.current_value("model").map(str::to_owned);
        }
        self.opened = true;
        Ok(())
    }
    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()> {
        if let Some(receipts) = &self.usage_receipts {
            let (saved, receipt) = oneshot::channel();
            receipts.send(saved).unwrap();
            receipt.await?;
        }
        self.counts.push(usage.context_window_compactions);
        self.snapshots.push(records.to_vec());
        Ok(())
    }
    fn event(&mut self, e: TranscriptEvent) -> Result<()> {
        if e.body().starts_with("No OpenCode activity") {
            self.idle_warnings.push(tokio::time::Instant::now());
        }
        self.events.push(e);
        Ok(())
    }
    fn question(&mut self, d: &AcpDialog) -> Result<PendingAnswer> {
        let (send, recv) = oneshot::channel();
        self.questions.send((d.id.clone(), send)).unwrap();
        Ok(Box::pin(async { Ok(DialogAnswer::Reply(recv.await?)) }))
    }
}
async fn boot(server: &mut Wire, method: &str) {
    boot_with_images(server, method, false).await;
}
async fn boot_with_images(server: &mut Wire, method: &str, images: bool) {
    let init = server.read().await.unwrap();
    assert_eq!(init["method"], "initialize");
    let caps = &init["params"]["clientCapabilities"];
    assert_eq!(caps["elicitation"]["form"], json!({}));
    assert_eq!(caps["session"]["compaction"], json!({}));
    server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":images}}}})).await.unwrap();
    let new = server.read().await.unwrap();
    assert_eq!(new["method"], method);
    // A load can replay both output and provider events before it responds.
    if method == "session/load" {
        update(server,json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"prior history"}})).await;
    }
    server
        .send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
        .await
        .unwrap();
}
async fn update(server: &mut Wire, update: Value) {
    server
        .send(json!({"method":"session/update","params":{"sessionId":"s","update":update}}))
        .await
        .unwrap();
}
async fn permission(server: &mut Wire, id: u64) {
    server.send(json!({"id":id,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"kind":"other","title":"Inspect"},"options":[{"name":"Allow once","optionId":"ok","kind":"allow_once"}]}})).await.unwrap();
}

async fn finish(server: &mut Wire, prompt: &Value, usage: Value) {
    server
        .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn","usage":usage}}))
        .await
        .unwrap();
}

#[tokio::test]
async fn setup_notifications_drive_later_selections_and_survive_empty_replies() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("second".into()),
        effort: Some("high".into()),
        ..Default::default()
    };
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        update(&mut server, completion("opening")).await;
        let mut config =
            json!([{"id":"model","currentValue":"first","options":[{"value":"second"}]}]);
        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update","configOptions":config}),
        )
        .await;
        update(&mut server, json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"early"}]})).await;
        server
            .send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
            .await
            .unwrap();
        let model = server.read().await.unwrap();
        assert_eq!(model["params"]["value"], "second");
        config[0]["currentValue"] = json!("second");
        config
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"thought_level","currentValue":"low","options":[{"value":"high"}]}));
        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update","configOptions":config}),
        )
        .await;
        server
            .send(json!({"id":model["id"],"result":{}}))
            .await
            .unwrap();
        let effort = server.read().await.unwrap();
        assert_eq!(effort["params"]["value"], "high");
        update(&mut server, completion("config")).await;
        update(&mut server, json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"/late"}]})).await;
        server.send(json!({"method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"config_option_update","configOptions":[]}}})).await.unwrap();
        server
            .send(json!({"id":effort["id"],"result":{}}))
            .await
            .unwrap();
    };
    let (opened, ()) = tokio::join!(client.open(&turn, &mut host), script);
    let (session, _, _) = opened.unwrap();
    assert_eq!(
        session.completed_compaction_ids,
        BTreeSet::from(["opening".into(), "config".into()])
    );
    assert_eq!(session.current_value("model"), Some("second"));
    assert_eq!(session.current_value("thought_level"), Some("low"));
    assert_eq!(
        session.available_commands(),
        [("late".into(), String::new())]
    );
}

#[tokio::test]
async fn agent_progress_resets_on_primary_continuation() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.continuation = Some("answer".into());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","used":42,"size":100}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"plan","entries":[
                {"content":"Ask","priority":"medium","status":"in_progress"}
            ]}),
        )
        .await;
        finish(&mut server, &primary, json!({"inputTokens":7})).await;
        let next = server.read().await.unwrap();
        assert_eq!(next["params"]["prompt"][0]["text"], "answer");
        for prompt in [&primary, &next] {
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","promptId":prompt["id"],"toolCallId":"a"}),
            )
            .await;
        }
        finish(&mut server, &next, json!({"inputTokens":3})).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert_eq!(result.unwrap().usage.tokens_read, 10);
    assert_eq!(host.live_tools.len(), 1);
    assert_eq!(host.progress, Default::default());
}

#[tokio::test]
async fn writable_opencode_rejects_remapped_queue_and_revocation_during_open() -> Result<()> {
    let (_temp, root) = crate::test_support::temp_git_repo();
    let path = crate::harness_config::config_path(&root);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let grant = |name: &str| -> Result<()> {
        let config = r#"{"roles":{"implement_medium":"work"},"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}}}"#;
        std::fs::write(&path, config.replace("work", name))?;
        let settings = crate::harness_config::load_validated_forgra_config(&root)?;
        crate::opencode_trust::trust_opencode_config(&root, &settings)?;
        Ok(())
    };
    let (mut host, _) = test_host();
    host.trust_root = Some(root.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    grant("first")?;
    host.scope = Some(writable_opencode_scope(&turn, &host)?.1);
    writable_opencode_scope(&turn, &host)?;
    grant("second")?;
    let error = writable_opencode_scope(&turn, &host).unwrap_err();
    assert!(error.to_string().contains("changed"), "{error:#}");
    host.scope = None;
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    client.writable_scope = Some(writable_opencode_scope(&turn, &host)?.1);
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .await
            .unwrap();
        let open = server.read().await.unwrap();
        crate::opencode_trust::revoke_opencode_profile_trust(&root, "second").unwrap();
        opencode_open_reply(&mut server, &open).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
        script
    );
    let error = result.err().unwrap();
    assert!(error.to_string().contains("not trusted"), "{error:#}");
    assert_eq!(host.primary_status, Some(Delivery::NotSent));
    drop(client);
    assert!(server.read().await.is_err());
    Ok(())
}

#[tokio::test]
async fn writable_opencode_revoked_steering_is_not_sent() -> Result<()> {
    let (_temp, root) = crate::test_support::temp_git_repo();
    let path = crate::harness_config::config_path(&root);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(
        path,
        r#"{"roles":{"implement_medium":"work"},"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access"}}}"#,
    )?;
    let settings = crate::harness_config::load_validated_forgra_config(&root)?;
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    for during_dispatch in [false, true] {
        crate::opencode_trust::trust_opencode_config(&root, &settings)?;
        let (mut host, _) = test_host();
        host.trust_root = Some(root.clone());
        host.revoke_on_dispatch = during_dispatch.then_some("work");
        let deliveries = DeliveryLog::default();
        host.deliveries = Some(deliveries.clone());
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (steer, rx) = mpsc::unbounded_channel();
        let turn = Turn {
            read_only: false,
            steer: Some(rx),
            ..test_turn(&root, &env, &opts)
        };
        client.writable_scope = Some(writable_opencode_scope(&turn, &host)?.1);
        let request = Steer::from("correction");
        let id = request.id;
        let script = async {
            let init = server.read().await.unwrap();
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1,
                    "agentCapabilities":{},"_meta":{"steering":{"supported":true}}}}))
                .await
                .unwrap();
            let open = server.read().await.unwrap();
            opencode_open_reply(&mut server, &open).await;
            assert_eq!(server.read().await.unwrap()["method"], "session/prompt");
            if !during_dispatch {
                crate::opencode_trust::revoke_opencode_profile_trust(&root, "work").unwrap();
            }
            steer.send(request).unwrap();
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
            script
        );
        let error = result.err().unwrap();
        assert!(error.to_string().contains("not trusted"), "{error:#}");
        drop(client);
        assert!(server.read().await.is_err());
        let log = deliveries.lock().unwrap();
        assert_eq!(log.last(), Some(&(id, Delivery::NotSent)));
        assert_eq!(log.len(), if during_dispatch { 2 } else { 1 });
    }
    Ok(())
}

#[tokio::test]
async fn revoked_review_blocks_steering_before_dispatch() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let revoked = host.review_revoked.clone();
    let deliveries = DeliveryLog::default();
    host.deliveries = Some(deliveries.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let (steer, rx) = mpsc::unbounded_channel();
    let turn = Turn {
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        assert_eq!(server.read().await.unwrap()["method"], "session/prompt");
        revoked.store(true, std::sync::atomic::Ordering::SeqCst);
        steer.send("correction".into()).unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    let error = result.err().unwrap();
    assert!(error.to_string().contains("Review authorization revoked"));
    assert!(deliveries.lock().unwrap().is_empty());
}

#[tokio::test]
async fn steer_during_final_usage_save_does_not_start_another_prompt() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let (receipts, mut pending) = mpsc::unbounded_channel();
    host.usage_receipts = Some(receipts);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let (steer, rx) = mpsc::unbounded_channel();
    let turn = Turn {
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        finish(&mut server, &primary, json!({"inputTokens": 7})).await;
        let persist = pending.recv().await.unwrap();
        steer.send("late".into()).unwrap();
        persist.send(()).unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap().usage.tokens_read, 7);
}

#[tokio::test]
async fn dialog_leaves_steer_pending_after_primary_finishes_and_tool_clears_progress() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut dialogs) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let (steer, rx) = mpsc::unbounded_channel();
    let turn = Turn {
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"text":"progress"}}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool"}),
        )
        .await;
        permission(&mut server, 100).await;
        let (_, answer) = dialogs.recv().await.unwrap();
        steer.send("continue".into()).unwrap();
        finish(&mut server, &primary, Value::Null).await;
        // The unsupported request is a barrier behind the primary reply.
        server
            .send(json!({"id":101,"method":"unknown","params":{"sessionId":"s"}}))
            .await
            .unwrap();
        assert_eq!(server.read().await.unwrap()["error"]["code"], -32601);
        answer.send(json!({})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 100);
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    let outcome = outcome.unwrap();
    assert_eq!(outcome.text, "");
    assert_eq!(outcome.request_usage.len(), 1);
    assert!(host.events.iter().any(|event| event.body() == "progress"));
}

#[tokio::test]
async fn steered_prompt_outlives_original_rpc_and_dialogs_remain_correlated() {
    let (mut client, mut server) = wires();
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    write_json(
        &path,
        &Session {
            provider: None,
            completed_compaction_ids: Default::default(),
            last_session_usd: None,
            opencode_context: None,
            session_id: "s".into(),
            cwd: root.clone(),
            commands: Value::Null,
            images: None,
            config: Value::Null,
            writable_agent: None,
        },
    )
    .unwrap();
    let (steer, rx) = mpsc::unbounded_channel();
    let (mut host, mut qrx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        resume: true,
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot_with_images(&mut server, "session/load", true).await;
        let original = server.read().await.unwrap();
        assert_eq!(original["method"], "session/prompt");
        for (id, title) in [("1", "write"), ("2", "read")] {
            update(&mut server,json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"status":"pending"})).await;
        }
        update(&mut server, json!({"sessionUpdate":"tool_call_update","toolCallId":"1","kind":"edit","rawInput":{"path":"file"}})).await;
        server.send(json!({"id":100, "method":"session/request_permission",
            "params":{"sessionId":"s","toolCall":{"toolCallId":"1"},"options":[{"kind":"reject_once","optionId":"deny","name":"Deny"}]}})).await.unwrap();
        let denied = server.read().await.unwrap();
        assert_eq!(denied["id"], 100);
        assert_eq!(denied["result"]["outcome"]["optionId"], "deny");
        permission(&mut server, 101).await;
        permission(&mut server, 102).await;
        let (id, first) = qrx.recv().await.unwrap();
        assert_eq!(id, 101);
        let mut request = Steer::from("steer me");
        let path = root.join("sample.png");
        std::fs::write(&path, b"abc").unwrap();
        request.images.push(HarnessImageAttachment {
            name: "sample.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 3,
            path,
        });
        steer.send(request).unwrap();
        update(&mut server,json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed","content":[{"type":"diff","path":"result","oldText":"old","newText":"new"}]})).await;
        first.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 101);
        let (id, second) = qrx.recv().await.unwrap();
        assert_eq!(id, 102);
        second.send(json!({"choice":2})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 102);
        let steering = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"plan","entries":[
                {"content":"Review","priority":"medium","status":"in_progress"}
            ]}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","used":42,"size":100}),
        )
        .await;
        let live = json!({"sessionUpdate":"usage_update","promptId":steering["id"],"usage":{"inputTokens":8,"outputTokens":3,"model":"Claude Sonnet 4.6 (Thinking)"}});
        update(&mut server, live.clone()).await;
        update(&mut server, live).await;
        assert_eq!(steering["params"]["prompt"][0]["text"], "steer me");
        assert_eq!(steering["params"]["prompt"][1]["data"], "YWJj");
        server
            .send(json!({"id":original["id"],"result":{"stopReason":"end_turn"}}))
            .await
            .unwrap();

        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"plan","promptId":original["id"],"entries":[]}),
        )
        .await;
        server
            .send(
                json!({"method":"session/update","params":{"sessionId":"other",
            "update":{"sessionUpdate":"usage_update","used":99,"size":100}}}),
            )
            .await
            .unwrap();
        steer.send("last steer".into()).unwrap();
        let late = server.read().await.unwrap();
        steer.send("refused".into()).unwrap();
        let refused = server.read().await.unwrap();
        server
            .send(json!({"id":refused["id"],"result":{"stopReason":"refusal"}}))
            .await
            .unwrap();
        steer.send("uncertain".into()).unwrap();
        let uncertain = server.read().await.unwrap();
        server.send(json!({"id":uncertain["id"],"error":{"code":-32603,"message":"could not determine whether prompt was rejected"}})).await.unwrap();
        server.send(json!({"id":steering["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":5,"outputTokens":3}}})).await.unwrap();
        server
            .send(json!({"id":late["id"],"error":{"code":-1,"message":"declined"}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    let result = result.unwrap();
    assert!(host.opened);
    assert_eq!(host.progress.context.unwrap().percent(), Some(42));
    assert_eq!(host.progress.entries[0].text, "Review");
    assert_eq!(result.text, "done");
    assert_eq!(result.usage.tool_calls, 2);
    assert_eq!(result.usage.tokens_read, 8);
    // A refusal is a completed RPC, unlike the two JSON-RPC errors.
    assert_eq!(result.request_usage.len(), 3);
    assert_eq!(
        result.request_usage[0].turn_id,
        result.request_usage[2].turn_id
    );
    assert_eq!(host.snapshots.last(), Some(&result.request_usage));
    assert_eq!(
        result.request_usage[1].model.as_deref(),
        Some("Claude Sonnet 4.6 (Thinking)")
    );
    assert_eq!(
        result.request_usage[0].turn_id,
        result.request_usage[1].turn_id
    );
    assert!(
        host.events
            .iter()
            .any(|e| e.body().contains("Steering input was declined"))
    );
    assert!(
        !host
            .events
            .iter()
            .any(|e| e.body().contains("could not determine"))
    );
    assert!(host.events.iter().any(|e| e.body().contains("+new")));
}

#[tokio::test]
async fn opencode_steering_uses_extension_and_preserves_delivery_states() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let (steer, rx) = mpsc::unbounded_channel();
    let (mut host, _qrx) = test_host();
    let deliveries: DeliveryLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    host.deliveries = Some(deliveries.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("opencode/deepseek-v4.1-flash-free".into()),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let init = server.read().await.unwrap();
        assert_eq!(init["method"], "initialize");
        server
            .send(json!({
                "id": init["id"],
                "result": {
                    "protocolVersion": 1,
                    "agentCapabilities": {"loadSession": true},
                    "_meta": {"steering": {"supported": true}}
                }
            }))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        assert_eq!(new["method"], "session/new");
        let settings = json!({
            "sessionId": "s",
            "configOptions": [
                {"id":"model","category":"model","currentValue":"opencode/deepseek-v4.1-flash-free","options":[
                    {"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}
                ]},
                {"id":"effort","category":"thought_level","currentValue":"default","options":[
                    {"value":"default","name":"Default"},
                    {"value":"high","name":"High"}
                ]},
                {"id":"mode","category":"mode","currentValue":"build","options":[
                    {"value":"build","name":"Build"},
                    {"value":"forgra-readonly","name":"Forgra Read-only"}
                ]}
            ]
        });
        server
            .send(json!({"id": new["id"], "result": settings}))
            .await
            .unwrap();
        let primary = server.read().await.unwrap();
        assert_eq!(primary["method"], "session/prompt");

        let request = Steer::from("injected");
        let injected_id = request.id;
        steer.send(request).unwrap();
        let injected = server.read().await.unwrap();
        assert_eq!(injected["method"], "_session/steering");
        assert_eq!(injected["params"]["prompt"][0]["text"], "injected");
        server
            .send(json!({"id": injected["id"], "result": {"outcome": "injected"}}))
            .await
            .unwrap();

        let request = Steer::from("queued");
        let queued_id = request.id;
        steer.send(request).unwrap();
        let queued = server.read().await.unwrap();
        assert_eq!(queued["method"], "_session/steering");
        server
            .send(json!({
                "id": queued["id"],
                "error": {"code": -32602, "message": "no active turn to steer"}
            }))
            .await
            .unwrap();

        let request = Steer::from("uncertain");
        let uncertain_id = request.id;
        steer.send(request).unwrap();
        let uncertain = server.read().await.unwrap();
        assert_eq!(uncertain["method"], "_session/steering");
        server
            .send(json!({
                "id": uncertain["id"],
                "error": {"code": -32603, "message": "could not determine whether steering was accepted"}
            }))
            .await
            .unwrap();

        let gone = tokio::time::timeout(Duration::from_millis(200), server.read()).await;
        assert!(gone.is_err(), "uncertain steering must not be auto-resent");
        server
            .send(json!({
                "id": primary["id"],
                "result": {"stopReason": "end_turn", "usage": {"inputTokens": 4, "outputTokens": 2}}
            }))
            .await
            .unwrap();
        (injected_id, queued_id, uncertain_id)
    };
    let (result, (injected_id, queued_id, uncertain_id)) =
        tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            )
        })
        .await
        .unwrap();
    result.unwrap();
    let deliveries = deliveries.lock().unwrap().clone();
    let statuses = |id| {
        deliveries
            .iter()
            .filter(|(delivery_id, _)| *delivery_id == id)
            .map(|(_, state)| *state)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        statuses(injected_id),
        [Delivery::Dispatched, Delivery::Accepted]
    );
    assert_eq!(
        statuses(queued_id),
        [Delivery::Dispatched, Delivery::Queued]
    );
    assert_eq!(
        statuses(uncertain_id),
        [Delivery::Dispatched, Delivery::Unconfirmed]
    );
    assert!(host.events.iter().any(|event| {
        event
            .body()
            .contains("Warning: OpenCode uses its configured primary agent")
    }));
}

#[tokio::test]
async fn opencode_resolves_display_model_and_resets_default_effort() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("DeepSeek V4.1 Flash Free".into()),
        effort: Some("default".into()),
        ..Default::default()
    };
    let turn = test_turn(&root, &env, &opts);
    let config = |model: &str, effort: &str| {
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"opencode/other","name":"Other"},
                {"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":effort,"options":[
                {"value":"default","name":"Default"},
                {"value":"high","name":"High"}
            ]}
        ])
    };
    let mut session = Session {
        provider: Some(crate::workflows::types::HarnessKind::OpenCode),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: config("opencode/other", "high"),
        commands: Value::Null,
        images: Some(false),
        writable_agent: None,
    };
    let script = async {
        let model = server.read().await.unwrap();
        assert_eq!(model["method"], "session/set_config_option");
        assert_eq!(model["params"]["configId"], "model");
        assert_eq!(
            model["params"]["value"],
            "opencode/deepseek-v4.1-flash-free"
        );
        server
            .send(json!({
                "id": model["id"],
                "result": {"configOptions": config("opencode/deepseek-v4.1-flash-free", "high")}
            }))
            .await
            .unwrap();
        let effort = server.read().await.unwrap();
        assert_eq!(effort["method"], "session/set_config_option");
        assert_eq!(effort["params"]["configId"], "effort");
        assert_eq!(effort["params"]["value"], "default");
        server
            .send(json!({
                "id": effort["id"],
                "result": {"configOptions": config("opencode/deepseek-v4.1-flash-free", "default")}
            }))
            .await
            .unwrap();
    };
    let mut updates = Vec::new();
    let (result, ()) = tokio::join!(
        client.configure_opencode_session(&turn, &mut session, &mut updates),
        script
    );
    result.unwrap();
    assert_eq!(
        session.current_value("model"),
        Some("opencode/deepseek-v4.1-flash-free")
    );
    assert_eq!(session.current_value("thought_level"), Some("default"));
}

#[tokio::test]
async fn opencode_effort_discovery_learns_each_offered_model_and_deletes_session() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str| {
        let mut options = vec![json!({
            "id": "model",
            "category": "model",
            "currentValue": model,
            "options": [
                {"value": "p/one", "name": "One"},
                {"value": "p/two", "name": "Two"},
                {"value": "p/plain", "name": "Plain"}
            ]
        })];
        let efforts = match model {
            "p/one" => Some(json!([
                {"value": "low", "name": "Low"},
                {"value": "default", "name": "Default"}
            ])),
            "p/two" => Some(json!([
                {"value": "none", "name": "None"},
                {"value": "low", "name": "Low"},
                {"value": "default", "name": "Default"}
            ])),
            _ => None,
        };
        if let Some(efforts) = efforts {
            options.push(json!({
                "id": "effort",
                "category": "thought_level",
                "currentValue": "default",
                "options": efforts
            }));
        }
        Value::Array(options)
    };
    let models = vec![
        "p/one".to_owned(),
        "p/two".to_owned(),
        "p/plain".to_owned(),
        "missing".to_owned(),
    ];
    let script = async {
        let init = server.read().await.unwrap();
        assert_eq!(init["method"], "initialize");
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        assert_eq!(new["method"], "session/new");
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one")}
            }))
            .await
            .unwrap();
        for model in ["p/one", "p/two", "p/plain"] {
            let select = server.read().await.unwrap();
            assert_eq!(select["method"], "session/set_config_option");
            assert_eq!(select["params"]["sessionId"], "probe");
            assert_eq!(select["params"]["configId"], "model");
            assert_eq!(select["params"]["value"], model);
            server
                .send(json!({
                    "id": select["id"],
                    "result": {"configOptions": config(model)}
                }))
                .await
                .unwrap();
        }
        let delete = server.read().await.unwrap();
        assert_eq!(delete["method"], "session/delete");
        assert_eq!(delete["params"]["sessionId"], "probe");
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        probe_opencode_model_efforts(&mut client, &root, &models),
        script
    );
    let efforts = result.unwrap();
    assert_eq!(efforts["p/one"], ["low"]);
    assert_eq!(efforts["p/two"], ["none", "low"]);
    assert!(efforts["p/plain"].is_empty());
    assert!(!efforts.contains_key("missing"));
}

#[tokio::test]
async fn opencode_effort_discovery_continues_after_per_model_failures() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str| {
        let efforts = match model {
            "p/one" => json!([{"value":"low","name":"Low"},{"value":"default","name":"Default"}]),
            "p/two" => json!([{"value":"high","name":"High"},{"value":"default","name":"Default"}]),
            _ => json!([{"value":"default","name":"Default"}]),
        };
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"p/one","name":"One"},
                {"value":"p/bad","name":"Bad"},
                {"value":"p/no-config","name":"No Config"},
                {"value":"p/two","name":"Two"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":"default","options":efforts}
        ])
    };
    let models = vec![
        "p/one".to_owned(),
        "p/bad".to_owned(),
        "p/no-config".to_owned(),
        "p/two".to_owned(),
    ];
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one")}
            }))
            .await
            .unwrap();
        for model in ["p/one", "p/bad", "p/no-config", "p/two"] {
            let select = server.read().await.unwrap();
            assert_eq!(select["params"]["value"], model);
            match model {
                "p/bad" => server
                    .send(json!({
                        "id": select["id"],
                        "error": {"code": -32603, "message": "model selection failed"}
                    }))
                    .await
                    .unwrap(),
                "p/no-config" => server
                    .send(json!({"id": select["id"], "result": {}}))
                    .await
                    .unwrap(),
                _ => server
                    .send(json!({
                        "id": select["id"],
                        "result": {"configOptions": config(model)}
                    }))
                    .await
                    .unwrap(),
            }
        }
        let delete = server.read().await.unwrap();
        assert_eq!(delete["method"], "session/delete");
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        probe_opencode_model_efforts_outcome(&mut client, &root, &models),
        script
    );
    let probe = result.unwrap();
    assert_eq!(probe.discovery.efforts["p/one"], ["low"]);
    assert_eq!(probe.discovery.efforts["p/two"], ["high"]);
    assert!(!probe.discovery.efforts.contains_key("p/bad"));
    assert!(!probe.discovery.efforts.contains_key("p/no-config"));
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/bad") && warning.contains("model selection failed")),
        "{:?}",
        probe.discovery.warnings
    );
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/no-config")
                && warning.contains("omitted config options")),
        "{:?}",
        probe.discovery.warnings
    );
}

#[tokio::test]
async fn opencode_effort_discovery_rejects_unconfirmed_model_selection() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str, effort: &str| {
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"p/one","name":"One"},
                {"value":"p/two","name":"Two"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":"default","options":[
                {"value":effort,"name":effort},
                {"value":"default","name":"Default"}
            ]}
        ])
    };
    let models = vec!["p/one".to_owned(), "p/two".to_owned()];
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one", "low")}
            }))
            .await
            .unwrap();
        let first = server.read().await.unwrap();
        assert_eq!(first["params"]["value"], "p/one");
        server
            .send(json!({
                "id": first["id"],
                "result": {"configOptions": config("p/one", "low")}
            }))
            .await
            .unwrap();
        let second = server.read().await.unwrap();
        assert_eq!(second["params"]["value"], "p/two");
        server
            .send(json!({
                "id": second["id"],
                "result": {"configOptions": config("p/one", "high")}
            }))
            .await
            .unwrap();
        let delete = server.read().await.unwrap();
        assert_eq!(delete["method"], "session/delete");
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        probe_opencode_model_efforts_outcome(&mut client, &root, &models),
        script
    );
    let probe = result.unwrap();
    assert_eq!(probe.discovery.efforts["p/one"], ["low"]);
    assert!(!probe.discovery.efforts.contains_key("p/two"));
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/two") && warning.contains("did not confirm")),
        "{:?}",
        probe.discovery.warnings
    );
}

#[tokio::test(start_paused = true)]
async fn opencode_effort_discovery_timeout_still_deletes_session() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = json!([
        {"id":"model","category":"model","currentValue":"p/one","options":[
            {"value":"p/one","name":"One"}
        ]},
        {"id":"effort","category":"thought_level","currentValue":"default","options":[
            {"value":"low","name":"Low"}
        ]}
    ]);
    let models = vec!["p/one".to_owned()];
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config}
            }))
            .await
            .unwrap();
        let select = server.read().await.unwrap();
        assert_eq!(select["method"], "session/set_config_option");
        // Leave the selection unanswered until the discovery deadline expires.
        let delete = server.read().await.unwrap();
        assert_eq!(delete["method"], "session/delete");
        assert_eq!(delete["params"]["sessionId"], "probe");
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        probe_opencode_model_efforts_outcome(&mut client, &root, &models),
        script
    );
    let probe = result.unwrap();
    assert!(probe.timed_out);
    assert!(probe.cleanup_error.is_none());
    assert!(probe.discovery.efforts.is_empty());
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("timed out")),
        "{:?}",
        probe.discovery.warnings
    );
}

#[tokio::test]
async fn opencode_effort_discovery_reports_session_delete_failure() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = json!([
        {"id":"model","category":"model","currentValue":"p/one","options":[
            {"value":"p/one","name":"One"}
        ]},
        {"id":"effort","category":"thought_level","currentValue":"default","options":[
            {"value":"low","name":"Low"}
        ]}
    ]);
    let models = vec!["p/one".to_owned()];
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config}
            }))
            .await
            .unwrap();
        let select = server.read().await.unwrap();
        server
            .send(json!({
                "id": select["id"],
                "result": {"configOptions": config}
            }))
            .await
            .unwrap();
        let delete = server.read().await.unwrap();
        assert_eq!(delete["method"], "session/delete");
        server
            .send(json!({
                "id": delete["id"],
                "error": {"code": -32603, "message": "delete failed"}
            }))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        probe_opencode_model_efforts(&mut client, &root, &models),
        script
    );
    let error = format!("{:#}", result.unwrap_err());
    assert!(
        error.contains("deleting OpenCode discovery session"),
        "{error}"
    );
    assert!(error.contains("delete failed"), "{error}");
}

#[tokio::test]
async fn opencode_read_only_mode_restores_the_writable_primary_agent() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let config = |mode: &str| {
        json!([
            {"id":"model","category":"model","currentValue":"opencode/deepseek-v4.1-flash-free","options":[
                {"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek"}
            ]},
            {"id":"mode","category":"mode","currentValue":mode,"options":[
                {"value":"custom-primary","name":"Custom primary"},
                {"value":"build","name":"Build"},
                {"value":"forgra-readonly","name":"Read-only"}
            ]}
        ])
    };
    let mut session = Session {
        provider: Some(crate::workflows::types::HarnessKind::OpenCode),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: config("custom-primary"),
        commands: Value::Null,
        images: Some(false),
        writable_agent: None,
    };
    let read_only_turn = Turn {
        read_only: true,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let select = server.read().await.unwrap();
        assert_eq!(select["method"], "session/set_config_option");
        assert_eq!(select["params"]["configId"], "mode");
        assert_eq!(select["params"]["value"], "forgra-readonly");
        server
            .send(json!({
                "id": select["id"],
                "result": {"configOptions": config("forgra-readonly")}
            }))
            .await
            .unwrap();
    };
    let current_config = session.config.clone();
    let (resolution, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            client.configure_mode(&read_only_turn, &mut session, &current_config, &[]),
            script
        )
    })
    .await
    .unwrap();
    let resolution = resolution.unwrap();
    assert_eq!(resolution.provider_setting, "forgra-readonly");
    assert_eq!(session.writable_agent.as_deref(), Some("custom-primary"));

    let writable_turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let select = server.read().await.unwrap();
        assert_eq!(select["method"], "session/set_config_option");
        assert_eq!(select["params"]["configId"], "mode");
        assert_eq!(select["params"]["value"], "custom-primary");
        server
            .send(json!({
                "id": select["id"],
                "result": {"configOptions": config("custom-primary")}
            }))
            .await
            .unwrap();
    };
    let current_config = session.config.clone();
    let (resolution, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            client.configure_mode(&writable_turn, &mut session, &current_config, &[]),
            script
        )
    })
    .await
    .unwrap();
    let resolution = resolution.unwrap();
    assert_eq!(resolution.provider_setting, "custom-primary");
    assert_eq!(
        resolution.provider_sandbox.as_deref(),
        Some("provider local permissions")
    );
    assert_eq!(session.current_value("mode"), Some("custom-primary"));

    for (agent, expected) in [(Some("build"), "build"), (None, "custom-primary")] {
        let opts = HarnessOptions {
            opencode_agent: agent.map(str::to_owned),
            ..Default::default()
        };
        let turn = Turn {
            read_only: false,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let request = server.read().await.unwrap();
            assert_eq!(request["params"]["value"], expected);
            server
                .send(json!({"id":request["id"],"result":{"configOptions":config(expected)}}))
                .await
                .unwrap();
        };
        let current = session.config.clone();
        let (resolution, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(
                client.configure_mode(&turn, &mut session, &current, &[]),
                script
            )
        })
        .await
        .unwrap();
        assert_eq!(resolution.unwrap().provider_setting, expected);
    }
}

#[tokio::test]
async fn cancel_with_pending_permission_discards_its_reply() {
    let (mut c, mut s) = wires();
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let (mut host, mut questions) = test_host();
    let token = CancellationToken::new();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        cancellation: token.clone(),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut s, "session/new").await;
        let msg = s.read().await.unwrap();
        let cost = json!({"sessionUpdate":"usage_update","size":1000,"used":50,"cost":{"currency":"USD","amount":0.20}});
        update(&mut s, cost.clone()).await;
        update(&mut s, cost).await;
        permission(&mut s, 7).await;
        let (_, answer) = questions.recv().await.unwrap();
        token.cancel();
        let cancel = s.read().await.unwrap();
        assert_eq!(cancel["method"], "session/cancel");
        assert_eq!(cancel["params"]["sessionId"], "s");
        s.send(json!({"id":msg["id"],"result":{"stopReason":"cancelled"}}))
            .await
            .unwrap();
        answer
    };
    let (result, late) = tokio::join!(
        run_connected(&mut c, turn, &mut host, Duration::ZERO),
        script
    );
    assert!(result.is_err());
    assert!(late.send(json!(true)).is_err());
    assert_eq!(host.snapshots.len(), 1);
    let report = &host.snapshots[0][0];
    assert!(report.reported_turn_usd.is_none());
    assert_eq!(
        report.reported_turn_usd_partial.as_ref().unwrap().as_f64(),
        Some(0.20)
    );
    assert!(report.usage().is_empty());
}

#[tokio::test]
async fn failed_session_binding_or_missing_provider_session_never_sends_a_prompt() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    for resume in [false, true] {
        let (mut client, mut server) = wires();
        let path = if resume {
            root.join("acp.json")
        } else {
            root.clone()
        };
        if resume {
            write_json(
                &path,
                &Session {
                    provider: None,
                    completed_compaction_ids: Default::default(),
                    last_session_usd: None,
                    opencode_context: None,
                    session_id: "missing".into(),
                    cwd: root.clone(),
                    config: Value::Null,
                    commands: Value::Null,
                    images: None,
                    writable_agent: None,
                },
            )
            .unwrap();
        }
        let (mut host, _rx) = test_host();
        let turn = Turn {
            prompt: "saved prompt",
            session_file: Some(&path),
            resume,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            if resume {
                let init = server.read().await.unwrap();
                server.send(json!({"id":init["id"], "result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
                let load = server.read().await.unwrap();
                assert_eq!(load["method"], "session/load");
                server.send(json!({"id":load["id"],"error":{"code":-32001,"message":"Unknown session"}})).await.unwrap();
            } else {
                boot(&mut server, "session/new").await;
            }
        };
        let (outcome, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        assert!(outcome.is_err() && !host.opened && host.events.is_empty());
        if resume {
            assert_eq!(read_json::<Session>(&path).unwrap().session_id, "missing");
        }
        drop(client);
        assert!(server.lines.next_line().await.unwrap().is_none());
    }
}

fn plan_question_dialog(edit_schema: impl FnOnce(&mut Value)) -> AcpDialog {
    let mut request: Value = serde_json::from_str(
        include_str!("../../tests/fixtures/antigravity-plan-questions.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    edit_schema(&mut request["params"]["requestedSchema"]);
    AcpDialog::new(
        &request,
        &HarnessOptions::default(),
        false,
        Utf8Path::new("."),
    )
    .unwrap()
    .unwrap()
}

fn form_request(schema: &Value) -> Value {
    json!({"id":87,"method":"elicitation/create","params":{
        "sessionId":"s","message":"Configure","requestedSchema":schema
    }})
}

fn form_dialog(schema: &Value) -> AcpDialog {
    AcpDialog::new(
        &form_request(schema),
        &HarnessOptions::default(),
        false,
        Utf8Path::new("."),
    )
    .unwrap()
    .unwrap()
}

fn opencode_dialog(schema: &Value, message: Option<&str>) -> AcpDialog {
    let mut params = json!({"sessionId":"s","requestedSchema":schema});
    if let Some(message) = message {
        params["message"] = json!(message);
    }
    AcpDialog::new_for(
        Provider::OpenCode,
        &json!({"id":87,"method":"elicitation/create","params":params}),
        &HarnessOptions::default(),
        false,
        Utf8Path::new("."),
    )
    .unwrap()
    .unwrap()
}

fn live_answer(selected_index: usize, notes: &str) -> HarnessLiveAnswer {
    HarnessLiveAnswer {
        selected_index,
        selected_indices: Vec::new(),
        notes: Some(notes.to_owned()),
        answer: Value::Null,
    }
}

fn multi_live_answer(selected_indices: &[usize], notes: Option<&str>) -> HarnessLiveAnswer {
    HarnessLiveAnswer {
        selected_index: selected_indices.first().copied().unwrap_or_default(),
        selected_indices: selected_indices.to_vec(),
        notes: notes.map(str::to_owned),
        answer: Value::Null,
    }
}

#[tokio::test]
async fn bad_forms_and_unusable_permissions_reply_without_opening_a_dialog() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let external = root.join("external.json");
    write_json(&external, &json!({"type":"object"})).unwrap();
    let file_url = url::Url::from_file_path(&external).unwrap();
    let (mut client, mut server) = wires();
    let (mut host, mut dialogs) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        for schema in [
            Value::Null,
            json!({"type":"string"}),
            json!({"$defs":{"text":{"type":"string"}},"$ref":"#/$defs/text"}),
            json!({"type":"object","definitions":{"alias":{"$ref":"#/definitions/value"},
                "value":{"type":["string","null"]}},"$ref":"#/definitions/alias"}),
            json!({"$defs":{"text":{"$anchor":"text","type":"string"}},"$ref":"#text"}),
            json!({"type":"object","properties":[]}),
            json!({"type":"object","properties":{"n":{"type":"invalid"}}}),
            json!({"type":"object","properties":{"n":{"$ref":"#/$defs/missing"}}}),
            json!({"type":"object","properties":{"n":{"$ref":"https://example.invalid/schema"}}}),
            json!({"type":"object","$ref":file_url.as_str()}),
        ] {
            // A resumed decline would bypass validation of the supplied content.
            let decline = encode_dialog_selection(json!({"index":2}));
            assert!(validate_form_answer(&schema, decline).is_err(), "{schema}");
            server.send(form_request(&schema)).await.unwrap();
            let error = server.read().await.unwrap();
            assert_eq!(error["id"], 87);
            assert_eq!(error["error"]["code"], -32602, "{schema}");
        }
        for options in [
            json!([]),
            json!([{"name":"Allow","optionId":" "}]),
            json!([{"name":"Allow","optionId":"id"},{"name":"Deny","optionId":"id"}]),
        ] {
            server
                .send(json!({"id":88,"method":"session/request_permission",
                "params":{"sessionId":"s","options":options}}))
                .await
                .unwrap();
            let cancelled = server.read().await.unwrap();
            assert_eq!(cancelled["id"], 88);
            assert_eq!(cancelled["result"]["outcome"]["outcome"], "cancelled");
        }
        server
            .send(form_request(&json!({"type":"object"})))
            .await
            .unwrap();
        let (id, reply) = dialogs.recv().await.unwrap();
        assert_eq!(id, 87);
        reply.send(json!({"action":"decline"})).unwrap();
        assert_eq!(server.read().await.unwrap()["result"]["action"], "decline");
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    result.unwrap();
}

#[tokio::test]
async fn mixed_choices_keep_typed_values_and_root_definitions() {
    let schema = json!({
        "type":"object",
        "$defs":{
            "count":{"type":"integer","minimum":1},
            "disabled":{"const":false,"title":"Disabled"},
            "answer":{"$anchor":"answer","title":"Preset","const":42},
            "alias":{"$ref":"#answer"},
            "preset":{"anyOf":[{"$ref":"#/$defs/alias"},{"type":"string"}]}
        },
        "properties":{
            "count":{"oneOf":[{"$ref":"#/$defs/disabled"},{"$ref":"#/$defs/count"}]},
            "extra":{"$ref":"#/$defs/count"},
            "preset":{"$ref":"#/$defs/preset"}
        },
        "required":["count","preset"]
    });
    let dialog = form_dialog(&schema);
    let mut steps = [
        ("Other", "0"),
        ("Other", "7"),
        ("Other", "5"),
        ("Preset", ""),
    ]
    .into_iter();
    let reply = dialog
        .interact(|q| {
            let (action, notes) = steps.next().expect("unexpected prompt");
            let index = q.options.iter().position(|o| o.label == action).unwrap();
            std::future::ready(Ok(live_answer(index, notes)))
        })
        .await
        .unwrap();
    assert!(steps.next().is_none());
    let values = json!({"count":7,"extra":5,"preset":42});
    let accepted = validate_form_answer(&schema, values.clone()).unwrap();
    assert_eq!(accepted, json!({"action":"accept","content":values}));
    assert!(matches!(reply, DialogAnswer::Reply(v) if v == accepted));
}

#[tokio::test]
async fn whole_form_retries_invalid_json_and_schema_errors_with_local_references() {
    let schema = json!({
        "definitions":{"answer":{"type":"object","required":["note"],"properties":{"note":{"type":"string"}}}},
        "$ref":"#/definitions/answer"
    });
    let dialog = form_dialog(&schema);
    let mut answers = ["{", "{}", r#"{"note":"hello"}"#].into_iter().enumerate();
    let result = dialog
        .interact(|q| {
            let (attempt, text) = answers.next().expect("unexpected retry");
            assert_eq!(q.options[0].label, "Other");
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                    other_index: Some(0),
                    multi: false,
                }
            );
            assert_eq!(q.question.contains("Form validation failed"), attempt > 0);
            std::future::ready(Ok(live_answer(0, text)))
        })
        .await
        .unwrap();
    assert!(answers.next().is_none());
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"note":"hello"}}))
    );
    for (index, action) in [(1, "decline"), (2, "cancel")] {
        let result = form_dialog(&json!({"type":"object","properties":{}}))
            .interact(|_| std::future::ready(Ok(live_answer(index, ""))))
            .await
            .unwrap();
        assert!(matches!(result, DialogAnswer::Reply(v) if v == json!({"action":action})));
    }
}

#[test]
fn queued_form_exchanges_preserve_field_identity_choices_and_secrets() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "mode":{"description":"Which mode?", "enum":["a","b"],"enumNames":["Alpha (recommended)","Beta"]},
            "note":{"type":"string","title":"Why?"}
        }
    }));
    let id = dialog.queued_form_identity().unwrap();
    let pending = id.form_events(None);
    let restored: crate::user_questions::ExplainIdentity =
        serde_json::from_value(serde_json::to_value(&id).unwrap()).unwrap();
    let completed = restored.form_events(Some(
        &json!({"action":"accept","content":{"mode":"a","note":"  Line\n\n界"}}),
    ));
    assert_eq!(completed.len(), 2);
    for (before, after) in pending.iter().zip(&completed) {
        assert!(before.body().is_empty());
        assert_eq!(before.item_id(), after.item_id());
    }
    assert_eq!(
        completed[0].body(),
        "> **Model** Which mode?\n>\n> **You** Alpha\n"
    );
    assert!(completed[1].body().contains("> **You**   Line\n>\n> 界"));
    let private = form_dialog(
        &json!({"type":"object","properties":{"value":{"type":"string","writeOnly":true}}}),
    );
    let events = private
        .queued_form_identity()
        .unwrap()
        .form_events(Some(&json!({"content":{"value":"private-text"}})));
    assert!(events[0].body().contains("[REDACTED]"));
    assert!(
        !crate::artifacts::encode_transcript_event(&events[0])
            .unwrap()
            .contains("private-text")
    );
}

#[test]
fn queued_form_exchanges_use_provider_companions_and_referenced_labels() {
    let id = plan_question_dialog(|_| {}).queued_form_identity().unwrap();
    let answer = id.form_events(Some(&json!({"content":{"q1_other":"my choice"}})));
    assert_eq!(answer.len(), 1);
    assert!(answer[0].body().contains("> **You** my choice"));

    let schema = json!({
        "type":"object","required":["mode"],
        "$defs":{"choice":{"type":"string","enum":["a","b"],"enumNames":["Alpha","Beta"]}},
        "properties":{
            "mode":{"$ref":"#/$defs/choice","description":"Mode?"},
            "mode_custom":{"type":"string"},
            "tags":{"type":"array","items":{"$ref":"#/$defs/choice"}},
            "tags_custom":{"type":"string"}
        }
    });
    let id = opencode_dialog(&schema, None)
        .queued_form_identity()
        .unwrap();
    assert_eq!(id.form_events(None).len(), 2);
    let answer = id.form_events(Some(&json!({"content":{
        "mode":"a","mode_custom":"custom","tags":["b"],"tags_custom":"extra"
    }})));
    assert_eq!(answer[0].body(), "> **Model** Mode?\n>\n> **You** custom\n");
    assert!(answer[1].body().contains("> **You** Beta  \n> extra"));
    let answer = id.form_events(Some(&json!({"content":{"mode":"b"}})));
    assert!(answer[0].body().contains("> **You** Beta"));
    assert_eq!(answer[1].status(), Some("unanswered"));
}

#[tokio::test]
async fn opencode_form_exchange_checks_message_and_description_before_retries() {
    for (message, description) in [("Enter password", "Value?"), ("Configure", "Password?")] {
        let schema = json!({"type":"object","properties":{
            "value":{"type":"string","description":description,"enum":["a","b"]},
            "value_custom":{"type":"string","minLength":5}
        }});
        let dialog = opencode_dialog(&schema, Some(message));
        let id = dialog.queued_form_identity().unwrap();
        let reply = json!({"content":{"value_custom":"orchid"}});
        let events = id.form_events(Some(&reply));
        assert_eq!(events.len(), 1);
        assert!(events[0].body().contains("[REDACTED]"));
        assert!(
            !crate::artifacts::encode_transcript_event(&events[0])
                .unwrap()
                .contains("orchid")
        );
        let rejected = id.rejected_form_events("Configure", &json!({"value_custom":"bad"}));
        assert!(rejected[0].body().contains("[REDACTED]"));
        assert!(
            !crate::artifacts::encode_transcript_event(&rejected[0])
                .unwrap()
                .contains("\"bad\"")
        );
        let mut retry = false;
        dialog
            .interact(|q| {
                let id = q.explain.unwrap();
                assert!(id.secret);
                assert_eq!(id.decision.as_deref(), Some(description));
                assert_eq!(id.retry, retry);
                let notes = if retry { "orchid" } else { "bad" };
                retry = true;
                std::future::ready(Ok(live_answer(2, notes)))
            })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn acp_form_transcript_sensitivity_covers_password_and_write_only_fields() {
    for (field, secret) in [
        (json!({"type":"string","format":"password"}), true),
        (json!({"type":"string","writeOnly":true}), true),
        (json!({"type":"string"}), false),
    ] {
        let schema = json!({"type":"object","properties":{"value":field}});
        for dialog in [form_dialog(&schema), opencode_dialog(&schema, None)] {
            let result = dialog
                .interact(|q| {
                    assert!(matches!(
                        q.kind,
                        crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion { .. }
                    ));
                    assert_eq!(q.explain.unwrap().secret, secret);
                    std::future::ready(Ok(live_answer(0, "orchid")))
                })
                .await
                .unwrap();
            assert!(matches!(result, DialogAnswer::Reply(v) if v["content"]["value"] == "orchid"));
        }
    }
}

#[tokio::test]
async fn explain_acp_sensitivity_includes_references() {
    for key in ["isSensitive", "is_secret", "writeOnly"] {
        for referenced in [false, true] {
            for secret in [false, true] {
                let dialog = plan_question_dialog(|schema| {
                    if referenced {
                        schema["$defs"]["choice"][key] = json!(secret);
                        schema["properties"]["q1"]["$ref"] = json!("#/$defs/choice");
                    } else {
                        schema["properties"]["q1"][key] = json!(secret);
                    }
                });
                dialog
                    .interact(|q| {
                        assert_eq!(q.explain.unwrap().secret, secret);
                        std::future::ready(Ok(live_answer(0, "")))
                    })
                    .await
                    .unwrap();
            }
        }
    }
}

#[tokio::test]
async fn acp_question_preserves_model_choices_and_requires_nonblank_other() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["q1"] =
            json!({"title":"Choose", "enum":[42,false], "enumNames":["Skip","Decline"]});
    });
    for (index, expected) in [
        (0, json!({"q1":42})),
        (1, json!({"q1":false})),
        (2, json!({"q1_other":"custom"})),
    ] {
        let mut attempts = 0;
        let result = dialog
            .interact(|q| {
                attempts += 1;
                assert_eq!(
                    q.options
                        .iter()
                        .map(|o| o.label.as_str())
                        .collect::<Vec<_>>(),
                    ["Skip", "Decline", "Other"]
                );
                let notes = if attempts == 1 { " " } else { " custom " };
                std::future::ready(Ok(live_answer(index, notes)))
            })
            .await
            .unwrap();
        assert_eq!(attempts, if index == 2 { 2 } else { 1 });
        assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":expected})));
    }
    for index in 3..=5 {
        let result = dialog
            .interact(|_| std::future::ready(Ok(live_answer(index, ""))))
            .await;
        assert!(result.is_err());
    }
}

#[tokio::test]
async fn general_form_requires_every_optional_field_without_skip_actions() {
    let schema = json!({
        "type": "object",
        "properties": {
            "a_choice": {"title": "Choose", "type": "string", "enum": ["a", "b"]},
            "b_text": {"title": "Note", "type": "string"}
        }
    });
    let dialog = form_dialog(&schema);
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            let labels = q
                .options
                .iter()
                .map(|option| option.label.clone())
                .collect::<Vec<_>>();
            assert!(!labels.iter().any(|label| label == "Skip"), "{labels:?}");
            assert!(
                !labels.iter().any(|label| label == "Cancel form"),
                "{labels:?}"
            );
            questions.push((q.question.clone(), labels));
            if q.options.iter().any(|o| o.label == "Other") {
                std::future::ready(Ok(live_answer(0, "note")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].1, ["a", "b"]);
    assert_eq!(questions[1].1, ["Other"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a_choice":"a","b_text":"note"}})));
}

#[tokio::test]
async fn general_form_accepts_only_real_choices_and_supported_other() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["q2"] = json!({"title":"Second", "enum":["yes","no"]});
        schema["properties"]["q2_other"] = json!({"type":"string"});
        schema["properties"]["extra"] = json!({"type":"string"});
        schema["required"] = json!([]);
    });
    let mut labels = Vec::new();
    let result = dialog
        .interact(|q| {
            labels.push(
                q.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>(),
            );
            if q.options
                .iter()
                .any(|o| o.label == "Other" && q.options.len() == 1)
            {
                std::future::ready(Ok(live_answer(0, "text")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(labels.len(), 5, "{labels:?}");
    assert!(labels.iter().all(|options| !options.iter().any(|label| {
        matches!(
            label.as_str(),
            "Skip" | "Cancel form" | "Enter value" | "Submit" | "Decline"
        )
    })));
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"extra":"text","q1":"1","q1_other":"text","q2":"yes","q2_other":"text"}})));
}

#[tokio::test]
async fn acp_question_pair_requiring_both_values_accepts_after_both_fields() {
    let dialog = plan_question_dialog(|schema| schema["minProperties"] = json!(2));
    let mut questions = 0;
    let result = dialog
        .interact(|q| {
            questions += 1;
            if q.options.len() == 1 && q.options[0].label == "Other" {
                assert_eq!(q.kind.other_option_index(), Some(0));
                assert!(!q.kind.is_multi_select());
                std::future::ready(Ok(live_answer(0, "details")))
            } else {
                assert_eq!(q.kind.other_option_index(), None);
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(questions, 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"q1":"1","q1_other":"details"}})));
}

#[tokio::test]
async fn acp_question_batch_reopens_only_the_invalid_answer() {
    let dialog = plan_question_dialog(|schema| {
        schema["minProperties"] = json!(3);
        for n in 1..=3 {
            schema["properties"][format!("q{n}")] =
                json!({"title":format!("Question {n}"),"enum":["listed"]});
            schema["properties"][format!("q{n}_other")] = json!({"type":"string","maxLength":3});
        }
    });
    let mut answers = [
        (1, "listed", None),
        (2, "Other", Some("too long")),
        (3, "Other", Some("yes")),
        (2, "listed", None),
    ]
    .into_iter();
    let result = dialog
        .interact(|q| {
            let (n, label, notes) = answers.next().expect("unexpected follow-up dialog");
            assert_eq!(
                q.question.lines().next(),
                Some(format!("Question {n}").as_str())
            );
            assert_eq!(
                q.question.contains("Form validation failed"),
                n == 2 && label == "listed"
            );
            std::future::ready(Ok(HarnessLiveAnswer {
                selected_index: q.options.iter().position(|o| o.label == label).unwrap(),
                selected_indices: Vec::new(),
                notes: notes.map(str::to_owned),
                answer: Value::Null,
            }))
        })
        .await
        .unwrap();
    assert!(answers.next().is_none());
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"q1":"listed","q2":"listed","q3_other":"yes"}})));
}

#[tokio::test]
async fn acp_unrelated_field_keeps_whole_form_and_accepts_after_final_field() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["project"] = json!({"type":"string"});
    });
    let mut prompts = vec![];
    let result = dialog
        .interact(|q| {
            prompts.push(q.question.clone());
            assert!(q.kind.is_acp_question());
            if q.question.contains("(project,") {
                std::future::ready(Ok(live_answer(0, "Forgra")))
            } else if q.options.len() == 1 && q.options[0].label == "Other" {
                std::future::ready(Ok(live_answer(0, "details")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(prompts.len(), 3);
    assert!(prompts.iter().all(|p| !p.contains("Review")));
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":{"project":"Forgra","q1":"1","q1_other":"details"}})));
}

#[tokio::test]
async fn acp_question_batch_answers_all_pairs_in_numbered_order() {
    let dialog = plan_question_dialog(|schema| {
        let fields = &mut schema["properties"];
        for n in 1..=10 {
            fields[format!("q{n}")] = json!({"title":format!("Question {n}"),"enum":["yes","no"]});
            fields[format!("q{n}_other")] = json!({"type":"string"});
        }
    });
    let mut count = 0;
    let result = dialog
        .interact(|q| {
            count += 1;
            assert_eq!(q.question, format!("Question {count}"));
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(count, 10);
    let mut expected = json!({});
    for n in 1..=10 {
        expected[format!("q{n}")] = json!("yes");
    }
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":expected})));
}

#[tokio::test]
async fn form_preserves_ids_choice_values_types_and_answers_every_field() {
    let d=AcpDialog::new(&json!({"id":4,"method":"elicitation/create","params":{"sessionId":"s","message":"Configure","requestedSchema":{"type":"object","properties":{"enabled":{"type":"boolean"},"mode":{"type":"string","oneOf":[{"const":"a","title":"Choice A"}]},"optional":{"type":"string"}},"required":["enabled","mode"]}}}),&HarnessOptions::default(),false,Utf8Path::new(".")).unwrap().unwrap();
    let result = d
        .interact(|q| async move {
            let options = q
                .options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>();
            assert!(!options.contains(&"Skip"), "{options:?}");
            if options == ["Other"] {
                Ok(live_answer(0, "optional value"))
            } else {
                Ok(live_answer(0, ""))
            }
        })
        .await
        .unwrap();
    assert!(
        matches!(result,DialogAnswer::Reply(v) if v==json!({"action":"accept","content":{"enabled":true,"mode":"a","optional":"optional value"}}))
    );
}

#[tokio::test]
async fn live_usage_counts_unicode_and_merged_tools_without_changing_saved_reports() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut questions) = test_host();
    let store = live_usage::LiveUsageStore::default();
    let key = live_usage::InvocationKey {
        task: uuid::Uuid::new_v4(),
        step: "ask".into(),
        execution: 1,
        invocation: 1,
    };
    let registration = store.register(key.clone(), Some("Gemini 4 Argon".into()));
    host.live = Some(registration.handle.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        prompt: "字符😀ab",
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        let id = prompt["id"].as_u64().unwrap();
        let segments = || store.snapshots()[&key].prompts[&id].clone();
        assert_eq!(segments()[0].model.as_deref(), Some("Gemini 4 Argon"));
        assert_eq!(segments()[0].input_chars, 5);
        for chunk in ["α", "😀", "字", "x"] {
            update(&mut server, json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":chunk}})).await;
        }
        let tool = json!({"sessionUpdate":"tool_call","toolCallId":"a","rawInput":"一二三","title":"ignore"});
        let output = json!({"sessionUpdate":"tool_call_update","toolCallId":"a","rawOutput":"🔧abc","content":[{"type":"content","content":{"type":"text","text":"duplicate"}}]});
        for message in [
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"private"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"ignore"}}),
            tool.clone(),
            tool,
            output.clone(),
            output,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","rawInput":"短","rawOutput":"b"}),
            json!({"sessionUpdate":"tool_call","toolCallId":"b","content":[
                {"type":"diff","path":"skip","oldText":"old","newText":"new"},
                {"type":"content","content":{"type":"image","data":"skip"}},
                {"type":"content","content":{"type":"text","text":"!"}}
            ]}),
            json!({"sessionUpdate":"config_option_update","configOptions":[{"id":"model","currentValue":"gemini-4-neon"}]}),
            json!({"sessionUpdate":"usage_update","used":800000,"size":900000,"cost":{"currency":"credits","amount":99}}),
        ] {
            update(&mut server, message).await;
        }
        permission(&mut server, 70).await;
        let (_, answer) = questions.recv().await.unwrap();
        let first = &segments()[0];
        assert_eq!((first.input_chars, first.output_chars), (13, 5));
        assert_eq!(first.model.as_deref(), Some("gemini-4-neon"));
        assert!(!first.assumed);
        assert_eq!(first.input_tokens, None);
        assert_eq!(store.snapshots()[&key].reported_usd, None);
        answer.send(json!({})).unwrap();
        server.read().await.unwrap();
        update(&mut server, json!({"sessionUpdate":"usage_update","usage":{"model":"gemini-4-neon","inputTokens":50,"outputTokens":0}})).await;
        update(&mut server, json!({"sessionUpdate":"usage_update","usage":{"model":"gemini-4-argon","inputTokens":51},"cost":{"currency":"USD","amount":0.12}})).await;
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"AB"}}),
        )
        .await;
        permission(&mut server, 71).await;
        let (_, answer) = questions.recv().await.unwrap();
        let parts = segments();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            (parts[0].input_tokens, parts[0].output_tokens),
            (Some(50), Some(0))
        );
        assert_eq!(
            (parts[1].input_tokens, parts[1].output_tokens),
            (Some(1), None)
        );
        assert_eq!(parts[1].output_chars, 2);
        assert_eq!(store.snapshots()[&key].reported_usd, Some(0.12));
        answer.send(json!({})).unwrap();
        server.read().await.unwrap();
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert!(host.progress.context.is_none());
    assert_eq!(result.usage.tokens_read, 51);
    assert_eq!(result.usage.tokens_written, 0);
    assert_eq!(result.request_usage[1].output_tokens, 0);
    assert!(
        result.request_usage[1]
            .incomplete_reasons
            .iter()
            .any(|r| r == "output_tokens_missing")
    );
    drop(registration);
    assert!(store.snapshots().is_empty());
}

#[tokio::test]
async fn live_usage_keeps_permission_arguments_and_later_results_on_their_own_models() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut questions) = test_host();
    let live = live_usage::LiveUsageHandle::default();
    host.live = Some(live.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        let id = prompt["id"].as_u64().unwrap();
        let segments = || live.lock().prompts[&id].clone();
        let arguments = json!({"CommandLine":"cargo check -p crate-1"});
        let argument_chars = arguments.to_string().chars().count() as u64;
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","usage":{
                "model":"gemini-4-neon","inputTokens":0,"outputTokens":0
            }}),
        )
        .await;
        server
            .send(json!({
                "id":60,"method":"session/request_permission","params":{
                    "sessionId":"s",
                    "toolCall":{"toolCallId":"a","kind":"execute","rawInput":arguments},
                    "options":[{"name":"Allow once","optionId":"ok","kind":"allow_once"}]
                }
            }))
            .await
            .unwrap();
        let (_, answer) = questions.recv().await.unwrap();
        assert_eq!(segments()[0].output_chars, argument_chars);
        answer.send(json!({})).unwrap();
        server.read().await.unwrap();

        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update","configOptions":[
                {"id":"model","currentValue":"gemini-4-argon"}
            ]}),
        )
        .await;
        let hidden = "x".repeat(40_000);
        let result = json!({"sessionUpdate":"tool_call_update","toolCallId":"a","rawOutput":[
            {"type":"content","content":{"type":"image","data":hidden}},
            {"blocks":[{"type":"content","content":{"type":"reasoning","text":hidden}}]},
            {"type":"content","content":{"type":"text","text":"visible!"}}
        ]});
        for message in [
            result.clone(),
            json!({"sessionUpdate":"tool_call","toolCallId":"a","rawInput":arguments}),
            result,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":hidden}}),
        ] {
            update(&mut server, message).await;
        }
        permission(&mut server, 61).await;
        let (_, answer) = questions.recv().await.unwrap();
        let parts = segments();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].input_chars, 5);
        assert_eq!(parts[0].output_chars, argument_chars);
        assert_eq!(parts[0].input_tokens, Some(0));
        assert_eq!(parts[0].output_tokens, Some(0));
        assert_eq!(parts[1].model.as_deref(), Some("gemini-4-argon"));
        assert_eq!(parts[1].input_chars, 8);
        assert_eq!(parts[1].output_chars, 40_000);
        assert_eq!(parts[1].input_tokens, None);
        assert_eq!(parts[1].output_tokens, None);
        answer.send(json!({})).unwrap();
        server.read().await.unwrap();
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert_eq!(result.usage.tool_calls, 1);
    assert_eq!(result.usage.tokens_read, 0);
    assert_eq!(result.usage.tokens_written, 0);
    assert_eq!(result.request_usage.len(), 1);
}

#[tokio::test]
async fn acp_idle_recovers_once_after_user_answer_then_reports_stall() {
    let (mut client, mut server) = wires();
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut host, mut rx) = test_host();
    let idle = Duration::from_millis(80);
    let live = live_usage::LiveUsageHandle::default();
    host.live = Some(live.clone());
    host.idle_timeout = Some(idle);
    let turn = Turn {
        approval: Resolution::resolve(
            &HarnessOptions::default(),
            crate::harness_adapters::CodexSandboxMode::WorkspaceWrite,
            true,
        ),
        cwd: &root,
        environment: &ProjectCommandEnvironment::default(),
        options: &HarnessOptions::default(),
        read_only: false,
        plan: false,
        prompt: "start",
        images: &[],
        session_file: None,
        resume: false,
        cancellation: CancellationToken::new(),
        steer: None,
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let _ = server.read().await.unwrap();
        update(&mut server, completion("before")).await;
        permission(&mut server, 82).await;
        let (_, answer) = rx.recv().await.unwrap();
        assert_eq!(live.lock().prompts.len(), 1);
        assert!(tokio::time::timeout(idle * 2, server.read()).await.is_err());
        answer.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 82);
        assert_eq!(
            server.read().await.unwrap()["params"]["prompt"][0]["text"],
            "continue"
        );
        update(&mut server, completion("before")).await;
        update(&mut server, completion("after")).await;
        let prompts = live.lock().prompts.clone();
        assert_eq!(
            prompts
                .values()
                .map(|s| s[0].input_chars)
                .collect::<Vec<_>>(),
            [5, 8]
        );
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    assert_eq!(result.err().unwrap().to_string(), "test idle stall");
    assert_eq!(host.counts.last(), Some(&2));
}

#[tokio::test]
async fn idle_recovery_rpc_error_fails_turn_instead_of_declined_steer() {
    let (mut client, mut server) = wires();
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut host, _rx) = test_host();
    host.idle_timeout = Some(Duration::from_millis(40));
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let _primary = server.read().await.unwrap();
        let recovery = server.read().await.unwrap();
        assert_eq!(recovery["params"]["prompt"][0]["text"], "continue");
        server
            .send(json!({"id":recovery["id"],"error":{"code":-32000,"message":"auth expired"}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    let error = result.err().unwrap().to_string();
    assert!(error.contains("authentication required"), "{error}");
    assert!(
        !host
            .events
            .iter()
            .any(|e| e.body().contains("Steering input was declined"))
    );
}

#[tokio::test]
async fn antigravity_selects_only_advertised_defaults_before_the_first_prompt() {
    let model = |neon| {
        let mut choices = vec![json!({"name":"Other", "value":"other"})];
        if neon {
            choices.push(json!({"name":"Gemini 4 Neon", "value":"gemini-4-neon"}));
        }
        json!({"id":"model","currentValue":"other","options":choices})
    };
    let effort = |high| {
        let mut choices = vec![json!({"name":"Low", "value":"low"})];
        if high {
            choices.push(json!({"name":"High", "value":"high"}));
        }
        json!({"id":"thought_level","currentValue":"low","options":choices})
    };
    let neon = "gemini-4-neon";
    let cases = [
        (true, true, None, None, false, vec![neon, "high"], None),
        (true, false, None, None, false, vec![neon], None),
        (false, false, None, None, false, vec![], None),
        (true, true, Some("Other"), None, false, vec![], None),
        (
            true,
            false,
            Some("Other"),
            Some("High"),
            false,
            vec!["high"],
            None,
        ),
        (
            true,
            true,
            Some(neon),
            None,
            false,
            vec![neon, "high"],
            None,
        ),
        (true, true, None, Some("Low"), false, vec![neon], None),
        (
            false,
            true,
            Some(neon),
            None,
            false,
            vec![],
            Some("ACP model selection"),
        ),
        (
            true,
            false,
            None,
            Some("High"),
            false,
            vec![neon],
            Some("ACP thought_level selection"),
        ),
        (true, true, None, None, true, vec!["other", "low"], None),
        (
            true,
            true,
            Some("Other"),
            None,
            true,
            vec!["other", "low"],
            None,
        ),
        (true, true, None, Some("High"), true, vec!["other"], None),
        (true, true, Some(neon), None, true, vec![], None),
        (
            true,
            true,
            None,
            Some("missing"),
            true,
            vec!["other"],
            Some("ACP thought_level selection"),
        ),
    ];
    let retry = (true, true, None, None, false, vec![], None);
    for (provider_defaults, case) in cases
        .into_iter()
        .map(|case| (false, case))
        .chain([(true, retry)])
    {
        let (has_neon, has_high, explicit_model, explicit_effort, resume, selections, error) = case;
        let (mut client, mut server) = wires();
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("acp.json");
        if resume {
            write_json(
                &path,
                &Session {
                    provider: None,
                    completed_compaction_ids: Default::default(),
                    last_session_usd: None,
                    opencode_context: None,
                    session_id: "s".into(),
                    cwd: root.clone(),
                    commands: Value::Null,
                    config: json!([model(true), effort(true)]),
                    images: None,
                    writable_agent: None,
                },
            )
            .unwrap();
        }
        let (mut host, _) = test_host();
        host.provider_defaults = provider_defaults;
        let opts = HarnessOptions {
            model: explicit_model.map(str::to_owned),
            effort: explicit_effort.map(str::to_owned),
            ..Default::default()
        };
        let env = ProjectCommandEnvironment::default();
        let turn = Turn {
            prompt: "hello",
            session_file: Some(&path),
            resume,
            ..test_turn(&root, &env, &opts)
        };
        let script = async move {
            let init = server.read().await.unwrap();
            server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
            let open = server.read().await.unwrap();
            assert_eq!(
                open["method"],
                if resume {
                    "session/load"
                } else {
                    "session/new"
                }
            );
            // The effort list belongs to the selected model and changes after switching.
            let mut config = json!([model(has_neon), effort(!has_high)]);
            if resume {
                // A restarted agy process advertises its defaults on session/load.
                config[0]["currentValue"] = json!(neon);
                config[1] = effort(true);
                config[1]["currentValue"] = json!("high");
            }
            server
                .send(json!({"id":open["id"], "result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]},"configOptions":config}}))
                .await
                .unwrap();
            for value in selections {
                let set = server.read().await.unwrap();
                assert_eq!(set["method"], "session/set_config_option");
                assert_eq!(set["params"]["value"], value);
                if value == neon || value == "other" {
                    assert_eq!(set["params"]["configId"], "model");
                    config[0]["currentValue"] = json!(value);
                    config[1] = effort(has_high);
                    if resume {
                        config[1]["currentValue"] = json!("high");
                    }
                } else {
                    assert_eq!(set["params"]["configId"], "thought_level");
                    config[1]["currentValue"] = json!(value);
                }
                server
                    .send(json!({"id":set["id"],"result":{"configOptions":config}}))
                    .await
                    .unwrap();
            }
            if error.is_none() {
                let prompt = server.read().await.unwrap();
                assert_eq!(prompt["method"], "session/prompt");
                server
                    .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn"}}))
                    .await
                    .unwrap();
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            )
        })
        .await
        .unwrap();
        if let Some(expected) = error {
            let message = result
                .err()
                .expect("explicit choice should fail")
                .to_string();
            assert!(message.contains(expected), "{message}");
            if resume {
                let saved = read_json::<Session>(&path).unwrap();
                assert_eq!(saved.current_value("model"), Some("other"));
                assert_eq!(saved.current_value("thought_level"), Some("low"));
            }
        } else {
            result.unwrap();
        }
    }
}

#[tokio::test]
async fn antigravity_open_sets_advertised_model_then_effort_and_default_mode() {
    let (mut client, mut server) = wires();
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("Gemini 4 Neon".into()),
        effort: Some("XHigh".into()),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        prompt: "hello",
        ..test_turn(&root, &env, &opts)
    };
    let config_options = json!([
        {
            "id": "model",
            "category": "model",
            "currentValue": "claude-opus",
            "options": [
                {"group": "models", "name": "Models", "options": [
                    {"value": "claude-opus", "name": "Claude Opus"},
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"}
                ]}
            ]
        },
        {
            "id": "mode",
            "category": "mode",
            "currentValue": "plan",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "plan", "name": "Plan"}
            ]
        }
    ]);
    let session = Session {
        provider: None,
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: config_options.clone(),
        commands: json!([{"name": "/compact", "description": "Compact context"}]),
        images: Some(true),
        writable_agent: None,
    };
    assert_eq!(
        session.select_option_entries("model").unwrap(),
        vec![
            ("Claude Opus".into(), "claude-opus".into()),
            ("Gemini 4 Neon".into(), "gemini-4-neon".into()),
        ]
    );
    assert_eq!(
        session.available_commands(),
        vec![("compact".into(), "Compact context".into())]
    );
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .await
            .unwrap();
        let new = server.read().await.unwrap();
        server
            .send(json!({"id":new["id"],"result":{"sessionId":"s","configOptions":config_options}}))
            .await
            .unwrap();
        let set_model = server.read().await.unwrap();
        assert_eq!(set_model["method"], "session/set_config_option");
        assert_eq!(set_model["params"]["value"], "gemini-4-neon");
        let mut updated = config_options.clone();
        updated[0]["currentValue"] = json!("gemini-4-neon");
        updated.as_array_mut().unwrap().push(json!({
            "id": "thought_level", "category": "thought_level", "currentValue": "high",
            "options": [{"value": "high", "name": "High"}, {"value": "xhigh", "name": "Extra"}]
        }));
        server
            .send(json!({"id":set_model["id"],"result":{"configOptions":updated}}))
            .await
            .unwrap();
        let effort = server.read().await.unwrap();
        assert_eq!(effort["method"], "session/set_config_option");
        assert_eq!(
            effort["params"],
            json!({"sessionId":"s", "configId":"thought_level","value":"xhigh"})
        );
        server
            .send(json!({"id":effort["id"],"result":{}}))
            .await
            .unwrap();
        let mode = server.read().await.unwrap();
        assert_eq!(mode["method"], "session/set_config_option");
        assert_eq!(mode["params"]["value"], "default");
        updated[1]["currentValue"] = json!("default");
        server
            .send(json!({"id":mode["id"], "result":{"configOptions":updated}}))
            .await
            .unwrap();
        let prompt = server.read().await.unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        for text in ["API_", "KEY=secretvalue"] {
            update(&mut server, json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})).await;
        }
        server
            .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":5,"outputTokens":2}}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    assert_eq!(host.first_model.as_deref(), Some("gemini-4-neon"));
    let outcome = result.unwrap();
    assert_eq!(outcome.text, "API_KEY=secretvalue");
    assert_eq!(
        host.events
            .iter()
            .map(|event| event.body())
            .collect::<String>(),
        "API_KEY=[REDACTED]"
    );
    assert_eq!(outcome.usage.tokens_read, 5);
    assert_eq!(outcome.usage.tokens_written, 2);
    assert_eq!(
        outcome.request_usage[0].model.as_deref(),
        Some("Gemini 4 Neon")
    );
    assert_eq!(host.snapshots.last(), Some(&outcome.request_usage));
}

#[test]
fn antigravity_combined_acp_choices_resolve_to_the_advertised_variant() {
    let session = Session {
        provider: None,
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        writable_agent: None,
        config: json!([{"id":"model","currentValue":"opaque-high","options":[
            {"value":"opaque-high","name":"Gemini 4 Neon (High)"},
            {"value":"opaque-extra","name":"Gemini 4 Neon (XHigh)"},
            {"value":"orchestrator","name":"Orchestrator (Neon)"},
            {"value":"g1-pro","name":"Orchestrator (Argon)"}
        ]}]),
    };
    let catalog = session
        .model_catalog(&HarnessCatalogEntry::default())
        .unwrap();
    assert_eq!(catalog.models.len(), 3);
    assert_eq!(catalog.models[0].efforts, ["High", "XHigh"]);
    let mut options = HarnessOptions {
        model: Some("Gemini 4 Neon".into()),
        ..Default::default()
    };
    assert_eq!(
        session
            .provider_model_selection(options.model.as_deref(), options.effort.as_deref(), true)
            .unwrap(),
        (Some("opaque-high".into()), None)
    );
    options.effort = Some("XHigh".into());
    assert_eq!(
        session
            .provider_model_selection(options.model.as_deref(), options.effort.as_deref(), true)
            .unwrap(),
        (Some("opaque-extra".into()), None)
    );
    options.model = Some("Orchestrator".into());
    for (qualifier, id) in [("Neon", "orchestrator"), ("Argon", "g1-pro")] {
        options.effort = Some(qualifier.into());
        assert_eq!(
            session
                .provider_model_selection(options.model.as_deref(), options.effort.as_deref(), true)
                .unwrap(),
            (Some(id.into()), None)
        );
    }
}

#[test]
fn antigravity_saved_neon_aliases_resolve_across_rollout_states() {
    let session = |options: Value| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": "other", "options": options}]),
    };

    let new_only = session(json!([
        {"value": "opaque-high", "name": "Gemini Neon (High)"},
        {"value": "opaque-low", "name": "Gemini Neon (Low)"},
        {"value": "helium-high", "name": "Gemini Helium (High)"}
    ]));
    for requested in ["Gemini 4 Neon", "gemini-4-neon", "Gemini Neon"] {
        assert_eq!(
            new_only
                .provider_model_selection(Some(requested), None, true)
                .unwrap(),
            (Some("opaque-high".into()), None),
            "{requested}"
        );
    }
    assert_eq!(
        new_only
            .provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("opaque-low".into()), None)
    );

    let legacy_only = session(json!([
        {"value": "legacy-high", "name": "Gemini 4 Neon (High)"},
        {"value": "legacy-low", "name": "Gemini 4 Neon (Low)"}
    ]));
    for requested in ["Gemini Neon", "Gemini 4 Neon", "gemini-4-neon"] {
        assert_eq!(
            legacy_only
                .provider_model_selection(Some(requested), None, true)
                .unwrap(),
            (Some("legacy-high".into()), None),
            "{requested}"
        );
    }
    assert_eq!(
        legacy_only
            .provider_model_selection(Some("Gemini Neon"), Some("Low"), true)
            .unwrap(),
        (Some("legacy-low".into()), None)
    );

    let both = session(json!([
        {"value": "legacy-high", "name": "Gemini 4 Neon (High)"},
        {"value": "legacy-low", "name": "Gemini 4 Neon (Low)"},
        {"value": "new-high", "name": "Gemini Neon (High)"},
        {"value": "new-low", "name": "Gemini Neon (Low)"}
    ]));
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Neon"), None, true)
            .unwrap(),
        (Some("new-high".into()), None)
    );
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("new-low".into()), None)
    );

    let both_with_family_ids = session(json!([
        {"value": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"},
        {"value": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)"},
        {"value": "new-high", "name": "Gemini Neon (High)"},
        {"value": "new-low", "name": "Gemini Neon (Low)"}
    ]));
    assert_eq!(
        both_with_family_ids
            .provider_model_selection(Some("Gemini Neon"), None, true)
            .unwrap(),
        (Some("new-high".into()), None)
    );
    assert_eq!(
        both_with_family_ids
            .provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("new-low".into()), None)
    );

    let neither = session(json!([
        {"value": "helium-high", "name": "Gemini Helium (High)"},
        {"value": "custom", "name": "Custom Model"}
    ]));
    assert_eq!(
        neither
            .provider_model_selection(Some("Gemini 4 Neon"), None, true)
            .unwrap(),
        (Some("Gemini 4 Neon".into()), None)
    );
    assert_eq!(
        neither
            .provider_model_selection(Some("gemini-4-neon"), None, true)
            .unwrap(),
        (Some("gemini-4-neon".into()), None)
    );
    assert_eq!(
        neither
            .provider_model_selection(Some("Gemini 4 Hydrogen"), None, true)
            .unwrap(),
        (Some("Gemini 4 Hydrogen".into()), None)
    );
}

#[test]
fn antigravity_changes_model_treats_family_aliases_as_unchanged() {
    let session = |current: &str, label: &str| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": current, "options": [
            {"value": current, "name": label}
        ]}]),
    };
    let canonical = session("neon-high", "Gemini Neon (High)");
    for requested in [
        "Gemini Neon",
        "Gemini 4 Neon",
        "gemini-4-neon",
        "gemini-4-neon-high",
        "neon-high",
        "Gemini Neon (High)",
    ] {
        assert!(!canonical.changes_model(Some(requested)), "{requested}");
    }
    for requested in [
        "Gemini Helium",
        "Gemini Hydrogen",
        "Orchestrator (Neon)",
        "Custom",
    ] {
        assert!(canonical.changes_model(Some(requested)), "{requested}");
    }
    let legacy = session("gemini-4-neon-high", "Gemini 4 Neon (High)");
    assert!(!legacy.changes_model(Some("Gemini Neon")));
    assert!(!legacy.changes_model(Some("gemini-4-neon")));
    assert!(legacy.changes_model(Some("Gemini Helium")));
}

#[test]
fn antigravity_saved_hydrogen_never_selects_helium() {
    let session = |options: Value| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": "other", "options": options}]),
    };
    let helium_only = session(json!([
        {"value": "opaque-helium-high", "name": "Gemini Helium (High)"},
        {"value": "opaque-helium-low", "name": "Gemini Helium (Low)"}
    ]));
    for requested in ["Gemini 4 Hydrogen", "Gemini Hydrogen", "gemini-4-hydrogen"] {
        let (model, effort) = helium_only
            .provider_model_selection(Some(requested), None, true)
            .unwrap();
        assert_eq!(model.as_deref(), Some(requested), "{requested}");
        assert_eq!(effort, None);
    }
    let both = session(json!([
        {"value": "helium-high", "name": "Gemini Helium (High)"},
        {"value": "hydrogen-high", "name": "Gemini Hydrogen (High)"},
        {"value": "hydrogen-low", "name": "Gemini Hydrogen (Low)"}
    ]));
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Hydrogen"), None, true)
            .unwrap(),
        (Some("hydrogen-high".into()), None)
    );
}

#[tokio::test]
async fn whole_form_constraint_returns_to_offending_property_with_previous_answers() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {
            "note": {"type": "string"},
            "mode": {"type": "string"}
        },
        "allOf": [{
            "properties": {"mode": {"const": "valid"}},
            "required": ["mode"]
        }]
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                match n {
                    0 => Ok(live_answer(0, "kept")),
                    1 => Ok(live_answer(0, "invalid")),
                    2 => {
                        assert!(q.explain.as_ref().unwrap().retry);
                        assert!(
                            q.question.contains("Form validation failed"),
                            "{}",
                            q.question
                        );
                        Ok(live_answer(0, "valid"))
                    }
                    _ => panic!("unexpected prompt"),
                }
            }
        })
        .await
        .unwrap();
    assert!(matches!(
        result,
        DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"mode":"valid","note":"invalid"}})
    ));
}

#[tokio::test]
async fn whole_form_root_constraint_returns_to_first_field_with_message() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {"note": {"type": "string"}},
        "not": {"properties": {"note": {"const": "invalid"}}, "required": ["note"]}
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                if n == 1 {
                    assert!(!q.explain.as_ref().unwrap().retry);
                    assert!(
                        q.question.contains("Form validation failed"),
                        "{}",
                        q.question
                    );
                    Ok(live_answer(0, "valid"))
                } else {
                    assert_eq!(q.options.len(), 1);
                    assert_eq!(q.options[0].label, "Other");
                    Ok(live_answer(0, "invalid"))
                }
            }
        })
        .await
        .unwrap();
    assert!(matches!(
        result,
        DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"note":"valid"}})
    ));
}

#[test]
fn launch_flags_follow_approval_policy_and_read_only_intent() {
    for policy in [
        None,
        Some(ApprovalPolicy::AskUser),
        Some(ApprovalPolicy::Auto),
        Some(ApprovalPolicy::FullAccess),
    ] {
        let options = HarnessOptions {
            approval_policy: policy,
            ..Default::default()
        };
        if policy == Some(ApprovalPolicy::FullAccess) {
            for read_only in [false, true] {
                assert_eq!(
                    command_args(read_only, &options),
                    ["acp", "--dangerously-skip-permissions"]
                );
            }
        } else {
            assert_eq!(command_args(true, &options), ["acp", "--sandbox"]);
            assert_eq!(command_args(false, &options), ["acp"]);
        }
    }
}

#[test]
fn opencode_read_only_shell_uses_one_time_grants_for_inspection() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let request = |policy, kind: &str, raw: Value| {
        let options = HarnessOptions {
            approval_policy: Some(policy),
            ..Default::default()
        };
        let msg = json!({
            "method": "session/request_permission",
            "params": {
                "toolCall": {"kind":kind, "name":"shell", "title":"git diff", "rawInput":raw},
                "options":[
                    {"kind":"allow_once","optionId":"once","name":"Allow once"},
                    {"kind":"allow_always","optionId":"always","name":"Always allow"},
                    {"kind":"reject_once","optionId":"reject","name":"Reject"}
                ]
            }
        });
        AcpDialog::new_for(Provider::OpenCode, &msg, &options, true, &root)
            .unwrap()
            .unwrap()
    };
    let selected = |id| Some(json!({"outcome":{"outcome":"selected","optionId":id}}));
    for command in [
        "git diff",
        "git diff --cached",
        "git diff HEAD",
        "git diff --stat -- .",
        "git status --porcelain=v1 --untracked-files=all",
        "git status --ignored=no --untracked-files=all",
        "git status --porcelain=v2 -uno -b",
        "git diff --stat",
        "git diff --cached --stat",
        "git diff --staged --name-only",
        "git diff --name-status",
        "git diff --check",
        "git ls-files",
        "git status --short",
        "pwd",
    ] {
        let dialog = request(
            ApprovalPolicy::Auto,
            "execute",
            json!({"command":command, "cwd":root}),
        );
        assert_eq!(dialog.automatic, selected("once"), "{command}");
        let dialog = request(
            ApprovalPolicy::FullAccess,
            "execute",
            json!({"command":command, "cwd":root}),
        );
        assert_eq!(dialog.automatic, selected("once"), "{command}");
    }
    for raw in [
        json!({"command":"git diff", "cwd":"../other"}),
        json!({"command":"git diff", "workdir":"other"}),
        json!({"command":"git reset --hard"}),
        json!({"command":"git diff", "CommandLine":"git add ."}),
        json!({}),
    ] {
        assert_eq!(
            request(ApprovalPolicy::Auto, "execute", raw.clone()).automatic,
            selected("reject"),
            "{raw}"
        );
        assert_eq!(
            request(ApprovalPolicy::FullAccess, "execute", raw).automatic,
            selected("once")
        );
    }
    for raw in [
        json!({"command":"git diff --output=patch"}),
        json!({"command":"git diff && git add ."}),
        json!({"command":"git remote -v"}),
        json!({"command":"./git status"}),
        json!({"command":"cargo check"}),
    ] {
        assert_eq!(
            request(ApprovalPolicy::Auto, "execute", raw.clone()).automatic,
            None,
            "{raw}"
        );
        assert_eq!(
            request(ApprovalPolicy::FullAccess, "execute", raw).automatic,
            selected("once")
        );
    }
    for kind in ["edit", "delete", "move"] {
        assert_eq!(
            request(ApprovalPolicy::Auto, kind, json!({})).automatic,
            selected("reject")
        );
        assert_eq!(
            request(ApprovalPolicy::FullAccess, kind, json!({})).automatic,
            selected("once")
        );
        assert_eq!(
            request(ApprovalPolicy::AskUser, kind, json!({})).automatic,
            selected("reject")
        );
    }
    let ask = request(
        ApprovalPolicy::AskUser,
        "execute",
        json!({"command":"git diff"}),
    );
    assert_eq!(ask.automatic, None);
    assert_eq!(ask.question.options.len(), 2);
    assert_eq!(Some(ask.reply_permission(1).unwrap()), selected("reject"));
    let ask_destructive = request(
        ApprovalPolicy::AskUser,
        "execute",
        json!({"command":"git reset --hard"}),
    );
    assert_eq!(ask_destructive.automatic, selected("reject"));
}

#[test]
fn opencode_read_only_full_access_approves_every_request_with_one_time_grants() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let options = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let request = |tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(Provider::OpenCode, &msg, &options, true, &root)
            .unwrap()
            .unwrap()
    };
    let selected = |id| Some(json!({"outcome":{"outcome":"selected","optionId":id}}));
    let choices = json!([
        {"kind":"allow_once","optionId":"once","name":"Allow once"},
        {"kind":"allow_always","optionId":"always","name":"Always allow"},
        {"kind":"reject_once","optionId":"reject","name":"Reject"}
    ]);
    for tool in [
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git status --short","cwd":root}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git reset --hard"}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"rm -rf ."}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git diff","cwd":"../other"}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git diff","workdir":"other"}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git diff","Cwd":123}}),
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git diff","CommandLine":"git add ."}}),
        json!({"kind":"execute","name":"shell","rawInput":{}}),
        json!({"kind":"execute","name":"shell","rawInput":null}),
        json!({"kind":"execute","name":"shell"}),
        json!({"kind":"execute","rawInput":{"command":"git reset --hard"}}),
        json!({"kind":"execute","name":"other","rawInput":{"command":"git reset --hard"}}),
        json!({"kind":"other","name":"shell","rawInput":{"command":"git reset --hard"}}),
        json!({"kind":"read","name":"read","rawInput":{"path":"../outside"}}),
        json!({"kind":"edit","name":"edit","rawInput":{"path":"README.md"}}),
        json!({"kind":"delete","name":"delete","rawInput":{}}),
        json!({"kind":"move","name":"move","rawInput":{"from":"a","to":"../b"}}),
        json!({"kind":"execute","name":"shell","rawInput":"malformed"}),
    ] {
        let dialog = request(tool.clone(), choices.clone());
        assert_eq!(dialog.automatic, selected("once"), "{tool}");
        if tool["kind"] == "execute" {
            assert!(
                dialog
                    .question
                    .options
                    .iter()
                    .all(|option| option.description != "always"),
                "{tool}"
            );
        }
    }
}

#[test]
fn opencode_read_only_full_access_never_selects_allow_always() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let options = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let request = |tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(Provider::OpenCode, &msg, &options, true, &root)
            .unwrap()
            .unwrap()
    };
    let always = json!({"kind":"allow_always","optionId":"always","name":"Always allow"});
    let reject = json!({"kind":"reject_once","optionId":"deny","name":"Reject once"});
    let selected = |id| Some(json!({"outcome":{"outcome":"selected","optionId":id}}));
    let cancelled = Some(json!({"outcome":{"outcome":"cancelled"}}));
    let execute =
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git status --short"}});
    for (tool, choices, expected) in [
        (execute.clone(), vec![always.clone()], cancelled.clone()),
        (
            execute.clone(),
            vec![always.clone(), reject.clone()],
            selected("deny"),
        ),
        (
            json!({"kind":"edit","rawInput":{"path":"README.md"}}),
            vec![always.clone()],
            cancelled.clone(),
        ),
        (
            json!({"kind":"edit","rawInput":{"path":"README.md"}}),
            vec![always.clone(), reject.clone()],
            selected("deny"),
        ),
        (
            json!({"kind":"delete","rawInput":{}}),
            vec![always.clone()],
            cancelled.clone(),
        ),
        (
            json!({"kind":"move","rawInput":{}}),
            vec![always.clone()],
            cancelled.clone(),
        ),
        (
            json!({"kind":"other","name":"shell","rawInput":{}}),
            vec![always],
            cancelled,
        ),
    ] {
        let dialog = request(tool.clone(), Value::Array(choices));
        assert_eq!(dialog.automatic, expected, "{tool}");
        assert_ne!(dialog.automatic, selected("always"), "{tool}");
    }
}

#[test]
fn writable_opencode_and_antigravity_keep_full_access_grant_preference() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let options = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let request = |provider, read_only, tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(provider, &msg, &options, read_only, &root)
            .unwrap()
            .unwrap()
    };
    let once = json!({"kind":"allow_once","optionId":"once","name":"Allow once"});
    let always = json!({"kind":"allow_always","optionId":"always","name":"Always allow"});
    let reject = json!({"kind":"reject_once","optionId":"deny","name":"Reject once"});
    let selected = |id| Some(json!({"outcome":{"outcome":"selected","optionId":id}}));
    let cancelled = Some(json!({"outcome":{"outcome":"cancelled"}}));
    let execute =
        json!({"kind":"execute","name":"shell","rawInput":{"command":"git reset --hard"}});
    let edit = json!({"kind":"edit","rawInput":{"path":"README.md"}});
    for (provider, read_only, tool) in [
        (Provider::OpenCode, false, execute.clone()),
        (Provider::Antigravity, false, execute.clone()),
        (Provider::Antigravity, true, execute),
        (Provider::OpenCode, false, edit.clone()),
        (Provider::Antigravity, false, edit),
    ] {
        assert_eq!(
            request(provider, read_only, tool.clone(), json!([always])).automatic,
            selected("always")
        );
        assert_eq!(
            request(provider, read_only, tool.clone(), json!([always, once])).automatic,
            selected("once")
        );
        assert_eq!(
            request(provider, read_only, tool.clone(), json!([reject])).automatic,
            selected("deny")
        );
        assert_eq!(
            request(provider, read_only, tool, json!([])).automatic,
            cancelled
        );
    }
}

#[test]
fn permission_replies_use_only_the_grants_allowed_by_the_effective_policy() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let tool = json!({"kind":"execute", "rawInput":{"command":"git status --short"}});
    let build = json!({"kind":"execute", "rawInput":{"CommandLine":"cargo check -p crate-1"}});
    let edit = json!({"kind":"edit", "rawInput":{"path":"README.md"}});
    let once = json!({"kind":"allow_once","optionId":"one","name":"Allow once"});
    let always = json!({"kind":"allow_always","optionId":"remember","name":"Always allow"});
    let reject = json!({"kind":"reject_once","optionId":"deny","name":"Reject once"});
    let reject_always = json!({"kind":"reject_always","optionId":"never","name":"Always reject"});
    let reply = |policy, read_only, tool: &Value, choices: &[Value]| {
        let options = HarnessOptions {
            approval_policy: Some(policy),
            ..Default::default()
        };
        let request = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new(&request, &options, read_only, &root)
            .unwrap()
            .unwrap()
            .automatic
    };
    let selected = |id| Some(json!({"outcome":{"outcome":"selected","optionId":id}}));
    for choices in [
        vec![],
        vec![json!({"optionId":"  ","name":"Allow","kind":"allow_once"})],
        vec![
            once.clone(),
            json!({"optionId":"one","name":"Deny","kind":"reject_once"}),
        ],
    ] {
        for policy in [
            ApprovalPolicy::AskUser,
            ApprovalPolicy::Auto,
            ApprovalPolicy::FullAccess,
        ] {
            assert_eq!(
                reply(policy, false, &tool, &choices),
                Some(json!({"outcome":{"outcome":"cancelled"}}))
            );
        }
    }
    let choices = [once.clone(), reject.clone()];
    for command in [
        "git status --porcelain=v1 --untracked-files=all",
        "git status --ignored=no --untracked-files=all",
        "git diff --stat",
        "git diff --cached --stat",
        "git diff --check",
        "git ls-files",
        "git remote -v",
    ] {
        let tool = json!({"kind":"execute","rawInput":{"CommandLine":command}});
        let expected = if command == "git remote -v" {
            None
        } else {
            selected("one")
        };
        assert_eq!(
            reply(ApprovalPolicy::Auto, true, &tool, &choices),
            expected,
            "{command}"
        );
        assert_eq!(
            reply(ApprovalPolicy::FullAccess, false, &tool, &choices),
            selected("one")
        );
    }
    let conflicting_edit =
        json!({"kind":"edit","rawInput":{"Path":"README.md","TargetFile":"other.md"}});
    for action in [
        &conflicting_edit,
        &json!({"kind":"execute","rawInput":{"command":"./git ls-files"}}),
        &json!({"kind":"execute","rawInput":{"command":"./git diff --stat"}}),
        &json!({"kind":"execute","title":"git diff --stat"}),
        &json!({"kind":"execute","rawInput":{"command":"git ls-files","additionalPermissions":{"network":true}}}),
        &json!({"kind":"execute","rawInput":{"command":"git diff --check","workdir":".."}}),
        &json!({"kind":"execute","rawInput":{"command":"git diff --stat && git add ."}}),
        &json!({"kind":"edit","rawInput":{"AbsolutePath":"README.md","path":"other.md"}}),
        &json!({"kind":"execute","rawInput":{"CommandLine":"git status","command":"cargo check"}}),
        &json!({"kind":"execute","rawInput":{"command":"git status","Cwd":".","cwd":"other"}}),
        &json!({"kind":"execute","rawInput":{"command":"git status","Cwd":123}}),
    ] {
        let choices = [once.clone(), reject.clone()];
        assert_eq!(reply(ApprovalPolicy::Auto, false, action, &choices), None);
        assert_eq!(
            reply(ApprovalPolicy::FullAccess, false, action, &choices),
            selected("one")
        );
    }
    assert_eq!(
        reply(
            ApprovalPolicy::Auto,
            true,
            &conflicting_edit,
            &[once.clone(), reject.clone()]
        ),
        selected("deny")
    );
    let both = [always.clone(), once];
    for read_only in [false, true] {
        assert_eq!(
            reply(ApprovalPolicy::FullAccess, read_only, &edit, &both),
            selected("one")
        );
        assert_eq!(
            reply(ApprovalPolicy::AskUser, read_only, &tool, &both),
            None
        );
        assert_eq!(
            reply(ApprovalPolicy::Auto, read_only, &tool, &both),
            selected("one")
        );
        assert_eq!(reply(ApprovalPolicy::Auto, read_only, &build, &both), None);
        assert_eq!(
            reply(
                ApprovalPolicy::Auto,
                read_only,
                &tool,
                std::slice::from_ref(&always)
            ),
            None
        );
    }
    for policy in [
        ApprovalPolicy::AskUser,
        ApprovalPolicy::Auto,
        ApprovalPolicy::FullAccess,
    ] {
        assert_eq!(
            reply(
                policy,
                true,
                &edit,
                &[reject_always.clone(), reject.clone()]
            ),
            selected("deny")
        );
    }
    assert_eq!(
        reply(ApprovalPolicy::FullAccess, true, &tool, &[reject_always]),
        Some(json!({"outcome":{"outcome":"cancelled"}}))
    );
}

#[test]
fn permission_decision_supports_absolute_path_and_normalized_locations() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let file = root.join("src/lib.rs");
    let opts = HarnessOptions {
        approval_policy: Some(crate::harness_adapters::ApprovalPolicy::Auto),
        ..Default::default()
    };
    let dialog = AcpDialog::new(
        &json!({
            "id": 1,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s",
                "toolCall": {
                    "kind": "edit",
                    "rawInput": {"AbsolutePath": file.as_str(), "Path":"./src/lib.rs"},
                    "locations": [{"path": "src/lib.rs"}]
                },
                "options": [{"optionId": "ok", "kind": "allow_once", "name": "Allow once"}]
            }
        }),
        &opts,
        false,
        &root,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        dialog.automatic,
        Some(json!({"outcome":{"outcome":"selected","optionId":"ok"}}))
    );
}

#[tokio::test]
async fn acp_steering_preserves_prompt_models_and_balance_coverage() {
    for cancel in [false, true] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("session.json");
        let (mut client, mut server) = wires();
        let (mut host, mut dialogs) = test_host();
        let (steer, steering) = mpsc::unbounded_channel();
        let token = CancellationToken::new();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            prompt: "primary",
            session_file: Some(&path),
            cancellation: token.clone(),
            steer: Some(steering),
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let config = |model: &str| {
                json!([{"id":"model","currentValue":model,
                "options":[{"value":"orch","name":"Orchestrator"},{"value":"gemini","name":"Gemini 3.1 Pro"}]}])
            };
            let init = server.read().await.unwrap();
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let new = server.read().await.unwrap();
            server.send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]},"configOptions":config("orch")}})).await.unwrap();
            let primary = server.read().await.unwrap();
            let balance =
                json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.20}});
            update(&mut server, balance.clone()).await;
            update(
                &mut server,
                json!({"sessionUpdate":"config_option_update","configOptions":config("gemini")}),
            )
            .await;
            update(&mut server, completion("primary")).await;
            permission(&mut server, 101).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
            steer.send("steer".into()).unwrap();
            answer.send(json!({})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 101);
            let added = server.read().await.unwrap();
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
            update(&mut server, balance).await;
            update(&mut server, completion("primary")).await;
            if cancel {
                token.cancel();
                assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
                update(&mut server, completion("drain")).await;
                update(&mut server, completion("drain")).await;
                server
                    .send(json!({"id":added["id"],"error":{"code":-1,"message":"declined"}}))
                    .await
                    .unwrap();
            } else {
                server.send(json!({"id":added["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":30,"outputTokens":4}}})).await.unwrap();
            }
            server.send(json!({"id":primary["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":10000,"outputTokens":0}}})).await.unwrap();
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        assert_eq!(result.is_err(), cancel);
        assert_eq!(host.counts.last(), Some(&(1 + u64::from(cancel))));
        let records = host.snapshots.last().unwrap();
        assert_eq!(records[0].model.as_deref(), Some("Orchestrator"));
        assert_eq!(records[0].input_tokens, 10_000);
        assert!(records[0].reported_turn_usd.is_none());
        assert_eq!(
            records[0]
                .reported_turn_usd_partial
                .as_ref()
                .and_then(|n| n.as_f64()),
            Some(0.20)
        );
        assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        if cancel {
            assert_eq!(records.len(), 1);
        } else {
            assert_eq!(records[1].model.as_deref(), Some("Gemini 3.1 Pro"));
            assert_eq!(records[1].input_tokens, 30);
        }
    }
}

#[tokio::test]
async fn acp_session_checkpoint_waits_for_durable_usage() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let (receipts, mut pending) = mpsc::unbounded_channel();
    host.usage_receipts = Some(receipts);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        prompt: "cost",
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.20}}),
        )
        .await;
        let persist = pending.recv().await.unwrap();
        assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        persist.send(()).unwrap();
        server
            .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn"}}))
            .await
            .unwrap();
        let persist = pending.recv().await.unwrap();
        assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        persist.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert_eq!(
        host.snapshots[0][0]
            .reported_turn_usd_partial
            .as_ref()
            .and_then(|n| n.as_f64()),
        Some(0.20)
    );
    assert_eq!(result.request_usage, *host.snapshots.last().unwrap());
    assert_eq!(
        read_json::<Session>(&path).unwrap().last_session_usd,
        Some(0.20)
    );
}

#[tokio::test]
async fn acp_session_usd_survives_resume_and_excludes_unattributable_balances() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let mut resume = false;
    for (currency, totals, expected, checkpoint) in [
        ("USD", vec![0.0], Some(0.0), Some(0.0)),
        ("USD", vec![0.12, 0.20, 0.20], Some(0.20), Some(0.20)),
        ("USD", vec![0.20, 0.32], Some(0.12), Some(0.32)),
        ("USD", vec![0.32, 0.32], Some(0.0), Some(0.32)),
        ("USD", vec![0.10, 0.13], None, Some(0.13)),
        ("credits", vec![99.0], None, None),
        ("USD", vec![1.50], None, Some(1.50)),
        ("USD", vec![1.70], Some(0.20), Some(1.70)),
    ] {
        let (mut client, mut server) = wires();
        let (mut host, _rx) = test_host();
        let turn = Turn {
            prompt: "cost",
            session_file: Some(&path),
            resume,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            boot(
                &mut server,
                if resume {
                    "session/load"
                } else {
                    "session/new"
                },
            )
            .await;
            let prompt = server.read().await.unwrap();
            for total in totals {
                update(
                    &mut server,
                    json!({"sessionUpdate":"usage_update","used":750,"size":1000,
                    "cost":{"currency":currency,"amount":total}}),
                )
                .await;
            }
            server
                .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn"}}))
                .await
                .unwrap();
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        let result = result.unwrap();
        assert!(result.usage.is_empty());
        let usd = result.request_usage[0]
            .reported_turn_usd
            .as_ref()
            .and_then(|n| n.as_f64());
        assert_eq!(
            usd.map(|n| (n * 100.0).round()),
            expected.map(|n| n * 100.0)
        );
        assert_eq!(
            read_json::<Session>(&path).unwrap().last_session_usd,
            checkpoint
        );
        resume = true;
    }
}

#[tokio::test]
async fn acp_session_load_ignores_replayed_model_and_balance_without_reply_config() {
    assert_resumed_session_charge(Some(0.20), None).await;
}

#[tokio::test]
async fn acp_resumed_session_uses_balance_observed_during_configuration() {
    for saved in [None, Some(0.20)] {
        assert_resumed_session_charge(saved, Some(0.25)).await;
    }
}

async fn assert_resumed_session_charge(saved: Option<f64>, fresh: Option<f64>) {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    crate::artifacts::write_json(
        &path,
        &Session {
            provider: None,
            session_id: "s".into(),
            cwd: root.clone(),
            images: Some(false),
            commands: json!([{"name":"obsolete"}]),
            config: json!([]),
            completed_compaction_ids: Default::default(),
            last_session_usd: saved,
            opencode_context: None,
            writable_agent: None,
        },
    )
    .unwrap();
    let (mut client, mut server) = wires();
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        prompt: "resumed",
        session_file: Some(&path),
        resume: true,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let load = server.read().await.unwrap();
        assert_eq!(load["method"], "session/load");
        // History is not an acknowledgement, even when the load reply is empty.
        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update",
            "configOptions":[{"id":"model","currentValue":"historical"}]}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.10}}),
        )
        .await;
        let config = if fresh.is_some() {
            json!({"configOptions":[],"modes": {"currentModeId":"plan","availableModes":[{"id":"plan"},{"id":"default"}]}})
        } else {
            json!({"modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}})
        };
        server
            .send(json!({"id":load["id"],"result":config}))
            .await
            .unwrap();
        if let Some(balance) = fresh {
            let set_mode = server.read().await.unwrap();
            assert_eq!(set_mode["method"], "session/set_mode");
            update(
                &mut server,
                json!({"sessionUpdate":"available_commands_update",
                "availableCommands":[{"name":"/current"}]}),
            )
            .await;
            update(
                &mut server,
                json!({"sessionUpdate":"config_option_update",
                "configOptions":[{"id":"model","currentValue":"confirmed"}]}),
            )
            .await;
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":balance}}),
            )
            .await;
            server
                .send(json!({"id":set_mode["id"],"result":{"currentModeId":"default"}}))
                .await
                .unwrap();
        }
        let prompt = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update","promptId":99,
                "configOptions":[{"id":"mode","currentValue":"auto"},{"id":"model","currentValue":"historical"}]}),
        )
        .await;
        server
            .send(
                json!({"method":"session/update","params":{"sessionId":"s","promptId":99,
            "update":{"sessionUpdate":"current_mode_update","currentModeId":"auto"}}}),
            )
            .await
            .unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.30}}),
        )
        .await;
        server
            .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn"}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    let usd = result.request_usage[0]
        .reported_turn_usd
        .as_ref()
        .and_then(|n| n.as_f64())
        .unwrap();
    let expected = 0.30 - fresh.or(saved).unwrap();
    assert!(
        (usd - expected).abs() < 1e-6,
        "expected {expected}, got {usd}"
    );
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(saved.last_session_usd, Some(0.30));
    assert_eq!(saved.current_value("model"), fresh.map(|_| "confirmed"));
    assert_eq!(
        result.request_usage[0].model.as_deref(),
        fresh.map(|_| "confirmed")
    );
    assert_eq!(
        saved.available_commands(),
        if fresh.is_some() {
            vec![("current".into(), String::new())]
        } else {
            vec![]
        }
    );
}

#[tokio::test]
async fn acp_untagged_balance_during_steering_does_not_cover_later_steer_tokens() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (mut client, mut server) = wires();
    let (mut host, mut dialogs) = test_host();
    let (steer, steering) = mpsc::unbounded_channel();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        prompt: "primary",
        session_file: Some(&path),
        steer: Some(steering),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        permission(&mut server, 101).await;
        let (_, answer) = dialogs.recv().await.unwrap();
        steer.send("steer".into()).unwrap();
        answer.send(json!({})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 101);
        let added = server.read().await.unwrap();
        // Untagged $0.25 arrives while primary and steer overlap; steer then consumes 10,000 tokens.
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.25}}),
        )
        .await;
        server
            .send(json!({"id":primary["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":500,"outputTokens":10}}}))
            .await
            .unwrap();
        server
            .send(json!({"id":added["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":10000,"outputTokens":0}}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert!(result.request_usage[0].reported_turn_usd.is_none());
    assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
    assert_eq!(result.usage.tokens_read, 10_500);
}

#[tokio::test]
async fn overlapping_usage_requires_fresh_coverage_of_the_last_outstanding_prompt() {
    for primary_first in [false, true] {
        for fresh in [false, true] {
            let (_temp, root) = crate::test_support::temp_utf8_dir();
            let path = root.join("session.json");
            let (mut client, mut server) = wires();
            let (mut host, _) = test_host();
            let (steer, rx) = mpsc::unbounded_channel();
            steer.send("steer".into()).unwrap();
            let env = ProjectCommandEnvironment::default();
            let opts = HarnessOptions::default();
            let turn = Turn {
                steer: Some(rx),
                session_file: Some(&path),
                ..test_turn(&root, &env, &opts)
            };
            let script = async {
                boot(&mut server, "session/new").await;
                let primary = server.read().await.unwrap();
                let added = server.read().await.unwrap();
                let (first, last) = if primary_first {
                    (&primary, &added)
                } else {
                    (&added, &primary)
                };
                let report = |id: &Value, amount: f64, n: u64| {
                    json!({"sessionUpdate":"usage_update","promptId":id,
                        "usage":{"inputTokens":n},"cost":{"currency":"USD","amount":amount}})
                };
                update(&mut server, report(&added["id"], 0.25, 3)).await;
                finish(&mut server, first, json!({"inputTokens":7})).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"usage_update","usage":{"inputTokens":900}}),
                )
                .await;
                for id in [first["id"].clone(), json!(999), json!("3"), Value::Null] {
                    update(&mut server, report(&id, 0.25, 800)).await;
                }
                // Neither the high RPC id nor a replay after the first reply proves coverage.
                update(&mut server, report(&last["id"], 0.25, 11)).await;
                if fresh {
                    update(&mut server, report(&last["id"], 0.50, 12)).await;
                }
                finish(&mut server, last, json!({"outputTokens":5})).await;
            };
            let (outcome, ()) = tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            );
            let outcome = outcome.unwrap();
            assert_eq!(outcome.usage.tokens_read, if fresh { 19 } else { 18 });
            assert_eq!(outcome.usage.tokens_written, 5);
            let expected = fresh.then_some(0.50);
            assert_eq!(
                outcome.request_usage[0]
                    .reported_turn_usd
                    .as_ref()
                    .and_then(|n| n.as_f64()),
                expected
            );
            assert_eq!(
                read_json::<Session>(&path).unwrap().last_session_usd,
                expected
            );
        }
    }
}

#[tokio::test]
async fn declining_a_steer_cannot_transfer_its_balance_to_a_newer_steer() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (mut client, mut server) = wires();
    let (mut host, mut dialogs) = test_host();
    let (steer, rx) = mpsc::unbounded_channel();
    steer.send("first".into()).unwrap();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        steer: Some(rx),
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        let first = server.read().await.unwrap();
        finish(&mut server, &primary, json!({"inputTokens":5})).await;
        let cost = json!({"currency":"USD","amount":0.25});
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","promptId":first["id"],"cost":cost}),
        )
        .await;
        // Wait until the first balance has been persisted before adding another steer.
        permission(&mut server, 101).await;
        let (_, answer) = dialogs.recv().await.unwrap();
        assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        steer.send("second".into()).unwrap();
        answer.send(json!({})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 101);
        let second = server.read().await.unwrap();
        server
            .send(json!({"id":first["id"],"error":{"code":-1,"message":"declined"}}))
            .await
            .unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","promptId":second["id"],"cost":cost}),
        )
        .await;
        finish(&mut server, &second, json!({"inputTokens":7})).await;
    };
    let (outcome, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let outcome = outcome.unwrap();
    assert_eq!(outcome.usage.tokens_read, 12);
    assert_eq!(outcome.request_usage.len(), 2);
    assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
    assert!(
        host.snapshots
            .iter()
            .skip_while(|s| s.len() < 3)
            .all(|s| s[0].reported_turn_usd.is_none())
    );
}

#[tokio::test]
async fn invalid_prompt_ids_never_fall_back_to_a_single_prompt() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        for id in [json!(99), json!("3"), Value::Null] {
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","promptId":id,
                "usage":{"inputTokens":999},"cost":{"currency":"USD","amount":0.40}}),
            )
            .await;
        }
        finish(&mut server, &prompt, json!({"inputTokens":1})).await;
    };
    let (outcome, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let outcome = outcome.unwrap();
    assert_eq!(outcome.usage.tokens_read, 1);
    assert!(outcome.request_usage[0].reported_turn_usd.is_none());
}

async fn run_usage_reports(
    reports: impl IntoIterator<Item = Value>,
    final_usage: Value,
) -> (Outcome, TestHost) {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        for usage in reports {
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","usage":usage}),
            )
            .await;
        }
        finish(&mut server, &prompt, final_usage).await;
    };
    let (outcome, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    (outcome.unwrap(), host)
}

#[tokio::test]
async fn older_usage_cannot_fill_missing_counters_on_the_active_model() {
    let first = json!({"model":"first","inputTokens":10,"outputTokens":2,"cachedWriteTokens":4});
    let (outcome, _) = run_usage_reports(
        [first.clone(), json!({"model":"second","outputTokens":3})],
        first,
    )
    .await;
    let records = outcome.request_usage;
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].model.as_deref(), Some("second"));
    assert_eq!(records[1].output_tokens, 1);
    assert_eq!(records[1].cache_write_input_tokens, None);
    assert!(
        records[1]
            .incomplete_reasons
            .iter()
            .any(|r| r == "input_tokens_missing")
    );
}

#[tokio::test]
async fn older_models_are_ignored_but_partial_counter_advances_still_split_usage() {
    let (outcome, host) = run_usage_reports(
        [
            json!({"inputTokens":10,"outputTokens":5,"cachedReadTokens":4,"model":"first"}),
            json!({"inputTokens":9,"outputTokens":5,"model":"old"}),
            json!({"cachedReadTokens":1,"model":"old"}),
            json!({"inputTokens":12}),
            json!({"inputTokens":11,"cachedReadTokens":6,"cachedWriteTokens":0,"model":"next"}),
            json!({"inputTokens":13,"outputTokens":6,"cachedWriteTokens":3}),
        ],
        json!({"model":"old","cachedWriteTokens":1}),
    )
    .await;
    let records = outcome.request_usage;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].model.as_deref(), Some("first"));
    assert_eq!(records[0].input_tokens, 12);
    assert_eq!(records[0].cache_write_input_tokens, None);
    assert_eq!(records[1].model.as_deref(), Some("next"));
    assert_eq!(records[1].input_tokens, 1);
    assert_eq!(records[1].output_tokens, 1);
    assert_eq!(records[1].cached_input_tokens, 2);
    assert_eq!(records[1].cache_write_input_tokens, Some(3));
    assert!(host.snapshots.iter().any(|records| {
        records.len() == 2
            && records[1].cache_write_input_tokens == Some(0)
            && records[1]
                .incomplete_reasons
                .iter()
                .any(|r| r == "output_tokens_missing")
    }));
}

#[tokio::test]
async fn acp_cumulative_model_switch_preserves_earlier_tokens_and_splits_delta() {
    assert_model_switch_delta(false).await;
}

#[tokio::test]
async fn acp_model_switch_at_zero_delta_applies_to_next_unlabeled_usage() {
    assert_model_switch_delta(true).await;
}

async fn assert_model_switch_delta(report_switch_early: bool) {
    let mut reports = vec![json!({"inputTokens":40000,"outputTokens":0,"model":"gemini-4-neon"})];
    let mut usage = json!({"inputTokens":41000,"outputTokens":0});
    if report_switch_early {
        reports.push(json!({"inputTokens":40000,"outputTokens":0,"model":"gemini-4-argon"}));
    } else {
        usage["model"] = json!("gemini-4-argon");
    }
    let (result, _) = run_usage_reports(reports, usage).await;
    assert_eq!(result.usage.tokens_read, 41_000);
    assert_eq!(result.request_usage.len(), 2);
    assert_eq!(
        result.request_usage[0].model.as_deref(),
        Some("gemini-4-neon")
    );
    assert_eq!(result.request_usage[0].input_tokens, 40_000);
    assert_eq!(
        result.request_usage[1].model.as_deref(),
        Some("gemini-4-argon")
    );
    assert_eq!(result.request_usage[1].input_tokens, 1_000);
}

fn completion(id: &str) -> Value {
    json!({"sessionUpdate":"compaction_update","status":"completed","compactionId":id,
        "summary":"private summary"})
}

#[tokio::test]
async fn compactions_preserve_partial_text_and_usage() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        for status in ["in_progress", "failed", "cancelled", "unknown"] {
            update(
                &mut server,
                json!({"sessionUpdate":"compaction_update","status":status,
                    "compactionId":"ignored","error":"private error","summaryChunk":"private"}),
            )
            .await;
        }
        update(
            &mut server,
            json!({"sessionUpdate":"compaction_update","status":"completed"}),
        )
        .await;
        for id in [Value::Null, json!(42), json!("  ")] {
            let mut malformed = completion("invalid");
            malformed["compactionId"] = id;
            update(&mut server, malformed).await;
        }
        server
            .send(json!({"method":"session/update","params":{
                "sessionId":"other","update":completion("foreign")}}))
            .await
            .unwrap();
        let chunk = |text: &str| {
            json!({"sessionUpdate":"agent_message_chunk","messageId":"same",
                "content":{"type":"text","text":text}})
        };
        update(&mut server, chunk("Authorization: Bearer abc")).await;
        let mut late = completion("late");
        late["promptId"] = json!(9999);
        update(&mut server, late).await;
        update(&mut server, completion("a")).await;
        update(&mut server, completion("a")).await;
        update(&mut server, completion("b")).await;
        update(&mut server, chunk("defghijk")).await;
        for used in [900, 10] {
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","used":used,"size":1000,
                    "usage":{"inputTokens":20}}),
            )
            .await;
        }
        finish(&mut server, &prompt, json!({"outputTokens":4})).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert_eq!(result.text, "Authorization: Bearer abcdefghijk");
    assert_eq!(host.counts, [1, 2, 2, 2]);
    assert_eq!(host.snapshots[0], host.snapshots[1]);
    assert_eq!(result.usage.context_window_compactions, 2);
    assert_eq!(result.usage.tokens_read, 20);
    assert_eq!(result.usage.tokens_written, 4);
    assert_eq!(result.usage.tool_calls, 0);
    assert_eq!(result.request_usage.len(), 1);
    let notice = |id| {
        let item_id = format!("acp:{}", json!(["s", id]));
        TranscriptEvent::context_compaction().with_item_id(Some(item_id))
    };
    assert_eq!(
        host.events,
        [
            notice("a"),
            notice("b"),
            TranscriptEvent::agent("Authorization: Bearer [REDACTED]")
        ]
    );
}

#[tokio::test]
async fn compactions_are_session_scoped_and_replay_is_silent() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    for method in [
        "session/new",
        "session/load",
        "session/resume",
        "session/new",
    ] {
        let (mut client, mut server) = wires();
        let (mut host, _) = test_host();
        let resume = method != "session/new";
        let turn = Turn {
            session_file: Some(&path),
            resume,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let init = server.read().await.unwrap();
            let caps = if method == "session/resume" {
                json!({"sessionCapabilities":{"resume":{}}})
            } else {
                json!({"loadSession":true})
            };
            let init_result = json!({"protocolVersion":1,"agentCapabilities":caps});
            server
                .send(json!({"id":init["id"],"result":init_result}))
                .await
                .unwrap();
            let open = server.read().await.unwrap();
            assert_eq!(open["method"], method);
            update(&mut server, completion(method)).await;
            server
                .send(json!({"id":open["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
                .await
                .unwrap();
            let prompt = server.read().await.unwrap();
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","used":42,"size":100}),
            )
            .await;
            update(&mut server, completion(method)).await;
            update(&mut server, completion("live")).await;
            finish(&mut server, &prompt, Value::Null).await;
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        assert_eq!(
            result.unwrap().usage.context_window_compactions,
            u64::from(!resume)
        );
        assert_eq!(host.events.len(), usize::from(!resume));
        assert_eq!(
            host.progress.context.map(|ctx| ctx.used),
            resume.then_some(42)
        );
        let saved = read_json::<Session>(&path).unwrap();
        assert!(saved.completed_compaction_ids.contains(method));
        assert!(saved.completed_compaction_ids.contains("live"));
        // The saved cwd may start with /private/var on macOS.
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("private summary")
        );
    }
}

#[tokio::test]
async fn failed_compaction_usage_ack_does_not_checkpoint_id() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let (receipts, mut pending) = mpsc::unbounded_channel();
    host.usage_receipts = Some(receipts);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let _prompt = server.read().await.unwrap();
        update(&mut server, completion("live")).await;
        drop(pending.recv().await.unwrap());
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert!(result.is_err());
    assert_eq!(host.events.len(), 1);
    let legacy = read_json::<Value>(&path).unwrap();
    assert!(legacy.get("completed_compaction_ids").is_none());
    assert!(
        read_json::<Session>(&path)
            .unwrap()
            .completed_compaction_ids
            .is_empty()
    );
}

#[tokio::test]
async fn manual_acp_reselects_default_after_setup_mode_changes() {
    for (phase, policy, legacy_reply) in [
        ("opening", ApprovalPolicy::AskUser, false),
        ("model", ApprovalPolicy::Auto, false),
        ("thought_level", ApprovalPolicy::AskUser, false),
        ("model", ApprovalPolicy::AskUser, true),
        ("thought_level", ApprovalPolicy::Auto, true),
    ] {
        let (mut client, mut server) = wires();
        let (mut host, _rx) = test_host();
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let env = ProjectCommandEnvironment::default();
        let options = HarnessOptions {
            approval_policy: Some(policy),
            model: Some("second".into()),
            effort: Some("high".into()),
            ..Default::default()
        };
        let turn = test_turn(&root, &env, &options);
        let script = async {
            let init = server.read().await.unwrap();
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let config = json!([
                {"id":"model","currentValue":"first","options":[{"value":"second"}]},
                {"id":"thought_level","currentValue":"low","options":[{"value":"high"}]},
                {"id":"mode","currentValue":"default","options":[{"value":"default"},{"value":"auto"}]}
            ]);
            for step in ["opening", "model", "thought_level"] {
                let request = server.read().await.unwrap();
                let mut reply = json!({"sessionId":"s","configOptions":config});
                if legacy_reply {
                    reply["modes"] =
                        json!({"currentModeId":if step == phase {"auto"} else {"default"}});
                } else if step == phase {
                    update(
                        &mut server,
                        json!({"sessionUpdate":"current_mode_update","currentModeId":"auto"}),
                    )
                    .await;
                }
                server
                    .send(json!({"id":request["id"],"result":reply}))
                    .await
                    .unwrap();
            }
            let set = server.read().await.unwrap();
            assert_eq!(set["method"], "session/set_config_option");
            assert_eq!(set["params"]["configId"], "mode");
            assert_eq!(set["params"]["value"], "default");
            server
                .send(json!({"id":set["id"],"result":{"configOptions":config}}))
                .await
                .unwrap();
            let prompt = server.read().await.unwrap();
            assert_eq!(prompt["method"], "session/prompt");
            finish(&mut server, &prompt, json!({})).await;
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
            script
        );
        assert_eq!(result.unwrap().approval.unwrap().effective, policy);
    }
}

#[tokio::test]
async fn manual_acp_waits_for_legacy_confirmation_and_checks_live_changes() {
    for (policy, confirmed, changed) in [
        (ApprovalPolicy::Auto, false, false),
        (ApprovalPolicy::AskUser, true, false),
        (ApprovalPolicy::Auto, true, true),
    ] {
        let (mut client, mut server) = wires();
        let (mut host, _rx) = test_host();
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let env = ProjectCommandEnvironment::default();
        let options = HarnessOptions {
            approval_policy: Some(policy),
            ..Default::default()
        };
        let turn = test_turn(&root, &env, &options);
        let script = async {
            let init = server.read().await.unwrap();
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let open = server.read().await.unwrap();
            server
                .send(json!({"id":open["id"],"result":{"sessionId":"s","modes":{
                "currentModeId":"auto","availableModes":[{"id":"auto"},{"id":"default"}]}}}))
                .await
                .unwrap();
            let set = server.read().await.unwrap();
            assert_eq!(set["method"], "session/set_mode");
            assert_eq!(set["params"]["modeId"], "default");
            server
                .send(json!({"id":set["id"],"result":{}}))
                .await
                .unwrap();
            let mode = if confirmed { "default" } else { "auto" };
            update(
                &mut server,
                json!({"sessionUpdate":"current_mode_update","currentModeId":mode}),
            )
            .await;
            if confirmed {
                let prompt = server.read().await.unwrap();
                assert_eq!(prompt["method"], "session/prompt");
                if changed {
                    update(&mut server, json!({"sessionUpdate":"current_mode_update","currentModeId":"auto","promptId":prompt["id"]})).await;
                }
                finish(&mut server, &prompt, json!({})).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
            script
        );
        assert_eq!(result.is_ok(), confirmed && !changed);
        drop(client);
        assert!(server.read().await.is_err());
    }
}

#[tokio::test]
async fn native_acp_requires_fresh_matching_selection_before_prompt() {
    for case in [
        "ok",
        "unavailable",
        "rejected",
        "missing",
        "contradiction",
        "wrong-option",
        "past-prompt",
        "past-default",
        "notification",
        "wrong-session",
        "legacy",
        "unsafe",
        "recovery",
    ] {
        let (mut client, mut server) = wires();
        let (mut host, _rx) = test_host();
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let env = ProjectCommandEnvironment::default();
        let options = HarnessOptions {
            approval_policy: Some(ApprovalPolicy::ProviderAuto),
            ..Default::default()
        };
        assert_eq!(command_args(false, &options), ["acp", "--sandbox"]);
        let mut approval = Resolution::resolve(
            &options,
            crate::harness_adapters::CodexSandboxMode::WorkspaceWrite,
            true,
        );
        if case == "recovery" {
            approval.effective = ApprovalPolicy::AskUser;
        }
        let turn = Turn {
            approval,
            read_only: false,
            ..test_turn(&root, &env, &options)
        };
        let script = async {
            let init = server.read().await.unwrap();
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let new = server.read().await.unwrap();
            if case == "legacy" {
                server.send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"availableModes":[{"id":"auto"},{"id":"default"}],"currentModeId":"default"}}})).await.unwrap();
                let select = server.read().await.unwrap();
                assert_eq!(select["method"], "session/set_mode");
                assert_eq!(select["params"]["modeId"], "auto");
                server
                    .send(json!({"id":select["id"],"result":{}}))
                    .await
                    .unwrap();
                update(
                    &mut server,
                    json!({"sessionUpdate":"current_mode_update","currentModeId":"auto"}),
                )
                .await;
                let prompt = server.read().await.unwrap();
                assert_eq!(prompt["method"], "session/prompt");
                finish(&mut server, &prompt, json!({})).await;
                return;
            }
            let mut choices = vec![json!({"value":"default"})];
            if case != "unavailable" {
                choices.push(json!({"value":"auto"}));
            }
            let config = |mode: &str| json!([{"id":"mode","currentValue":mode,"options":choices}]);
            server.send(json!({"id":new["id"],"result":{"sessionId":"s","configOptions":config("default")}})).await.unwrap();
            if !matches!(case, "unavailable" | "recovery") {
                let select = server.read().await.unwrap();
                assert_eq!(select["params"]["value"], "auto");
                if case == "contradiction" {
                    update(
                        &mut server,
                        json!({"sessionUpdate":"current_mode_update","currentModeId":"default"}),
                    )
                    .await;
                }
                if matches!(case, "wrong-option" | "past-prompt" | "notification") {
                    let mut notification = json!({"sessionUpdate":"config_option_update","configOptions":config("auto")});
                    if case == "wrong-option" {
                        notification["configOptions"][0]["id"] = json!("other");
                        notification["configOptions"][0]["category"] = json!("mode");
                    } else if case == "past-prompt" {
                        notification["promptId"] = json!(42);
                    }
                    update(&mut server, notification).await;
                }
                let reply = match case {
                    "wrong-session" => {
                        json!({"id":select["id"],"result":{"sessionId":"other","configOptions":config("auto")}})
                    }
                    "rejected" => json!({"id":select["id"],"error":{"code":-1}}),
                    "missing" | "unsafe" | "wrong-option" | "past-prompt" | "past-default"
                    | "notification" => json!({"id":select["id"],"result":{}}),
                    _ => json!({"id":select["id"],"result":{"configOptions":config("auto")}}),
                };
                server.send(reply).await.unwrap();
                if case == "wrong-session" {
                    return;
                }
            }
            if !matches!(case, "ok" | "notification") {
                let fallback = server.read().await.unwrap();
                assert_eq!(fallback["params"]["value"], "default");
                if case == "past-default" {
                    update(&mut server, json!({"sessionUpdate":"current_mode_update","currentModeId":"default","promptId":42})).await;
                    server
                        .send(json!({"id":fallback["id"],"result":{}}))
                        .await
                        .unwrap();
                    return;
                }
                let current = if case == "unsafe" { "auto" } else { "default" };
                server
                    .send(json!({"id":fallback["id"],"result":{"configOptions":config(current)}}))
                    .await
                    .unwrap();
            }
            if case != "unsafe" {
                let prompt = server.read().await.unwrap();
                assert_eq!(prompt["method"], "session/prompt");
                finish(&mut server, &prompt, json!({})).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
            script
        );
        if matches!(case, "unsafe" | "wrong-session" | "past-default") {
            assert!(result.is_err());
            drop(client);
            assert!(server.read().await.is_err());
        } else {
            let a = result.unwrap().approval.unwrap();
            assert_eq!(
                a.effective,
                match case {
                    "ok" | "legacy" | "notification" => ApprovalPolicy::ProviderAuto,
                    "recovery" => ApprovalPolicy::AskUser,
                    _ => ApprovalPolicy::Auto,
                }
            );
            assert!(host.events[0].body().contains(
                if matches!(case, "ok" | "legacy" | "notification") {
                    "other repositories"
                } else {
                    "default"
                }
            ));
        }
    }
}

async fn opencode_open_reply(server: &mut Wire, open: &Value) {
    server.send(json!({"id":open["id"],"result":{"sessionId":"s","configOptions":[
        {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
        {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
    ]}})).await.unwrap();
}

async fn opencode_boot(server: &mut Wire) -> Value {
    let init = server.read().await.unwrap();
    server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
    let open = server.read().await.unwrap();
    opencode_open_reply(server, &open).await;
    let prompt = server.read().await.unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    prompt
}

#[tokio::test(start_paused = true)]
async fn opencode_idle_warns_then_cancels_without_second_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        opencode_boot(&mut server).await;
        let start = tokio::time::Instant::now();
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_secs(300)).await;
            server.send(json!({"method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"agent_message_chunk"}}})).await.unwrap();
            server.send(json!({"id":99999,"result":{}})).await.unwrap();
        }
        let cancel = server.read().await.unwrap();
        assert_eq!(cancel["method"], "session/cancel");
        assert_eq!(start.elapsed(), Duration::from_secs(1200));
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert!(result.err().unwrap().is::<Stalled>());
    assert_eq!(
        host.events
            .iter()
            .filter(|e| e.body().contains("10 minutes"))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn opencode_idle_ignores_completed_interview_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    host.continuation = Some("next question".into());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        let first = opencode_boot(&mut server).await;
        let mut call =
            json!({"sessionUpdate":"tool_call_update","toolCallId":"old","status":"completed"});
        update(&mut server, call.clone()).await;
        call["status"] = json!("running");
        finish(&mut server, &first, Value::Null).await;
        let second = server.read().await.unwrap();
        assert_eq!(second["method"], "session/prompt");
        for prompt in [&second, &first, &first, &first] {
            tokio::time::sleep(Duration::from_secs(300)).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","promptId":prompt["id"]}),
            )
            .await;
            update(&mut server, call.clone()).await;
        }
        let start = tokio::time::Instant::now();
        assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
        assert_eq!(start.elapsed(), Duration::from_secs(300));
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert!(result.err().unwrap().is::<Stalled>());
    assert!(host.events.iter().any(|e| e.body().contains("10 minutes")));
}

#[tokio::test(start_paused = true)]
async fn opencode_child_output_retry_and_unsupported_steer_are_isolated() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _rx) = test_host();
    let deliveries = DeliveryLog::default();
    host.deliveries = Some(deliveries.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        effort: Some("default".into()),
        ..Default::default()
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let turn = Turn {
        read_only: false,
        steer: Some(rx),
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        let prompt = opencode_boot(&mut server).await;
        let input = Steer::from("follow up");
        let id = input.id;
        tx.send(input).unwrap();
        let retry = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        update(&mut server,json!({"sessionUpdate":"session_info_update","_meta":{"opencode/retry":{"attempt":2,"nextRetryAt":retry,"error":{"message":"busy"}}}})).await;
        tokio::time::sleep(Duration::from_secs(1500)).await;
        update(
            &mut server,
            json!({"sessionUpdate":"session_info_update","_meta":{"opencode/retry":null}}),
        )
        .await;
        update(&mut server,json!({"sessionUpdate":"agent_message_chunk","messageId":"a","content":{"text":"parent"}})).await;
        let meta =
            json!({"opencode/child-session":{"id":"c","parentID":"p","depth":2,"title":"Nested"}});
        update(&mut server,json!({"sessionUpdate":"agent_message_chunk","messageId":"b","content":{"text":"child"},"_meta":meta})).await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"c:1","title":"search","_meta":meta}),
        )
        .await;
        update(&mut server,json!({"sessionUpdate":"agent_message_chunk","messageId":"a","content":{"text":" answer"}})).await;
        finish(
            &mut server,
            &prompt,
            json!({"inputTokens":2,"outputTokens":1}),
        )
        .await;
        id
    };
    let (result, id) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert_eq!(result.unwrap().text, "parent answer");
    assert_eq!(host.progress.agents[0].name, "Nested");
    assert_eq!(host.live_tools.len(), 1);
    assert_eq!(host.live_tools[0]["toolCallId"], "c:1");
    assert!(host.progress.notice.is_none());
    assert_eq!(*deliveries.lock().unwrap(), [(id, Delivery::Queued)]);
}

#[tokio::test]
async fn opencode_multiselect_custom_review_and_draft() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let schema = json!({"type":"object","properties":{
        "a":{"type":"array","items":{"type":"string","enum":["A","B"]},"minItems":1},
        "a_custom":{"type":"string"},
        "b":{"type":"string","oneOf":[{"title":"Yes","const":"yes"}]},
        "b_custom":{"type":"string"}
    },"required":["a"]});
    let mut d = form_dialog(&schema);
    d.opencode = true;
    d.bind_form(Some(&root.join("session.json")), &root, "s", Some(7))
        .unwrap();
    let mut first = true;
    let reply = d
        .interact(|q| {
            if q.kind.is_multi_select() {
                assert!(first);
                first = false;
                assert_eq!(
                    q.kind,
                    crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                        other_index: Some(2),
                        multi: true,
                    }
                );
                assert_eq!(
                    q.options
                        .iter()
                        .map(|o| o.label.as_str())
                        .collect::<Vec<_>>(),
                    ["A", "B", "Other"]
                );
                std::future::ready(Ok(multi_live_answer(&[0, 1], Some("extra"))))
            } else {
                assert_eq!(
                    q.kind,
                    crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                        other_index: Some(1),
                        multi: false,
                    }
                );
                std::future::ready(Ok(live_answer(1, "replace")))
            }
        })
        .await
        .unwrap();
    let DialogAnswer::Reply(v) = reply else {
        panic!()
    };
    assert_eq!(
        v["content"],
        json!({"a":["A","B"],"a_custom":"extra","b_custom":"replace"})
    );
    assert_eq!(
        read_json::<Value>(d.draft.as_ref().unwrap()).unwrap(),
        v["content"]
    );
    let interrupted = d
        .interact(|q| {
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["A", "B", "Other"]
            );
            assert!(q.question.contains("extra"));
            std::future::ready(Err(anyhow::anyhow!("interrupted")))
        })
        .await;
    assert!(interrupted.is_err());
    d.bind_form(Some(&root.join("session.json")), &root, "s", Some(8))
        .unwrap();
    assert!(!d.draft.unwrap().exists());
}

#[tokio::test]
async fn opencode_choice_question_promotes_field_header_and_omits_form_chrome() {
    let schema = json!({"type":"object","properties":{
        "read_limits":{
            "type":"string",
            "title":" How to read\n limits ",
            "description":"Choose how limits are reported.",
            "oneOf":[{"title":"Status bar","const":"status"},{"title":"Report","const":"report"}]
        },
        "read_limits_custom":{"type":"string"}
    },"required":["read_limits"]});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut seen = None;
    let result = dialog
        .interact(|q| {
            seen = Some(q);
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    let q = seen.unwrap();
    let labels = q
        .options
        .iter()
        .map(|o| o.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        q.kind,
        crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: labels.iter().position(|label| *label == "Other"),
            multi: false,
        }
    );
    assert_eq!(
        q.question,
        "How to read limits\nChoose how limits are reported."
    );
    assert!(!q.question.contains("Questions"), "{}", q.question);
    assert!(!q.question.contains("1 / 1"), "{}", q.question);
    assert!(!q.question.contains("(required)"), "{}", q.question);
    assert_eq!(labels, ["Status bar", "Report", "Other"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"read_limits":"status"}})));
}

#[tokio::test]
async fn opencode_choice_batch_shows_progress_only_when_multiple_fields() {
    let schema = json!({"type":"object","properties":{
        "first":{"type":"string","title":"First","description":"First description","enum":["A","B"]},
        "second":{"type":"string","title":"Second","description":"Second description","enum":["X","Y"]}
    },"required":["first","second"]});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            questions.push(q);
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(
        questions[0].question,
        "First\nQuestion 1 of 2\nFirst description"
    );
    assert_eq!(
        questions[1].question,
        "Second\nQuestion 2 of 2\nSecond description"
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"first":"A","second":"X"}})));
}

#[tokio::test]
async fn opencode_choice_question_title_and_body_fallbacks() {
    async fn first_question(schema: &Value, message: Option<&str>) -> HarnessUserQuestion {
        let dialog = opencode_dialog(schema, message);
        let mut seen = None;
        let result = dialog
            .interact(|q| {
                seen = Some(q);
                std::future::ready(Ok(live_answer(0, "")))
            })
            .await
            .unwrap();
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"scope":"a"}}))
        );
        seen.unwrap()
    }
    let schema = |field: Value| json!({"type":"object","properties":{"scope":field,"scope_custom":{"type":"string"}}});
    let cases = [
        (
            schema(json!({"type":"string","description":"Pick a scope","enum":["a"]})),
            Some("Choose a scope"),
            "Choose a scope\nPick a scope",
        ),
        (
            schema(json!({"type":"string","title":"Scope","enum":["a"]})),
            Some("Choose a scope"),
            "Scope\nChoose a scope",
        ),
        (schema(json!({"type":"string","enum":["a"]})), None, "scope"),
        (
            schema(json!({"type":"string","title":"Scope","enum":["a"]})),
            Some("Scope"),
            "Scope",
        ),
        (
            schema(json!({"type":"string","title":"Scope","description":"Scope","enum":["a"]})),
            Some("Choose a scope"),
            "Scope",
        ),
    ];
    for (schema, message, expected) in cases {
        assert_eq!(
            first_question(&schema, message).await.question,
            expected,
            "{schema} {message:?}"
        );
    }
}

#[tokio::test]
async fn opencode_generic_form_hints_typed_fields_and_keeps_validation_guidance() {
    let schema = json!({"type":"object","properties":{
        "count":{
            "type":"number",
            "title":"Count",
            "description":"How many entries?"
        },
        "mode":{
            "type":"string",
            "title":"Mode",
            "description":"Pick a mode",
            "oneOf":[{"title":"Fast","const":"fast"}]
        }
    },"required":["count","mode"]});
    let dialog = opencode_dialog(&schema, Some("Configure"));
    let mut prompts = Vec::new();
    let mut count_attempts = 0;
    let result = dialog
        .interact(|q| {
            if q.options.iter().any(|o| o.label == "Submit") {
                return std::future::ready(Ok(live_answer(0, "")));
            }
            let prompt = q.question.clone();
            prompts.push(prompt.clone());
            if prompt.starts_with("Count\n") {
                count_attempts += 1;
                let notes = if count_attempts == 1 { "invalid" } else { "7" };
                return std::future::ready(Ok(live_answer(0, notes)));
            }
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(
        prompts[0],
        "Count\nQuestion 1 of 2\nHow many entries?\nEnter a JSON number (required)."
    );
    assert_eq!(
        prompts[1],
        format!(
            "{}\nEnter a value matching {}.",
            prompts[0], schema["properties"]["count"]
        )
    );
    assert_eq!(prompts[2], "Mode\nQuestion 2 of 2\nPick a mode");
    for prompt in &prompts {
        assert!(!prompt.contains("(count,"), "{prompt}");
        assert!(!prompt.contains("(mode,"), "{prompt}");
        assert!(!prompt.contains(", required"), "{prompt}");
        assert!(
            !prompt.lines().next().unwrap().contains("(required)"),
            "{prompt}"
        );
    }
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"count":7,"mode":"fast"}})));
}

#[tokio::test]
async fn opencode_whole_form_without_properties_keeps_json_body_and_fallback_title() {
    let schema = json!({"type":"object","properties":{}});
    let pretty = serde_json::to_string_pretty(&schema).unwrap();
    for (message, title) in [
        (Some("Configure"), "Configure"),
        (None, "OpenCode needs input"),
    ] {
        let dialog = opencode_dialog(&schema, message);
        let mut seen = None;
        let result = dialog
            .interact(|q| {
                seen = Some(q);
                std::future::ready(Ok(live_answer(0, "{}")))
            })
            .await
            .unwrap();
        let q = seen.unwrap();
        assert_eq!(
            q.kind,
            crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(0),
                multi: false,
            }
        );
        assert_eq!(
            q.question,
            format!("{title}\nSupply the form as JSON in the answer notes.\n{pretty}")
        );
        assert_eq!(
            q.options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["Other"]
        );
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{}}))
        );
    }
}

#[tokio::test]
async fn antigravity_generic_form_keeps_its_existing_prompt_format() {
    let schema = json!({"type":"object","properties":{
        "project":{"type":"string","title":"Project","description":"Project name"}
    },"required":["project"]});
    let dialog = form_dialog(&schema);
    let mut seen = None;
    let result = dialog
        .interact(|q| {
            seen = Some(q);
            std::future::ready(Ok(live_answer(0, "Forgra")))
        })
        .await
        .unwrap();
    let q = seen.unwrap();
    assert_eq!(
        q.kind,
        crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
            other_index: Some(0),
            multi: false,
        }
    );
    assert_eq!(
        q.question,
        "Configure\nProject (project, string, required)\nProject name"
    );
    assert_eq!(
        q.options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        ["Other"]
    );
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"project":"Forgra"}}))
    );
}

#[tokio::test]
async fn opencode_optional_choices_show_only_real_answers_and_supported_other() {
    let schema = json!({"type":"object","properties":{
        "a":{
            "type":"string",
            "enum":["Skip","Cancel form","Submit"]
        },
        "a_custom":{"type":"string"},
        "b":{"type":"string","enum":["Only"]}
    }});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            let labels = q
                .options
                .iter()
                .map(|o| o.label.clone())
                .collect::<Vec<_>>();
            questions.push((q.kind, labels));
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(
        questions[0],
        (
            crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: Some(3),
                multi: false,
            },
            vec!["Skip", "Cancel form", "Submit", "Other"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        )
    );
    assert_eq!(
        questions[1],
        (
            crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: None,
                multi: false,
            },
            vec!["Only".to_owned()]
        )
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"Skip","b":"Only"}})));
}

#[tokio::test]
async fn opencode_multiselect_collects_checked_indices_and_custom_text_in_one_answer() {
    let schema = json!({"type":"object","properties":{
        "pick":{"type":"array","items":{"type":"string","enum":["A","B","C"]},"minItems":1},
        "pick_custom":{"type":"string"}
    },"required":["pick"]});
    let dialog = opencode_dialog(&schema, Some("Pick"));
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                    other_index: Some(3),
                    multi: true,
                }
            );
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["A", "B", "C", "Other"]
            );
            std::future::ready(Ok(multi_live_answer(&[2, 0], Some("custom"))))
        })
        .await
        .unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"pick":["C","A"],"pick_custom":"custom"}})));
}

#[tokio::test]
async fn opencode_field_validation_failure_stays_on_field_and_retains_earlier_answer() {
    let schema = json!({"type":"object","properties":{
        "a":{"type":"string","enum":["A"]},
        "b":{"type":"array","items":{"type":"string","enum":["B"]},"minItems":1},
        "b_custom":{"type":"string","maxLength":3}
    },"required":["a","b"]});
    let dialog = opencode_dialog(&schema, Some("Configure"));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, ""))),
                1 => std::future::ready(Ok(multi_live_answer(&[0], Some("toolong")))),
                2 => {
                    assert!(q.question.contains("Choose a value allowed by this field."));
                    std::future::ready(Ok(multi_live_answer(&[0], Some("ok"))))
                }
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"A","b":["B"],"b_custom":"ok"}})));
}

#[tokio::test]
async fn generic_form_real_choice_named_like_an_action_is_not_filtered_or_rewritten() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "choice":{"type":"string","oneOf":[
                {"const":"skip","title":"Skip"},
                {"const":"cancel","title":"Cancel form"},
                {"const":"submit","title":"Submit"}
            ]}
        }
    }));
    let mut labels = Vec::new();
    let result = dialog
        .interact(|q| {
            labels = q.options.iter().map(|o| o.label.clone()).collect();
            assert_eq!(q.kind.other_option_index(), None);
            let index = q
                .options
                .iter()
                .position(|o| o.label == "Cancel form")
                .unwrap();
            std::future::ready(Ok(live_answer(index, "")))
        })
        .await
        .unwrap();
    assert_eq!(labels, ["Skip", "Cancel form", "Submit"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"choice":"cancel"}})));
}

#[tokio::test]
async fn generic_form_typed_value_validation_retains_previous_fields() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "a":{"type":"string","title":"A"},
            "b":{"type":"integer","title":"B"}
        }
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, "first"))),
                1 => std::future::ready(Ok(live_answer(0, "not-json"))),
                2 => {
                    assert!(q.question.contains("Enter a value matching"));
                    std::future::ready(Ok(live_answer(0, "7")))
                }
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"first","b":7}})));
}

#[tokio::test]
async fn generic_form_whole_object_invalid_json_stays_in_editor_unless_valid() {
    let dialog = form_dialog(&json!({"type":"object","properties":{}}));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["Other"]
            );
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                    other_index: Some(0),
                    multi: false,
                }
            );
            match step {
                0 => std::future::ready(Ok(live_answer(0, "{invalid"))),
                1 => std::future::ready(Ok(live_answer(0, r#"{"ok":true}"#))),
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"ok":true}})));
}

#[tokio::test]
async fn generic_form_accepts_json_array_for_string_list_property() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {
            "tags": {"type": "array", "items": {"type": "string"}, "title": "Tags"}
        }
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["Other"]
            );
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, "not json"))),
                1 => std::future::ready(Ok(live_answer(0, r#"["one","two"]"#))),
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"tags":["one","two"]}})));
}

#[tokio::test]
async fn opencode_fallback_uses_custom_companion_as_parent_other() {
    let schema = json!({
        "type": "object",
        "properties": {
            "count": {"type": "number", "title": "Count"},
            "scope": {"type": "string", "title": "Scope", "enum": ["alpha", "beta"]},
            "scope_custom": {"type": "string"}
        },
        "required": ["scope"]
    });
    for (choice, notes, expected) in [
        (0, "", json!({"count": 7, "scope": "alpha"})),
        (
            2,
            "custom",
            json!({"count": 7, "scope": "alpha", "scope_custom": "custom"}),
        ),
    ] {
        let dialog = opencode_dialog(&schema, Some("Configure"));
        let mut prompts = Vec::new();
        let result = dialog
            .interact(|q| {
                let labels = q
                    .options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>();
                prompts.push((q.question.clone(), labels.clone(), q.kind));
                if q.question.starts_with("Count\n") {
                    std::future::ready(Ok(live_answer(0, "7")))
                } else {
                    std::future::ready(Ok(live_answer(choice, notes)))
                }
            })
            .await
            .unwrap();
        assert_eq!(prompts.len(), 2, "{prompts:?}");
        assert!(
            prompts
                .iter()
                .all(|(question, _, _)| !question.starts_with("scope_custom")
                    && !question.contains("scope_custom"))
        );
        assert_eq!(prompts[1].1, ["alpha", "beta", "Other"]);
        assert_eq!(prompts[1].2.other_option_index(), Some(2));
        assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":expected})));
    }
}

#[tokio::test]
async fn opencode_draft_restoration_exposes_previous_choices() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let schema = json!({
        "type": "object",
        "properties": {
            "multi": {"type": "array", "items": {"type": "string", "enum": ["X", "Y"]}},
            "multi_custom": {"type": "string"},
            "single": {"type": "string", "enum": ["A", "B"]}
        },
        "required": ["multi", "single"]
    });
    let mut dialog = opencode_dialog(&schema, Some("Configure"));
    dialog
        .bind_form(Some(&root.join("session.json")), &root, "s", Some(7))
        .unwrap();
    dialog
        .interact(|q| {
            if q.kind.is_multi_select() {
                std::future::ready(Ok(multi_live_answer(&[1], None)))
            } else {
                std::future::ready(Ok(live_answer(1, "")))
            }
        })
        .await
        .unwrap();
    let mut restored = Vec::new();
    let result = dialog
        .interact(|q| {
            restored.push((
                q.restored_indices.clone(),
                q.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>(),
            ));
            if q.kind.is_multi_select() {
                std::future::ready(Ok(multi_live_answer(&[1], None)))
            } else {
                std::future::ready(Ok(live_answer(1, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(
        restored,
        [
            (
                vec![1],
                vec!["X".to_owned(), "Y".to_owned(), "Other".to_owned()]
            ),
            (vec![1], vec!["A".to_owned(), "B".to_owned()]),
        ]
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"multi":["Y"],"single":"B"}})));
}

#[test]
fn opencode_question_kind_round_trips_and_legacy_acp_question_stays_readable() {
    let kind = crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
        other_index: Some(2),
        multi: false,
    };
    let encoded = serde_json::to_value(kind).unwrap();
    assert_eq!(
        serde_json::from_value::<crate::harness_adapters::HarnessQuestionKind>(encoded).unwrap(),
        kind
    );
    let legacy = json!({"acp_question":{"other_index":1}});
    assert_eq!(
        serde_json::from_value::<crate::harness_adapters::HarnessQuestionKind>(legacy.clone())
            .unwrap(),
        crate::harness_adapters::HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false
        }
    );
    assert_eq!(
        serde_json::to_value(crate::harness_adapters::HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        })
        .unwrap(),
        legacy
    );
    let question = HarnessUserQuestion {
        explain: None,
        question: "How to read limits\nChoose a limit source.".into(),
        options: vec![crate::workflows::types::UserQuestionOption {
            label: "Other".into(),
            description: "Write a custom answer".into(),
            recommended: false,
        }],
        kind,
        restored_indices: Vec::new(),
    };
    let encoded = serde_json::to_value(&question).unwrap();
    assert_eq!(
        serde_json::from_value::<HarnessUserQuestion>(encoded).unwrap(),
        question
    );
}

#[test]
fn opencode_concurrent_catalog_writers_preserve_confirmed_empty_variants() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for id in ["provider/one", "provider/two"] {
            let root = &root;
            let barrier = &barrier;
            scope.spawn(move||{
                let mut config=json!([{"category":"model","currentValue":id,"options":[{"name":"One","value":"provider/one"},{"name":"Two","value":"provider/two"}]}]);
                if id=="provider/two"{config.as_array_mut().unwrap().push(json!({"category":"thought_level","currentValue":"high","options":[{"value":"high","name":"High"}]}));}
                let session=Session{provider:Some(Provider::OpenCode.harness_kind()),session_id:id.into(),completed_compaction_ids:Default::default(),last_session_usd:None, opencode_context: None,cwd:root.clone(),config,commands:Value::Null,images:None,writable_agent:None};
                barrier.wait();
                crate::harness_catalog::persist_opencode_session_catalog(root,&session).unwrap();
            });
        }
    });
    let (catalog, warning) = crate::harness_catalog::load_tui_model_catalog(&root);
    assert!(warning.is_none());
    let entry = catalog.harness(Provider::OpenCode.harness_kind());
    assert_eq!(entry.discovered_effort_models.len(), 2);
    assert!(
        entry
            .models
            .iter()
            .find(|m| m.value == "provider/one")
            .unwrap()
            .efforts
            .is_empty()
    );
    assert_eq!(
        entry
            .models
            .iter()
            .find(|m| m.value == "provider/two")
            .unwrap()
            .efforts,
        ["high"]
    );
}

#[tokio::test]
async fn opencode_unadvertised_agent_is_rejected_before_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        opencode_agent: Some("absent".into()),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .await
            .unwrap();
        let open = server.read().await.unwrap();
        server.send(json!({"id":open["id"],"result":{"sessionId":"s","configOptions":[
            {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]}
        ]}})).await.unwrap();
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
        script
    );
    assert!(result.err().unwrap().to_string().contains("absent"));
}

fn opencode_usd_update(amount: f64, used: u64, size: u64) -> Value {
    json!({
        "sessionUpdate":"usage_update",
        "used":used,
        "size":size,
        "usage":{"inputTokens":10,"outputTokens":4,"model":"p/m"},
        "cost":{"currency":"USD","amount":amount}
    })
}

#[tokio::test(start_paused = true)]
async fn opencode_settlement_confirms_exact_before_or_after_response() {
    for report_after in [false, true] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("acp.json");
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            session_file: Some(&path),
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let prompt = opencode_boot(&mut server).await;
            let report = opencode_usd_update(0.20, 420, 1000);
            if report_after {
                finish(
                    &mut server,
                    &prompt,
                    json!({"inputTokens":10,"outputTokens":4}),
                )
                .await;
                update(&mut server, report).await;
            } else {
                update(&mut server, report).await;
                finish(
                    &mut server,
                    &prompt,
                    json!({"inputTokens":10,"outputTokens":4}),
                )
                .await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        let result = result.unwrap();
        let record = &result.request_usage[0];
        assert_eq!(
            record.reported_turn_usd.as_ref().and_then(|n| n.as_f64()),
            Some(0.20),
            "report_after={report_after}"
        );
        assert!(record.reported_turn_usd_partial.is_none());
        let saved = read_json::<Session>(&path).unwrap();
        assert_eq!(saved.last_session_usd, Some(0.20));
        assert_eq!(
            saved.opencode_context,
            Some(OpenCodeContext {
                used: 420,
                capacity: Some(1000),
                model_id: "p/m".into(),
            })
        );
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_settlement_timeout_leaves_unknown_and_ignores_late_report() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let prompt = opencode_boot(&mut server).await;
        finish(&mut server, &prompt, Value::Null).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert!(result.request_usage[0].reported_turn_usd.is_none());
    assert!(result.request_usage[0].reported_turn_usd_partial.is_none());
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(saved.last_session_usd, None);
    assert_eq!(saved.opencode_context, None);
    assert!(host.progress.context.is_none());
}

#[tokio::test(start_paused = true)]
async fn opencode_terminal_report_requires_following_activity_but_tolerates_other_updates() {
    for trailing_activity in [false, true] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("acp.json");
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            session_file: Some(&path),
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let prompt = opencode_boot(&mut server).await;
            if trailing_activity {
                update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}),
                )
                .await;
                finish(&mut server, &prompt, Value::Null).await;
            } else {
                finish(&mut server, &prompt, Value::Null).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late settlement"}}),
                )
                .await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"late"}]}),
                )
                .await;
                update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        let result = result.unwrap();
        let record = &result.request_usage[0];
        if trailing_activity {
            assert_eq!(
                record
                    .reported_turn_usd_partial
                    .as_ref()
                    .and_then(|n| n.as_f64()),
                Some(0.20)
            );
            assert!(record.reported_turn_usd.is_none());
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        } else {
            assert_eq!(
                record.reported_turn_usd.as_ref().and_then(|n| n.as_f64()),
                Some(0.20)
            );
            assert_eq!(
                read_json::<Session>(&path).unwrap().last_session_usd,
                Some(0.20)
            );
            assert_eq!(result.text, "");
            assert!(
                !host
                    .events
                    .iter()
                    .any(|event| event.body().contains("late settlement")),
                "late settlement text must not be emitted"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_context_survives_resume_but_not_load_history_or_model_change() {
    // Restored session retains its matching saved context and ignores load replay.
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    write_json(
        &path,
        &Session {
            provider: Some(Provider::OpenCode.harness_kind()),
            completed_compaction_ids: Default::default(),
            last_session_usd: Some(0.0),
            opencode_context: Some(OpenCodeContext {
                used: 420,
                capacity: Some(1000),
                model_id: "p/m".into(),
            }),
            session_id: "s".into(),
            cwd: root.clone(),
            config: json!([
                {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
            ]),
            commands: Value::Null,
            images: Some(false),
            writable_agent: None,
        },
    )
    .unwrap();
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        resume: true,
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let load = server.read().await.unwrap();
        assert_eq!(load["method"], "session/load");
        update(&mut server, opencode_usd_update(0.99, 999, 1000)).await;
        server
            .send(json!({"id":load["id"],"result":{
                "sessionId":"s",
                "modes":{"currentModeId":"build","availableModes":[{"id":"build"}]},
                "configOptions":[
                    {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                    {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
                ]
            }}))
            .await
            .unwrap();
        let prompt = server.read().await.unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert_eq!(
        host.progress.context,
        Some(crate::agent_progress::Context {
            used: 420,
            capacity: Some(1000),
        })
    );
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(
        saved.opencode_context,
        Some(OpenCodeContext {
            used: 420,
            capacity: Some(1000),
            model_id: "p/m".into(),
        })
    );

    // A confirmed model identity change clears and persists the removal.
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    {
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            session_file: Some(&path),
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let prompt = opencode_boot(&mut server).await;
            update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
            update(
                &mut server,
                json!({"sessionUpdate":"config_option_update","configOptions":[
                    {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                    {"category":"model","id":"model","currentValue":"p/n","options":[{"value":"p/m","name":"Model"},{"value":"p/n","name":"Other"}]}
                ]}),
            )
            .await;
            finish(&mut server, &prompt, Value::Null).await;
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        result.unwrap();
        assert!(host.progress.context.is_none());
        assert_eq!(read_json::<Session>(&path).unwrap().opencode_context, None);
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_compaction_clears_saved_context() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let prompt = opencode_boot(&mut server).await;
        update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
        update(
            &mut server,
            json!({"sessionUpdate":"compaction_update","status":"completed","compactionId":"compact-1"}),
        )
        .await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert!(host.progress.context.is_none());
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(saved.opencode_context, None);
    assert!(saved.completed_compaction_ids.contains("compact-1"));
}

#[tokio::test(start_paused = true)]
async fn opencode_setup_usage_context_is_saved_and_seeded() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let open = server.read().await.unwrap();
        assert_eq!(open["method"], "session/new");
        update(
            &mut server,
            json!({
                "sessionUpdate":"usage_update",
                "used":333,
                "size":1000,
                "usage":{"model":"p/m"}
            }),
        )
        .await;
        server
            .send(json!({"id":open["id"],"result":{
                "sessionId":"s",
                "modes":{"currentModeId":"build","availableModes":[{"id":"build"}]},
                "configOptions":[
                    {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                    {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
                ]
            }}))
            .await
            .unwrap();
        let prompt = server.read().await.unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert_eq!(
        host.progress.context,
        Some(crate::agent_progress::Context {
            used: 333,
            capacity: Some(1000),
        })
    );
    assert_eq!(
        read_json::<Session>(&path).unwrap().opencode_context,
        Some(OpenCodeContext {
            used: 333,
            capacity: Some(1000),
            model_id: "p/m".into(),
        })
    );
}

#[tokio::test]
async fn root_constraint_reviews_second_field() {
    let schema = json!({"type":"object","properties":{"a":{"type":"string","enum":["A","B"]},"b":{"type":"string","enum":["A","B"]}},"required":["a","b"],"not":{"properties":{"b":{"const":"A"}},"required":["b"]}});
    for dialog in [
        form_dialog(&schema),
        opencode_dialog(&schema, Some("Configure")),
    ] {
        let mut answers = [0, 0, 2, 1].into_iter();
        let result = dialog
            .interact(|_| std::future::ready(Ok(live_answer(answers.next().unwrap(), ""))))
            .await
            .unwrap();
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v["content"] == json!({"a":"A","b":"B"}))
        );
    }
}

#[tokio::test]
async fn opencode_multiselect_keep_accepts_restored_checks_during_review() {
    let schema = json!({"type":"object","properties":{
        "a":{"type":"array","items":{"type":"string","enum":["A","B"]}},
        "b":{"type":"string","enum":["A","B"]}
    },"required":["a","b"],"not":{"properties":{"b":{"const":"A"}},"required":["b"]}});
    let mut step = 0;
    let reply = opencode_dialog(&schema, Some("Configure"))
        .interact(|q| {
            step += 1;
            std::future::ready(Ok(match step {
                1 => multi_live_answer(&[0], None),
                2 => live_answer(0, ""),
                3 => {
                    assert_eq!(q.restored_indices, [0]);
                    let id = q.explain.unwrap();
                    let keep =
                        id.submission(&q.question, "A, Keep current answer", 0, &[0, 2], None);
                    assert_eq!(keep.status(), Some("resolved"));
                    assert!(keep.body().is_empty());
                    assert_eq!(
                        id.submission(&q.question, "A", 0, &[0], None).status(),
                        Some("answered")
                    );
                    multi_live_answer(&[0, 2], None)
                }
                4 => live_answer(1, ""),
                _ => panic!("unexpected question"),
            }))
        })
        .await
        .unwrap();
    assert!(matches!(reply, DialogAnswer::Reply(v) if v["content"] == json!({"a":["A"],"b":"B"})));
}

#[tokio::test(start_paused = true)]
async fn opencode_settlement_only_after_success() {
    for (complete, close, timeout) in [(true, true, 1000), (false, true, 1000), (true, false, 40)] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            ..test_turn(&root, &env, &opts)
        };
        let script = async move {
            let prompt = opencode_boot(&mut server).await;
            if complete {
                finish(&mut server, &prompt, json!({})).await;
            }
            if !close {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_millis(timeout)),
            script
        );
        assert_eq!(result.is_ok(), complete, "{:?}", result.err());
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_interview_older_cost_does_not_replace_latest_balance() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("interview.json");
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    for resume in [false, true] {
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        if !resume {
            host.continuation = Some("next question".into());
        }
        let turn = Turn {
            read_only: false,
            resume,
            session_file: Some(&path),
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            let first = opencode_boot(&mut server).await;
            if resume {
                update(&mut server, opencode_usd_update(1.0, 50, 100)).await;
                finish(&mut server, &first, Value::Null).await;
            } else {
                let mut early = opencode_usd_update(0.25, 10, 100);
                early["promptId"] = first["id"].clone();
                update(&mut server, early.clone()).await;
                finish(&mut server, &first, Value::Null).await;
                let second = server.read().await.unwrap();
                assert_eq!(second["method"], "session/prompt");
                let mut latest = opencode_usd_update(0.75, 40, 100);
                latest["promptId"] = second["id"].clone();
                update(&mut server, latest).await;
                early["usage"]["inputTokens"] = json!(25);
                update(&mut server, early).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","promptId":first["id"]}),
                )
                .await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"tool_call","_meta":{"opencode/child-session":{"id":"c"}}}),
                )
                .await;
                finish(&mut server, &second, Value::Null).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(10)),
            script
        );
        let outcome = result.unwrap();
        if !resume {
            assert_eq!(outcome.request_usage[0].input_tokens, 25);
            assert_eq!(outcome.request_usage[1].input_tokens, 10);
        }
        assert_eq!(
            outcome.request_usage[0]
                .reported_turn_usd
                .as_ref()
                .and_then(|n| n.as_f64()),
            Some(if resume { 0.25 } else { 0.75 })
        );
        assert_eq!(
            read_json::<Session>(&path).unwrap().last_session_usd,
            Some(if resume { 1.0 } else { 0.75 })
        );
    }
}

const MINUTE: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn idle_303eed9a_two_silent_commands_finish_without_recovery() {
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.idle_timeout = Some(MINUTE * 10);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server.read().await.unwrap();
        for (id, status) in [("first", "in_progress"), ("second", "inProgress")] {
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":id,"status":status}),
            )
            .await;
            assert!(
                tokio::time::timeout(MINUTE * 35, server.read())
                    .await
                    .is_err()
            );
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"}),
            )
            .await;
        }
        finish(&mut server, &primary, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert!(host.recoveries.is_empty());
}

#[tokio::test(start_paused = true)]
async fn idle_running_tool_ignores_usage_duplicates_and_stale_progress() {
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.idle_timeout = Some(MINUTE * 10);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let start = tokio::time::Instant::now();
    let script = async {
        boot(&mut server, "session/new").await;
        server.read().await.unwrap();
        let tool = json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"running","rawOutput":"starting"});
        update(&mut server, tool.clone()).await;
        let plan =
            json!({"sessionUpdate":"plan","entries":[{"content":"work","status":"in_progress"}]});
        update(&mut server, plan.clone()).await;
        for _ in 0..5 {
            tokio::time::sleep(MINUTE * 10).await;
            update(&mut server, plan.clone()).await;
            server.send(json!({"method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"agent_message_chunk","content":{"text":"wrong session"}}}})).await.unwrap();
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","used":42}),
            )
            .await;
            update(&mut server, tool.clone()).await;
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"a","title":"partial"}),
            )
            .await;
            update(&mut server, json!({"sessionUpdate":"tool_call_update","promptId":999,"toolCallId":"a","status":"completed"})).await;
        }
        assert_eq!(server.read().await.unwrap()["method"], "session/prompt");
        assert_eq!(start.elapsed(), MINUTE * 60);
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert_eq!(result.err().unwrap().to_string(), "test idle stall");
    assert_eq!(start.elapsed(), MINUTE * 120);
    assert_eq!(host.recoveries, [(0, MINUTE * 60), (1, MINUTE * 60)]);
}

#[tokio::test(start_paused = true)]
async fn idle_progress_and_dialog_restore_budget_with_outstanding_recoveries() {
    let (mut client, mut server) = wires();
    let (mut host, mut rx) = test_host();
    host.idle_timeout = Some(MINUTE * 10);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let mut prompts = vec![server.read().await.unwrap()];
        for progress in [
            json!({"sessionUpdate":"agent_thought_chunk","content":{"text":"working"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"a","status":"started"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","rawOutput":"done"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"failed"}),
        ] {
            prompts.push(server.read().await.unwrap());
            update(&mut server, progress).await;
        }
        prompts.push(server.read().await.unwrap());
        permission(&mut server, 82).await;
        let (_, answer) = rx.recv().await.unwrap();
        assert!(
            tokio::time::timeout(MINUTE * 90, server.read())
                .await
                .is_err()
        );
        answer.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 82);
        prompts.push(server.read().await.unwrap());
        for prompt in prompts {
            assert_eq!(prompt["method"], "session/prompt");
            finish(&mut server, &prompt, Value::Null).await;
        }
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert_eq!(
        host.recoveries,
        [10, 10, 60, 60, 10, 10].map(|m| (0, MINUTE * m))
    );
}

#[tokio::test(start_paused = true)]
async fn opencode_idle_child_outlives_parent_and_stalls_after_seventy_minutes() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(Utf8Path::new("."), &env, &opts)
    };
    let script = async {
        opencode_boot(&mut server).await;
        let mut tool = json!({"sessionUpdate":"tool_call","toolCallId":"same","status":"started"});
        update(&mut server, tool.clone()).await;
        tool["_meta"] = json!({"opencode/child-session":{"id":"child"}});
        update(&mut server, tool.clone()).await;
        tokio::time::sleep(MINUTE * 50).await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"same","status":"completed"}),
        )
        .await;
        tokio::time::sleep(MINUTE * 50).await;
        tool["rawOutput"] = json!("more");
        update(&mut server, tool).await;
        let start = tokio::time::Instant::now();
        for minutes in [30, 35] {
            tokio::time::sleep(MINUTE * minutes).await;
            update(
                &mut server,
                json!({"sessionUpdate":"session_info_update","_meta":{"opencode/retry":null}}),
            )
            .await;
        }
        assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
        assert_eq!(start.elapsed(), MINUTE * 70);
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let error = result.err().unwrap();
    assert!(error.is::<Stalled>());
    assert!(error.to_string().contains("70 minutes"));
    assert_eq!(
        host.idle_warnings,
        [tokio::time::Instant::now() - MINUTE * 10]
    );
    assert_eq!(
        host.events
            .iter()
            .filter(|e| e.body().contains("60 minutes"))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn idle_child_progress_only_counts_during_execution() {
    let (mut host, _) = test_host();
    let mut idle = idle::Idle::new(Some(MINUTE * 10));
    let prompts = BTreeMap::from([(1, PromptKind::Primary)]);
    let start = tokio::time::Instant::now();
    let mut child = json!({"_meta":{"opencode/child-session":{"id":"child"}}});
    for kind in [
        "agent_message_chunk",
        "agent_thought_chunk",
        "plan",
        "tool_call_update",
    ] {
        tokio::time::advance(MINUTE).await;
        child["sessionUpdate"] = json!(kind);
        child["content"] = json!({"text":"hello"});
        child["entries"] = json!([]);
        child["toolCallId"] = json!("a");
        child["rawOutput"] = json!("output");
        idle.update(&json!({"update":child}), true, &prompts, &mut host);
        assert_eq!(idle.deadline(), Some(start + MINUTE * 10));
    }
    child["status"] = json!("running");
    idle.update(&json!({"update":child}), true, &prompts, &mut host);
    tokio::time::advance(MINUTE).await;
    child["status"] = json!("completed");
    idle.update(&json!({"update":child}), true, &prompts, &mut host);
    assert_eq!(idle.deadline(), Some(start + MINUTE * 15));
}

#[tokio::test(start_paused = true)]
async fn idle_recovery_owns_call_started_after_primary_pending() {
    let (mut host, _) = test_host();
    let mut idle = idle::Idle::new(Some(MINUTE * 10));
    let mut prompts = BTreeMap::from([(1, PromptKind::Primary)]);
    let mut call =
        json!({"update":{"sessionUpdate":"tool_call","toolCallId":"a","status":"pending"}});
    idle.update(&call, false, &prompts, &mut host);
    prompts.insert(2, PromptKind::Recovery);
    call["promptId"] = json!(2);
    call["update"]["status"] = json!("running");
    idle.update(&call, false, &prompts, &mut host);
    prompts.remove(&1);
    idle.prompt_done(1, &mut host);
    tokio::time::advance(MINUTE).await;
    call["update"]["rawOutput"] = json!("progress");
    idle.update(&call, false, &prompts, &mut host);
    let now = tokio::time::Instant::now();
    assert_eq!(idle.deadline(), Some(now + MINUTE * 60));
    idle.prompt_done(2, &mut host);
    assert_eq!(idle.deadline(), Some(now + MINUTE * 10));
}

#[tokio::test(start_paused = true)]
async fn idle_terminal_updates_retire_calls_and_late_duplicates_cannot_restart_them() {
    let (mut host, _) = test_host();
    let mut idle = idle::Idle::new(Some(MINUTE * 10));
    let prompts = BTreeMap::from([(1, PromptKind::Primary)]);
    for status in [
        "completed",
        "failed",
        "cancelled",
        "interrupted",
        "declined",
    ] {
        idle.prompt(PromptKind::Primary, &mut host);
        let mut params =
            json!({"promptId":1,"update":{"sessionUpdate":"tool_call","toolCallId":"a"}});
        for state in [Value::Null, json!("pending"), json!("started")] {
            let minutes = if state == "started" { 60 } else { 10 };
            params["update"]["status"] = state;
            idle.update(&params, false, &prompts, &mut host);
            assert_eq!(
                idle.deadline(),
                Some(tokio::time::Instant::now() + MINUTE * minutes)
            );
        }
        tokio::time::advance(MINUTE * 45).await;
        params["update"]["status"] = json!(status);
        idle.update(&params, false, &prompts, &mut host);
        params["update"]["status"] = json!("running");
        idle.update(&params, false, &prompts, &mut host);
        assert_eq!(
            idle.deadline(),
            Some(tokio::time::Instant::now() + MINUTE * 10)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn idle_running_tool_respects_disabled_policy_deadline_and_cancel() {
    for (enabled, cancel) in [(false, false), (true, false), (true, true)] {
        let (mut client, mut server) = wires();
        let (mut host, _) = test_host();
        host.idle_timeout = enabled.then_some(MINUTE * 10);
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            ..test_turn(Utf8Path::new("."), &env, &opts)
        };
        let token = turn.cancellation.clone();
        let script = async {
            boot(&mut server, "session/new").await;
            let prompt = server.read().await.unwrap();
            update(
                &mut server,
                json!({"sessionUpdate":"tool_call","toolCallId":"a","status":"started"}),
            )
            .await;
            if cancel {
                tokio::time::sleep(MINUTE * 2).await;
                token.cancel();
                assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
                finish(&mut server, &prompt, Value::Null).await;
            }
        };
        let limit = MINUTE * if enabled { 15 } else { 150 };
        let start = tokio::time::Instant::now();
        let (result, ()) = tokio::join!(run_connected(&mut client, turn, &mut host, limit), script);
        let error = result.err().unwrap();
        if !cancel {
            assert!(error.to_string().contains("step timed out"));
            assert_eq!(start.elapsed(), limit);
        }
        assert!(host.recoveries.is_empty());
    }
}
