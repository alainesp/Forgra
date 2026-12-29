use super::*;
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) fn structural_summary(msg: &Value) -> String {
    fn id_text(id: &Value) -> String {
        match id {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => "?".into(),
        }
    }
    if let Some(method) = msg.get("method").and_then(Value::as_str) {
        let id = msg
            .get("id")
            .map(|id| format!(" id={}", id_text(id)))
            .unwrap_or_default();
        let update = msg
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str);
        return match (msg.get("id"), update) {
            (Some(_), Some(update)) => format!("request method={method}{id} update={update}"),
            (Some(_), None) => format!("request method={method}{id}"),
            (None, Some(update)) => format!("notification method={method} update={update}"),
            (None, None) => format!("notification method={method}"),
        };
    }
    if let Some(id) = msg.get("id") {
        if msg.get("error").is_some() {
            return format!("response id={} error", id_text(id));
        }
        if msg.get("result").is_some() {
            return format!("response id={} result", id_text(id));
        }
        return format!("response id={}", id_text(id));
    }
    "message unknown".into()
}

#[derive(Debug)]
struct TraceState {
    phase: String,
    expectation: Option<String>,
    last_client_request: Option<String>,
    last_server_message: Option<String>,
}

impl Default for TraceState {
    fn default() -> Self {
        Self {
            phase: "starting".into(),
            expectation: None,
            last_client_request: None,
            last_server_message: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ProtocolTrace {
    state: Arc<Mutex<TraceState>>,
}

impl ProtocolTrace {
    fn set_waiting(&self, description: &str) {
        let mut state = self.state.lock().unwrap();
        state.expectation = Some(description.into());
        state.phase = format!("waiting for {description}");
    }
    fn record_client(&self, msg: &Value) {
        let mut state = self.state.lock().unwrap();
        state.last_client_request = Some(structural_summary(msg));
        state.expectation = None;
        state.phase = "request received; awaiting server reply".into();
    }
    fn record_server(&self, msg: &Value) {
        let mut state = self.state.lock().unwrap();
        state.last_server_message = Some(structural_summary(msg));
    }
    fn snapshot(&self) -> TraceState {
        let state = self.state.lock().unwrap();
        TraceState {
            phase: state.phase.clone(),
            expectation: state.expectation.clone(),
            last_client_request: state.last_client_request.clone(),
            last_server_message: state.last_server_message.clone(),
        }
    }
}

pub(crate) struct FakeServer {
    wire: Wire,
    trace: ProtocolTrace,
}

impl FakeServer {
    pub(crate) fn new(wire: Wire) -> Self {
        Self {
            wire,
            trace: ProtocolTrace::default(),
        }
    }
    pub(crate) fn trace(&self) -> ProtocolTrace {
        self.trace.clone()
    }
    pub(crate) async fn read(&mut self) -> Result<Value> {
        let msg = self.wire.read().await?;
        self.trace.record_client(&msg);
        Ok(msg)
    }
    pub(crate) async fn send(&mut self, msg: Value) -> Result<()> {
        self.trace.record_server(&msg);
        self.wire.send(msg).await
    }
    pub(crate) async fn expect_read(
        &mut self,
        description: &str,
        predicate: impl FnOnce(&Value) -> bool,
    ) -> Value {
        self.trace.set_waiting(description);
        let msg = match self.read().await {
            Ok(msg) => msg,
            Err(error) => panic!("expected {description}: got EOF ({error})"),
        };
        if predicate(&msg) {
            msg
        } else {
            panic!("expected {description}: got {}", structural_summary(&msg))
        }
    }
}

#[derive(Debug)]
pub(crate) struct AcpTimeoutReport {
    test_name: String,
    provider: String,
    read_only: bool,
    timeout: Duration,
    client_completed: bool,
    script_completed: bool,
    phase: String,
    expectation: Option<String>,
    last_client_request: Option<String>,
    last_server_message: Option<String>,
}

impl fmt::Display for AcpTimeoutReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ACP exchange timed out after {:?} (test={}, provider={}, read_only: {}); \
             client={}, script={}; phase={}; expectation={}; \
             last_client_request={}; last_server_message={}",
            self.timeout,
            self.test_name,
            self.provider,
            self.read_only,
            if self.client_completed {
                "completed"
            } else {
                "pending"
            },
            if self.script_completed {
                "completed"
            } else {
                "pending"
            },
            self.phase,
            self.expectation.as_deref().unwrap_or("<none>"),
            self.last_client_request.as_deref().unwrap_or("<none>"),
            self.last_server_message.as_deref().unwrap_or("<none>"),
        )
    }
}

pub(crate) struct AcpGuard {
    test_name: String,
    provider: Provider,
    read_only: bool,
    trace: ProtocolTrace,
    timeout: Duration,
}

impl AcpGuard {
    pub(crate) fn new(
        test_name: &str,
        provider: Provider,
        read_only: bool,
        trace: ProtocolTrace,
    ) -> Self {
        Self::with_timeout(
            test_name,
            provider,
            read_only,
            trace,
            Duration::from_secs(5),
        )
    }
    pub(crate) fn with_timeout(
        test_name: &str,
        provider: Provider,
        read_only: bool,
        trace: ProtocolTrace,
        timeout: Duration,
    ) -> Self {
        Self {
            test_name: test_name.into(),
            provider,
            read_only,
            trace,
            timeout,
        }
    }
    pub(crate) async fn run<C, S>(&self, client: C, script: S) -> (C::Output, S::Output)
    where
        C: Future + Sized,
        S: Future + Sized,
    {
        match self.try_run(client, script).await {
            Ok(outputs) => outputs,
            Err(report) => panic!("{report}"),
        }
    }
    pub(crate) async fn try_run<C, S>(
        &self,
        client: C,
        script: S,
    ) -> Result<(C::Output, S::Output), Box<AcpTimeoutReport>>
    where
        C: Future + Sized,
        S: Future + Sized,
    {
        let client_done = Arc::new(AtomicBool::new(false));
        let script_done = Arc::new(AtomicBool::new(false));
        let client_flag = client_done.clone();
        let script_flag = script_done.clone();
        let client_wrapped = async move {
            let output = client.await;
            client_flag.store(true, Ordering::SeqCst);
            output
        };
        let script_wrapped = async move {
            let output = script.await;
            script_flag.store(true, Ordering::SeqCst);
            output
        };
        match tokio::time::timeout(self.timeout, async move {
            tokio::join!(client_wrapped, script_wrapped)
        })
        .await
        {
            Ok(outputs) => Ok(outputs),
            Err(_) => {
                let snapshot = self.trace.snapshot();
                Err(Box::new(AcpTimeoutReport {
                    test_name: self.test_name.clone(),
                    provider: self.provider.display_name().into(),
                    read_only: self.read_only,
                    timeout: self.timeout,
                    client_completed: client_done.load(Ordering::SeqCst),
                    script_completed: script_done.load(Ordering::SeqCst),
                    phase: snapshot.phase,
                    expectation: snapshot.expectation,
                    last_client_request: snapshot.last_client_request,
                    last_server_message: snapshot.last_server_message,
                }))
            }
        }
    }
}

#[test]
fn structural_summary_omits_payloads() {
    let sentinel = "SENTINEL_SECRET_PAYLOAD";
    let request = json!({"id":7,"method":"session/prompt","params":{
        "sessionId":"s","prompt":[{"type":"text","text":sentinel}]
    }});
    let summary = structural_summary(&request);
    assert!(
        summary.contains("session/prompt") && summary.contains("id=7"),
        "{summary}"
    );
    assert!(!summary.contains(sentinel));

    let error = json!({"id":7,"error":{"code":-32000,"message":sentinel}});
    let summary = structural_summary(&error);
    assert_eq!(summary, "response id=7 error");
    assert!(!summary.contains(sentinel));

    let result = json!({"id":8,"result":{"content":{"text":sentinel}}});
    let summary = structural_summary(&result);
    assert_eq!(summary, "response id=8 result");
    assert!(!summary.contains(sentinel));

    let update = json!({"method":"session/update","params":{"sessionId":"s","update":{
        "sessionUpdate":"agent_message_chunk","content":{"text":sentinel}
    }}});
    let summary = structural_summary(&update);
    assert!(summary.contains("agent_message_chunk"), "{summary}");
    assert!(!summary.contains(sentinel));
}

#[tokio::test(start_paused = true)]
async fn stalled_exchange_times_out_via_guard_report() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = opencode_writable_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "stalled_exchange_times_out_via_guard_report",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async move {
        let _init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        std::future::pending::<()>().await
    };
    let outcome = guard
        .try_run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let report = match outcome {
        Ok(_) => panic!("stalled exchange must not complete"),
        Err(report) => report,
    };
    let text = report.to_string();
    assert!(
        text.contains("test=stalled_exchange_times_out_via_guard_report"),
        "{text}"
    );
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("read_only: false"), "{text}");
    assert!(text.contains("client=pending"), "{text}");
    assert!(text.contains("script=pending"), "{text}");
    assert!(
        text.contains("request received; awaiting server reply"),
        "{text}"
    );
    assert!(
        text.contains("last_client_request=request method=initialize"),
        "{text}"
    );
}

#[tokio::test]
async fn writable_script_rejects_mode_setup_immediately() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let script = tokio::spawn(async move {
        opencode_writable_boot(&mut server).await;
    });
    client
        .send(json!({"id":1,"method":"initialize","params":{}}))
        .await
        .unwrap();
    let init_reply = client.read().await.unwrap();
    assert_eq!(init_reply["id"], 1);
    client
        .send(json!({"id":2,"method":"session/new","params":{}}))
        .await
        .unwrap();
    let open_reply = client.read().await.unwrap();
    assert_eq!(open_reply["id"], 2);
    client
        .send(json!({"id":3,"method":"session/set_mode","params":{"sessionId":"s","modeId":"forgra-readonly"}}))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), script)
        .await
        .expect("writable script must fail promptly, not stall");
    let payload = result.unwrap_err().into_panic();
    let message = if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else {
        String::new()
    };
    assert!(message.contains("expected session/prompt"), "{message}");
    assert!(
        message.contains("got request method=session/set_mode"),
        "{message}"
    );
    assert!(message.contains("writable"), "{message}");
    assert!(message.contains("read-only"), "{message}");
}
