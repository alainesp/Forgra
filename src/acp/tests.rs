mod idle_recovery;
mod permissions;
mod providers;
mod questions;
mod sessions;
mod steering;
mod usage;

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
            let root = self.trust_root.as_ref().unwrap();
            if self.scope.is_some() {
                crate::opencode_trust::chat::Scope::load(root, self.role().unwrap(), None)?
                    .forget()?;
            } else {
                crate::opencode_trust::revoke_opencode_profile_trust(root, profile)?;
            }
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

fn opencode_usd_update(amount: f64, used: u64, size: u64) -> Value {
    json!({
        "sessionUpdate":"usage_update",
        "used":used,
        "size":size,
        "usage":{"inputTokens":10,"outputTokens":4,"model":"p/m"},
        "cost":{"currency":"USD","amount":amount}
    })
}

const MINUTE: Duration = Duration::from_secs(60);
