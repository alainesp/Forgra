mod chat_host;
mod idle_recovery;
mod json_output;
mod permissions;
mod progress;
mod providers;
mod questions;
mod sessions;
mod steering;
mod usage;
mod wire;

pub(crate) use wire::{AcpGuard, FakeServer};

use super::*;
use crate::harness_adapters::{ApprovalPolicy, EffectiveApproval, HarnessLiveAnswer};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::oneshot;

type Wire = Connection<WriteHalf<DuplexStream>, ReadHalf<DuplexStream>>;

#[test]
fn antigravity_prompt_banner_error_carries_quota_marker() {
    let msg =
        json!({"error":{"message":"⚠ Individual quota reached. Your quota will reset soon."}});
    let error = response(&msg, "session/prompt", Provider::Antigravity).unwrap_err();
    let marker = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<crate::rate_limits::AntigravityQuotaBannerStop>())
        .expect("quota banner marker");
    assert!(
        marker
            .details()
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Individual quota reached"))
    );
    let converted = crate::rate_limits::provider_rate_limit_error_details(
        crate::workflows::types::HarnessKind::Antigravity,
        &error,
    )
    .expect("converted details");
    assert_eq!(
        converted.provider,
        crate::workflows::types::HarnessKind::Antigravity
    );
    let other_method = response(&msg, "session/new", Provider::Antigravity).unwrap_err();
    assert!(
        other_method
            .chain()
            .find_map(|cause| {
                cause.downcast_ref::<crate::rate_limits::AntigravityQuotaBannerStop>()
            })
            .is_none()
    );
}

#[test]
fn image_history_acp_error_scrubs_nested_payloads() {
    let msg = json!({"error":{"message":"failed","details":[
        {"type":"image","source":{"bytes":[241,242]}},{"imageBase64":"privatepayload"}
    ]}});
    let error = response(&msg, "session/prompt", Provider::OpenCode)
        .unwrap_err()
        .to_string();
    assert!(error.contains("failed"));
    assert!(!error.contains("241") && !error.contains("privatepayload"));
}

#[test]
fn image_history_retains_question_markdown_before_acp_classification() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (images, chart) = crate::tui::image_history::tests::execution(&root, "plan");
    let (mut host, _) = test_host();
    host.images = Some(images.clone());
    let mut text = format!("Which layout should we use?\n\n{chart}");
    complete_agent(
        &mut AgentMessage::default(),
        &mut host,
        &mut text.clone(),
        &mut text,
        true,
    )
    .unwrap();
    use crate::harness_adapters::acp_workflow::plan::{Reply, classify};
    let Reply::Question(q) = classify(&text) else {
        panic!("expected question")
    };
    assert!(q.question.contains("forgra:image/") && !q.question.contains("base64"));
    let id = crate::tui::image_history::reference(host.events.last().unwrap()).unwrap();
    assert!(images.resolve(id).is_ok());
    assert!(images.handoff(&text).events.is_empty());
}

#[test]
fn image_history_scrubs_nested_raw_tool_results() {
    let event = tool_event(
        "tool",
        &json!({"rawOutput":{"result":[
        {"type":"image","data":[17,42,99]}, {"imageBase64":"privatepayload"}
    ],"label":"keep"}}),
    );
    assert!(event.body().contains("keep"));
    assert!(!event.body().contains("privatepayload") && !event.body().contains("42"));
}

#[tokio::test]
async fn image_history_ignores_stale_acp_text_and_tool_boundaries() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "image_history_ignores_stale_acp_text_and_tool_boundaries",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        let text = |s| json!({"sessionUpdate":"agent_message_chunk","content":{"text":s}});
        update(&mut server, text("![start](")).await;
        for u in [
            json!({"sessionUpdate":"tool_call","toolCallId":"late"}),
            text("wrong"),
        ] {
            server
                .send(json!({"method":"session/update","params":{
                    "sessionId":"s","promptId":999,"update":u
                }}))
                .await
                .unwrap();
        }
        update(&mut server, text("plot)")).await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    assert_eq!(result.unwrap().text, "![start](plot)");
}

fn wire(stream: DuplexStream) -> Wire {
    let (read, input) = tokio::io::split(stream);
    Connection {
        claude_scope: None,
        input,
        lines: BufReader::new(read).lines(),
        process: None,
        next_id: 0,
        provider: Provider::Antigravity,
        steering: false,
        embedded: false,
        setup: Default::default(),
        deferred: Default::default(),
        defer_background: false,
        native_compaction: false,
        compaction_watcher: antigravity_compaction::Watcher::disabled(),
    }
}

pub(super) fn wires() -> (Wire, FakeServer) {
    let (a, b) = tokio::io::duplex(16384);
    (wire(a), FakeServer::new(wire(b)))
}

fn test_host() -> (TestHost, mpsc::UnboundedReceiver<(Value, ReplySender)>) {
    let (questions, rx) = mpsc::unbounded_channel();
    let host = TestHost {
        workflow: None,
        provider: Provider::Antigravity,
        ask: false,
        role_override: None,
        images: None,
        primary_status: None,
        provider_defaults: false,
        compaction: false,
        live: None,
        idle_timeout: None,
        recoveries: vec![],
        idle_warnings: vec![],
        opened: false,
        first_model: None,
        continuation: None,
        progress: Default::default(),
        progress_updates: vec![],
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
        repo_temp_root: None,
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

fn opencode_writable_turn<'a>(
    cwd: &'a Utf8Path,
    environment: &'a ProjectCommandEnvironment,
    options: &'a HarnessOptions,
) -> Turn<'a> {
    let mut turn = test_turn(cwd, environment, options);
    turn.read_only = false;
    turn
}

type ReplySender = oneshot::Sender<Value>;
type DeliveryLog = std::sync::Arc<std::sync::Mutex<Vec<(uuid::Uuid, Delivery)>>>;
struct TestHost {
    workflow: Option<crate::harness_adapters::HarnessRequest>,
    provider: Provider,
    ask: bool,
    role_override: Option<crate::workflows::types::HarnessRole>,
    images: Option<crate::tui::image_history::ImageStore>,
    primary_status: Option<Delivery>,
    provider_defaults: bool,
    compaction: bool,
    continuation: Option<String>,
    progress: crate::agent_progress::Progress,
    progress_updates: Vec<crate::agent_progress::Update>,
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
    fn steering_request(&self) -> Option<&crate::harness_adapters::HarnessRequest> {
        self.workflow.as_ref()
    }
    fn provider(&self) -> Provider {
        self.provider
    }
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        self.images.clone()
    }
    fn workflow_output(&self) -> Option<crate::workflows::types::StepArtifactFormat> {
        self.images
            .as_ref()
            .map(|_| crate::workflows::types::StepArtifactFormat::Markdown)
    }
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        if self.role_override.is_some() {
            return self.role_override;
        }
        if self.ask {
            return Some(crate::workflows::types::HarnessRole::WorkflowAsk);
        }
        None
    }

    fn provider_defaults(&self) -> bool {
        self.provider_defaults
    }

    fn is_compaction(&self) -> bool {
        self.compaction
    }

    async fn primary_response(&mut self, status: Delivery) -> Result<()> {
        self.primary_status = Some(status);
        Ok(())
    }

    async fn delivery(&mut self, id: uuid::Uuid, state: Delivery) -> Result<()> {
        if let Some(deliveries) = &self.deliveries {
            deliveries.lock().unwrap().push((id, state));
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
        self.progress_updates.push(update.clone());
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
        if e.body().starts_with("No ") && e.body().contains(" activity for ") {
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
async fn boot(server: &mut FakeServer, method: &str) {
    boot_with_images(server, method, false).await;
}
async fn boot_with_images(server: &mut FakeServer, method: &str, images: bool) {
    let init = server
        .expect_read("initialize", |msg| msg["method"] == "initialize")
        .await;
    let caps = &init["params"]["clientCapabilities"];
    assert_eq!(caps["elicitation"]["form"], json!({}));
    assert_eq!(caps["session"]["compaction"], json!({}));
    server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":images}}}})).await.unwrap();
    let new = server
        .expect_read(method, |msg| msg["method"] == method)
        .await;
    // A load can replay both output and provider events before it responds.
    if method == "session/load" {
        update(server,json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"prior history"}})).await;
    }
    server
        .send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
        .await
        .unwrap();
}
async fn update(server: &mut FakeServer, update: Value) {
    server
        .send(json!({"method":"session/update","params":{"sessionId":"s","update":update}}))
        .await
        .unwrap();
}
async fn permission(server: &mut FakeServer, id: u64) {
    server.send(json!({"id":id,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"kind":"other","title":"Inspect"},"options":[{"name":"Allow once","optionId":"ok","kind":"allow_once"}]}})).await.unwrap();
}

async fn finish(server: &mut FakeServer, prompt: &Value, usage: Value) {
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
        EffectiveApproval::LocalAuto,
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

async fn assert_resumed_session_charge(test_name: &str, saved: Option<f64>, fresh: Option<f64>) {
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
            copilot: None,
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
    let guard = AcpGuard::new(test_name, client.provider, turn.read_only, server.trace());
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let load = server
            .expect_read("session/load", |msg| msg["method"] == "session/load")
            .await;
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
            let set_mode = server
                .expect_read("session/set_mode", |msg| {
                    msg["method"] == "session/set_mode"
                })
                .await;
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
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
    test_name: &str,
    reports: impl IntoIterator<Item = Value>,
    final_usage: Value,
) -> (Outcome, TestHost) {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(test_name, client.provider, turn.read_only, server.trace());
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        for usage in reports {
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","usage":usage}),
            )
            .await;
        }
        finish(&mut server, &prompt, final_usage).await;
    };
    let (outcome, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    (outcome.unwrap(), host)
}

async fn assert_model_switch_delta(test_name: &str, report_switch_early: bool) {
    let mut reports = vec![json!({"inputTokens":40000,"outputTokens":0,"model":"gemini-4-neon"})];
    let mut usage = json!({"inputTokens":41000,"outputTokens":0});
    if report_switch_early {
        reports.push(json!({"inputTokens":40000,"outputTokens":0,"model":"gemini-4-argon"}));
    } else {
        usage["model"] = json!("gemini-4-argon");
    }
    let (result, _) = run_usage_reports(test_name, reports, usage).await;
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

fn antigravity_transcript_path(home: &Utf8Path, session_id: &str) -> Utf8PathBuf {
    home.join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(session_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl")
}

fn antigravity_home_env(home: &Utf8Path) -> ProjectCommandEnvironment {
    ProjectCommandEnvironment::for_test_vars(&[
        ("USERPROFILE", home.as_str()),
        ("HOME", home.as_str()),
    ])
}

fn antigravity_checkpoint(step_index: u64, content: &str) -> String {
    json!({
        "step_index": step_index,
        "source": "SYSTEM",
        "type": "CHECKPOINT",
        "status": "DONE",
        "content": content,
    })
    .to_string()
}

fn create_antigravity_transcript(home: &Utf8Path, session_id: &str) -> Utf8PathBuf {
    let path = antigravity_transcript_path(home, session_id);
    if let Some(parent) = path.as_std_path().parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path.as_std_path(), b"").unwrap();
    path
}

fn append_antigravity_transcript(path: &Utf8Path, line: &str) {
    use std::io::Write;
    if let Some(parent) = path.as_std_path().parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.as_std_path())
        .unwrap();
    file.write_all(line.as_bytes()).unwrap();
    file.write_all(b"\n").unwrap();
    file.flush().unwrap();
}

async fn opencode_open_reply(server: &mut FakeServer, open: &Value) {
    server.send(json!({"id":open["id"],"result":{"sessionId":"s","configOptions":[
        {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
        {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
    ]}})).await.unwrap();
}

async fn opencode_writable_boot(server: &mut FakeServer) -> Value {
    let init = server
        .expect_read("initialize", |msg| msg["method"] == "initialize")
        .await;
    server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
    let open = server
        .expect_read("session/new", |msg| msg["method"] == "session/new")
        .await;
    opencode_open_reply(server, &open).await;
    server
        .expect_read(
            "session/prompt (writable OpenCode script; a mode/configuration request selecting forgra-readonly here means the writable script was used with a read-only setup)",
            |msg| msg["method"] == "session/prompt",
        )
        .await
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

#[tokio::test(start_paused = true)]
async fn image_history_acp_wire_orders_blocks_and_synthesizes_only_ask() {
    use crate::tui::image_history::{reference, tests::execution};
    for (provider, mixed, ask) in [
        (Provider::Antigravity, true, true),
        (Provider::OpenCode, true, true),
        (Provider::Antigravity, false, true),
        (Provider::Antigravity, false, false),
    ] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (images, chart) = execution(&root, if ask { "ask" } else { "plan" });
        let encoded = chart.split_once(',').unwrap().1.trim_end_matches(')');
        let (mut client, mut server) = wires();
        client.provider = provider;
        let (mut host, _) = test_host();
        host.images = Some(images.clone());
        host.ask = ask;
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let open = provider == Provider::OpenCode;
        let turn = if open {
            opencode_writable_turn(&root, &env, &opts)
        } else {
            test_turn(&root, &env, &opts)
        };
        let script = async {
            let prompt = if open {
                opencode_writable_boot(&mut server).await
            } else {
                boot(&mut server, "session/new").await;
                server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await
            };
            let image = json!({"type":"image","data":encoded,"mimeType":"image/png",
                "uri":"https://invalid.example/ignored"});
            let chunk = |value: Value| json!({"sessionUpdate":"agent_message_chunk","messageId":"final","content":value});
            for ignored in [
                json!({"sessionUpdate":"agent_message_chunk","content":image,"promptId":9999}),
                json!({"sessionUpdate":"agent_message_chunk","content":image,
                    "_meta":{"opencode/child-session":{"id":"child"}}}),
                chunk(json!({"type":"resource","resource":image,"text":"unexpected"})),
                json!({"sessionUpdate":"user_message_chunk","content":image}),
                json!({"sessionUpdate":"tool_call_update","toolCallId":"tool","content":[image]}),
            ] {
                update(&mut server, ignored).await;
            }
            if mixed {
                update(&mut server, chunk(json!({"type":"text","text":"Before "}))).await;
            } else if ask {
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","messageId":"progress",
                        "content":{"type":"text","text":"Drawing..."}}),
                )
                .await;
            }
            update(&mut server, chunk(image)).await;
            if mixed {
                update(&mut server, chunk(json!({"type":"text","text":"after"}))).await;
            } else {
                update(
                    &mut server,
                    chunk(json!({"type":"image","mimeType":"image/png","data":"!"})),
                )
                .await;
            }
            finish(&mut server, &prompt, Value::Null).await;
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) = tokio::try_join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(20)),
            script
        )
        .unwrap();
        let events = &host.events;
        let ids: Vec<_> = events.iter().filter_map(reference).collect();
        assert!(images.resolve(ids[0]).is_ok());
        assert!(!events.iter().any(|e| e.body().contains(encoded)));
        if mixed {
            assert_eq!(result.text, "Before after");
            assert_eq!(ids.len(), 1);
            assert_eq!(images.metadata(ids.clone()).unwrap()[0].placement, 7..7);
            let at = events.iter().position(|e| reference(e).is_some()).unwrap();
            assert_eq!(events[at - 1].body(), "Before ");
            assert_eq!(events[at + 1].body(), "after");
        } else if ask {
            assert!(events.iter().any(|e| e.body() == "Drawing..."));
            assert_eq!(
                result.text,
                format!("![Image](forgra:image/{})\n\nImage unavailable", ids[0])
            );
            assert!(images.take_prepared());
        } else {
            assert!(result.text.is_empty() && !images.take_prepared());
        }
    }
}

#[tokio::test]
async fn image_history_acp_placement_uses_retained_bytes_and_preserves_redaction() {
    use crate::tui::image_history::{reference, tests::execution};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (images, chart) = execution(&root, "ask");
    let data = chart.split_once(',').unwrap().1.trim_end_matches(')');
    let mut other = STANDARD.decode(data).unwrap();
    other.push(0);
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.ask = true;
    host.images = Some(images.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "image_history_acp_placement_uses_retained_bytes_and_preserves_redaction",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        for content in [
            json!({"type":"text","text":"Bearer "}),
            json!({"type":"image","mimeType":"image/png","data":data}),
            json!({"type":"text","text":"abcdefghijk\napi-key "}),
            json!({"type":"image","mimeType":"image/png","data":data}),
            json!({"type":"text","text":format!("= sensitivevalue\n\n{chart}\n\nAfter {chart} ")}),
            json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(other)}),
            json!({"type":"text","text":"end"}),
        ] {
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","content":content}),
            )
            .await;
        }
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let text = result.unwrap().text;
    let retained: String = host.events.iter().map(TranscriptEvent::body).collect();
    assert_eq!(retained, crate::log_redaction::redact_secrets(&text));
    assert!(!retained.contains("abcdefghijk") && !retained.contains(data));
    assert!(!retained.contains("sensitivevalue"));
    let ids = host.events.iter().filter_map(reference).collect();
    let placements = images.metadata(ids).unwrap();
    assert_eq!(placements.len(), 2);
    let position = placements
        .iter()
        .find(|e| e.direct)
        .unwrap()
        .placement
        .clone();
    assert_eq!(&retained[position.start..], "end");
}

#[test]
fn image_history_acp_direct_block_measures_unfinished_markdown() -> Result<()> {
    use crate::tui::image_history::{reference, tests::execution};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "ask");
    for mut text in [format!("{chart} "), "![x](data:image/png;base64,!) ".into()] {
        let (mut host, _) = test_host();
        host.images = Some(store.clone());
        let mut message = AgentMessage::default();
        let mut pending = String::new();
        message.chunk(&mut host, &mut pending, &text, &text)?;
        let offset = message.image_offset(&store, &text, &pending, host.workflow_output());
        assert!(host.events.is_empty());
        let tail = "after\n\n";
        text.push_str(tail);
        message.chunk(&mut host, &mut pending, &text, tail)?;
        assert_eq!(host.events.iter().filter_map(reference).count(), 1);
        complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
        assert_eq!(text.get(offset..), Some(tail));
        assert_eq!(host.events.iter().filter_map(reference).count(), 1);
    }
    Ok(())
}

#[test]
fn image_history_acp_streams_plain_blocks_after_markdown_images() -> Result<()> {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = crate::tui::image_history::tests::execution(&root, "ask");
    let (mut host, _) = test_host();
    host.images = Some(store);
    let mut message = AgentMessage::default();
    let mut pending = String::new();
    let mut text = format!("{chart}\n\n");
    message.chunk(&mut host, &mut pending, &text, &text)?;
    let delta = "Next paragraph\n\nunfinished";
    text.push_str(delta);
    message.chunk(&mut host, &mut pending, &text, delta)?;
    assert_eq!(host.events.last().unwrap().body(), "Next paragraph\n\n");
    complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
    assert_eq!(host.events.last().unwrap().body(), "unfinished");
    Ok(())
}

#[test]
fn image_history_acp_late_definitions_preserve_reply_bytes() -> Result<()> {
    use crate::tui::image_history::{reference, tests::execution};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "ask");
    for (body, definition) in [
        (
            format!("[{chart}][link]\n\n"),
            "[link]: https://example.org\n\n",
        ),
        (
            format!("{chart} ![long alternative text for the second image][bad]\n\n"),
            "[bad]: data:image/png;base64,!",
        ),
    ] {
        let (mut host, _) = test_host();
        host.images = Some(store.clone());
        let mut message = AgentMessage::default();
        let mut pending = String::new();
        let mut text = body;
        message.chunk(&mut host, &mut pending, &text, &text)?;
        assert!(host.events.is_empty());
        assert!(message.deferred.iter().any(|e| reference(e).is_some()));
        text.push_str(definition);
        message.chunk(&mut host, &mut pending, &text, definition)?;
        complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
        let retained: String = host.events.iter().map(TranscriptEvent::body).collect();
        assert_eq!(retained, text);
        assert!(text.contains("forgra:image/") && !text.contains("base64"));
    }
    Ok(())
}

#[test]
fn image_history_acp_late_reference_keeps_published_inline_id() -> Result<()> {
    use crate::tui::image_history::{reference, tests::execution};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "ask");
    let (mut host, _) = test_host();
    host.images = Some(store.clone());
    let mut message = AgentMessage::default();
    let mut pending = String::new();
    let mut text = format!("![chart][x] {chart}\n\n");
    message.chunk(&mut host, &mut pending, &text, &text)?;
    assert!(host.events.is_empty());
    let first = message.deferred.iter().find_map(reference).unwrap();
    let definition = format!(
        "[x]: {}\n\n",
        chart.trim_start_matches("![chart](").trim_end_matches(')')
    );
    text.push_str(&definition);
    message.chunk(&mut host, &mut pending, &text, &definition)?;
    complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
    assert!(text.contains(&format!("![chart](forgra:image/{first})")));
    assert_eq!(
        host.events
            .iter()
            .map(TranscriptEvent::body)
            .collect::<String>(),
        text
    );
    assert_eq!(host.events.iter().filter_map(reference).count(), 2);
    Ok(())
}

#[test]
fn image_history_acp_withheld_markdown_owns_its_saved_local_receipt() -> Result<()> {
    use crate::tui::image_history::{reference, tests::session};
    let (temp, store) = session();
    let mut png = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(3, 2).write_to(&mut png, image::ImageFormat::Png)?;
    let bytes = png.into_inner();
    for (start, end) in [
        ("<forgra_plan>\n\n![saved](chart.png)\n\n", "</forgra_plan>"),
        ("![saved](chart.png) ![later][ref]\n\n", "[ref]: chart.png"),
    ] {
        let (mut host, _) = test_host();
        host.images = Some(store.clone());
        let mut message = AgentMessage::default();
        let mut pending = String::new();
        let mut text = start.to_owned();
        let file = temp.path().join("chart.png");
        std::fs::write(&file, &bytes)?;
        message.chunk(&mut host, &mut pending, &text, start)?;
        assert!(host.events.is_empty());
        let saved = message.deferred.iter().find_map(reference).unwrap();
        std::fs::remove_file(file)?;
        text.push_str(end);
        message.chunk(&mut host, &mut pending, &text, end)?;
        complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
        assert_eq!(host.events[0].body(), text);
        assert_eq!(reference(&host.events[1]), Some(saved));
        assert_eq!(store.resolve(saved)?.bytes, bytes);
    }
    Ok(())
}

#[test]
fn image_history_acp_fragmented_definitions_publish_at_block_end() -> Result<()> {
    use crate::tui::image_history::{reference, tests::execution};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "ask");
    let data = chart.split_once(',').unwrap().1.trim_end_matches(')');
    for body in [
        format!("[x]: data:image/png;base64,{data}\n\nBefore ![one][x]\n\n"),
        format!("Before ![one][x]\n\n[x]: data:image/png;base64,{data}\n\n"),
    ] {
        let (mut host, _) = test_host();
        host.images = Some(store.clone());
        let mut message = AgentMessage::default();
        let mut pending = String::new();
        let mut text = String::new();
        for part in body.as_bytes().chunks(4) {
            let delta = std::str::from_utf8(part)?;
            text.push_str(delta);
            message.chunk(&mut host, &mut pending, &text, delta)?;
        }
        let id = host.events.iter().find_map(reference).unwrap();
        assert!(store.resolve(id).is_ok());
        text.push_str("tail");
        message.chunk(&mut host, &mut pending, &text, "tail")?;
        complete_agent(&mut message, &mut host, &mut pending, &mut text, true)?;
        assert_eq!(host.events.iter().filter_map(reference).count(), 1);
        assert_eq!(
            host.events
                .iter()
                .map(TranscriptEvent::body)
                .collect::<String>(),
            text
        );
        assert!(text.contains(&format!("forgra:image/{id}")) && !text.contains(data));
        assert!(store.handoff(&text).events.is_empty());
    }
    Ok(())
}

#[test]
fn image_history_acp_late_escaped_definition_repositions_direct_block() -> Result<()> {
    use crate::tui::image_history::{DirectImages, reference, tests::execution};
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "ask");
    let (mut host, _) = test_host();
    host.images = Some(store.clone());
    let mut message = AgentMessage::default();
    let mut pending = String::new();
    let data = chart.split_once(',').unwrap().1.trim_end_matches(')');
    let mut body = format!("[x]: data&#58;image/png;base64,{data}\n\n");
    message.chunk(&mut host, &mut pending, &body, &body)?;
    let initial = message.image_offset(&store, &body, &pending, host.workflow_output());
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut other = STANDARD.decode(data)?;
    other.push(0);
    let content = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(other)});
    let event = DirectImages::default()
        .acp(&store, "OpenCode", &content, initial)
        .unwrap();
    let id = reference(&event).unwrap();
    message.direct.push((id, body.len(), initial));
    host.event(event)?;
    let tail = "Later ![chart][x]";
    body.push_str(tail);
    message.chunk(&mut host, &mut pending, &body, tail)?;
    complete_agent(&mut message, &mut host, &mut pending, &mut body, true)?;
    assert_eq!(
        host.events
            .iter()
            .map(TranscriptEvent::body)
            .collect::<String>(),
        body
    );
    assert!(body.starts_with("[x]: forgra:image/"));
    let entries = store.metadata(vec![id])?;
    let offset = entries.iter().find(|e| e.id == id).unwrap().placement.start;
    assert_eq!(body.get(offset..), Some(tail));
    Ok(())
}

#[test]
fn image_history_acp_wrapped_plan_repositions_unicode_definitions() -> Result<()> {
    use crate::tui::image_history::tests::execution;
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (store, chart) = execution(&root, "plan");
    let data = chart.split_once(',').unwrap().1.trim_end_matches(')');
    let leading = "  <forgra_plan>\n";
    let prefix = format!("🦀 Plan\n\n[x]: data&#58;image/png;base64,{data}\n\n");
    let inner = format!("{prefix}After ![chart][x] {chart}");
    let mut capture = store.markdown("plan".into(), &inner);
    let raw = format!("{leading}{inner}</forgra_plan>");
    capture.text = format!("{leading}{}</forgra_plan>", capture.text);
    let offset = capture.retained_offset(&raw, leading.len() + prefix.len(), leading.len());
    assert!(capture.text[offset..].starts_with("After ![chart]"));
    Ok(())
}
