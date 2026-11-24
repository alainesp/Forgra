use super::*;
use crate::harness_adapters::{ApprovalPolicy, HarnessLiveAnswer};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::oneshot;

type Wire = Connection<WriteHalf<DuplexStream>, ReadHalf<DuplexStream>>;
fn wire(stream: DuplexStream) -> Wire {
    let (read, input) = tokio::io::split(stream);
    Connection {
        input,
        lines: BufReader::new(read).lines(),
        process: None,
        next_id: 0,
        commands: Default::default(),
        opening_balances: Default::default(),
    }
}

type ReplySender = oneshot::Sender<Value>;
struct TestHost {
    idle_timeout: Option<Duration>,
    opened: bool,
    snapshots: Vec<Vec<RequestUsageRecord>>,
    usage_receipts: Option<mpsc::UnboundedSender<oneshot::Sender<()>>>,
    events: Vec<TranscriptEvent>,
    questions: mpsc::UnboundedSender<(Value, ReplySender)>,
}
impl Host for TestHost {
    fn idle_timeout(&self) -> Option<Duration> {
        self.idle_timeout
    }
    fn recover_idle(&mut self, prior: u32) -> Result<String> {
        ensure!(prior == 0, "test idle stall");
        Ok("continue".into())
    }
    fn session(&mut self, _: &Session) -> Result<()> {
        self.opened = true;
        Ok(())
    }
    async fn usage(&mut self, _: StepUsageMetrics, records: &[RequestUsageRecord]) -> Result<()> {
        if let Some(receipts) = &self.usage_receipts {
            let (saved, receipt) = oneshot::channel();
            receipts.send(saved).unwrap();
            receipt.await?;
        }
        self.snapshots.push(records.to_vec());
        Ok(())
    }
    fn event(&mut self, e: TranscriptEvent) -> Result<()> {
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
    let init = server.read().await.unwrap();
    assert_eq!(init["method"], "initialize");
    server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
    let new = server.read().await.unwrap();
    assert_eq!(new["method"], method);
    // A load can replay both output and provider events before it responds.
    if method == "session/load" {
        update(server,json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"prior history"}})).await;
    }
    server
        .send(json!({"id":new["id"],"result":{"sessionId":"s"}}))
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

#[tokio::test]
async fn steered_prompt_outlives_original_rpc_and_dialogs_remain_correlated() {
    let (a, b) = tokio::io::duplex(16384);
    let mut client = wire(a);
    let mut server = wire(b);
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    write_json(
        &path,
        &Session {
            last_session_usd: None,
            session_id: "s".into(),
            cwd: root.clone(),
            commands: Value::Null,
            images: None,
            config: Value::Null,
        },
    )
    .unwrap();
    let (steer, rx) = mpsc::unbounded_channel();
    let (qtx, mut qrx) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        snapshots: vec![],
        usage_receipts: None,
        events: vec![],
        questions: qtx,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: true,
        plan: false,
        prompt: "start",
        images: &[],
        session_file: Some(&path),
        resume: true,
        cancellation: CancellationToken::new(),
        steer: Some(rx),
    };
    let script = async {
        boot(&mut server, "session/load").await;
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
        steer.send("steer me".into()).unwrap();
        update(&mut server,json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed","content":[{"type":"diff","path":"result","oldText":"old","newText":"new"}]})).await;
        first.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 101);
        let (id, second) = qrx.recv().await.unwrap();
        assert_eq!(id, 102);
        second.send(json!({"choice":2})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 102);
        let steering = server.read().await.unwrap();
        let live = json!({"sessionUpdate":"usage_update","promptId":steering["id"],"usage":{"inputTokens":8,"outputTokens":3,"model":"Claude Sonnet 4.6 (Thinking)"}});
        update(&mut server, live.clone()).await;
        update(&mut server, live).await;
        assert_eq!(steering["params"]["prompt"][0]["text"], "steer me");
        server
            .send(json!({"id":original["id"],"result":{"stopReason":"end_turn"}}))
            .await
            .unwrap();

        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}}),
        )
        .await;
        steer.send("last steer".into()).unwrap();
        let late = server.read().await.unwrap();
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
    assert_eq!(result.text, "done");
    assert_eq!(result.usage.tool_calls, 2);
    assert_eq!(result.usage.tokens_read, 8);
    assert_eq!(result.request_usage.len(), 2);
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
    assert!(host.events.iter().any(|e| e.body().contains("+new")));
}

#[tokio::test]
async fn cancel_with_pending_permission_discards_its_reply() {
    let (a, b) = tokio::io::duplex(8192);
    let mut c = wire(a);
    let mut s = wire(b);
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let (q, mut questions) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        snapshots: vec![],
        usage_receipts: None,
        events: vec![],
        questions: q,
    };
    let token = CancellationToken::new();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: false,
        plan: false,
        prompt: "start",
        images: &[],
        session_file: None,
        resume: false,
        cancellation: token.clone(),
        steer: None,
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
    assert_eq!(
        report.reported_turn_usd.as_ref().unwrap().as_f64(),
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
        let (a, b) = tokio::io::duplex(8192);
        let mut client = wire(a);
        let mut server = wire(b);
        let path = if resume {
            root.join("acp.json")
        } else {
            root.clone()
        };
        if resume {
            write_json(
                &path,
                &Session {
                    last_session_usd: None,
                    session_id: "missing".into(),
                    cwd: root.clone(),
                    config: Value::Null,
                    commands: Value::Null,
                    images: None,
                },
            )
            .unwrap();
        }
        let (questions, _rx) = mpsc::unbounded_channel();
        let mut host = TestHost {
            idle_timeout: None,
            opened: false,
            snapshots: vec![],
            usage_receipts: None,
            events: vec![],
            questions,
        };
        let turn = Turn {
            cwd: &root,
            environment: &env,
            options: &opts,
            read_only: true,
            plan: false,
            prompt: "saved prompt",
            images: &[],
            session_file: Some(&path),
            resume,
            cancellation: CancellationToken::new(),
            steer: None,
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

#[tokio::test]
async fn acp_question_actions_and_combined_schema_validation() {
    let dialog = plan_question_dialog(|schema| schema["minProperties"] = json!(1));
    for (actions, expected) in [
        (
            vec!["Skip", "Other"],
            json!({"action":"accept","content":{"q1_other":"custom"}}),
        ),
        (vec!["Cancel form"], json!({"action":"cancel"})),
        (vec!["Decline"], json!({"action":"decline"})),
    ] {
        let mut actions = actions.into_iter().enumerate();
        let result = dialog
            .interact(|q| {
                let (attempt, action) = actions.next().expect("unexpected follow-up dialog");
                assert_eq!(q.question.contains("Form validation failed"), attempt > 0);
                let selected_index = q.options.iter().position(|o| o.label == action).unwrap();
                std::future::ready(Ok(HarnessLiveAnswer {
                    selected_index,
                    answer: Value::Null,
                    notes: Some("custom".into()),
                }))
            })
            .await
            .unwrap();
        assert!(actions.next().is_none());
        assert!(matches!(result, DialogAnswer::Reply(v) if v == expected));
    }
}

#[tokio::test]
async fn acp_question_pair_requiring_both_values_uses_the_field_and_review_flow() {
    let dialog = plan_question_dialog(|schema| schema["minProperties"] = json!(2));
    let mut actions = ["(q1,", "(q1_other,", "Submit"].into_iter();
    let result = dialog
        .interact(|q| {
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpForm
            );
            let expected = actions.next().expect("unexpected follow-up dialog");
            if expected == "Submit" {
                assert_eq!(q.options[0].label, expected);
            } else {
                assert!(q.question.contains(expected));
            }
            std::future::ready(Ok(HarnessLiveAnswer {
                selected_index: 0,
                notes: Some("details".into()),
                answer: Value::Null,
            }))
        })
        .await
        .unwrap();
    assert!(actions.next().is_none());
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"q1":"1","q1_other":"details"}})));
}

#[tokio::test]
async fn acp_question_batch_reopens_only_the_invalid_answer() {
    let dialog = plan_question_dialog(|schema| {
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
async fn acp_unrelated_field_keeps_whole_form_in_field_and_review_flow() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["project"] = json!({"type":"string"});
    });
    let mut actions = vec![];
    let result = dialog
        .interact(|q| {
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpForm
            );
            let action = if q.question.contains("(project,") {
                "Enter value"
            } else if q.options.iter().any(|o| o.label == "Skip") {
                "Skip"
            } else {
                "Submit"
            };
            actions.push(action);
            std::future::ready(Ok(HarnessLiveAnswer {
                selected_index: q.options.iter().position(|o| o.label == action).unwrap(),
                notes: Some("Forgra".into()),
                answer: Value::Null,
            }))
        })
        .await
        .unwrap();
    assert_eq!(actions.len(), 4);
    assert_eq!(actions.last(), Some(&"Submit"));
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"project":"Forgra"}}))
    );
}

#[tokio::test]
async fn acp_question_batch_skips_optional_pairs_in_numbered_order() {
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
            let selected_index = q.options.iter().position(|o| o.label == "Skip").unwrap();
            std::future::ready(Ok(HarnessLiveAnswer {
                selected_index,
                notes: None,
                answer: Value::Null,
            }))
        })
        .await
        .unwrap();
    assert_eq!(count, 10);
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{}}))
    );
}

#[tokio::test]
async fn form_preserves_ids_choice_values_types_and_optional_omissions() {
    let d=AcpDialog::new(&json!({"id":4,"method":"elicitation/create","params":{"sessionId":"s","message":"Configure","requestedSchema":{"type":"object","properties":{"enabled":{"type":"boolean"},"mode":{"type":"string","oneOf":[{"const":"a","title":"Choice A"}]},"optional":{"type":"string"}},"required":["enabled","mode"]}}}),&HarnessOptions::default(),false,Utf8Path::new(".")).unwrap().unwrap();
    let result = d
        .interact(|q| async move {
            let selection = q
                .options
                .iter()
                .position(|o| o.label == "Skip")
                .unwrap_or(0);
            Ok(HarnessLiveAnswer {
                selected_index: selection,
                notes: None,
                answer: Value::Null,
            })
        })
        .await
        .unwrap();
    assert!(
        matches!(result,DialogAnswer::Reply(v) if v==json!({"action":"accept","content":{"enabled":true,"mode":"a"}}))
    );
}

#[tokio::test]
async fn acp_idle_recovers_once_after_user_answer_then_reports_stall() {
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let idle = Duration::from_millis(80);
    let mut host = TestHost {
        idle_timeout: Some(idle),
        opened: false,
        snapshots: vec![],
        usage_receipts: None,
        events: vec![],
        questions: tx,
    };
    let turn = Turn {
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
        permission(&mut server, 82).await;
        let (_, answer) = rx.recv().await.unwrap();
        assert!(tokio::time::timeout(idle * 2, server.read()).await.is_err());
        answer.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 82);
        assert_eq!(
            server.read().await.unwrap()["params"]["prompt"][0]["text"],
            "continue"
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
}

#[tokio::test]
async fn idle_recovery_rpc_error_fails_turn_instead_of_declined_steer() {
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: Some(Duration::from_millis(40)),
        opened: false,
        snapshots: vec![],
        usage_receipts: None,
        events: vec![],
        questions: tx,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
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
    for (has_neon, has_high, explicit_model, explicit_effort, resume, selections, error) in [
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
    ] {
        let (a, b) = tokio::io::duplex(8192);
        let (mut client, mut server) = (wire(a), wire(b));
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("acp.json");
        if resume {
            write_json(
                &path,
                &Session {
                    last_session_usd: None,
                    session_id: "s".into(),
                    cwd: root.clone(),
                    commands: Value::Null,
                    config: json!([model(true), effort(true)]),
                    images: None,
                },
            )
            .unwrap();
        }
        let mut host = TestHost {
            idle_timeout: None,
            opened: false,
            snapshots: vec![],
            usage_receipts: None,
            events: vec![],
            questions: mpsc::unbounded_channel().0,
        };
        let opts = HarnessOptions {
            model: explicit_model.map(str::to_owned),
            effort: explicit_effort.map(str::to_owned),
            ..Default::default()
        };
        let env = ProjectCommandEnvironment::default();
        let turn = Turn {
            cwd: &root,
            environment: &env,
            options: &opts,
            read_only: true,
            plan: false,
            prompt: "hello",
            images: &[],
            session_file: Some(&path),
            resume,
            cancellation: CancellationToken::new(),
            steer: None,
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
                .send(json!({"id":open["id"], "result":{"sessionId":"s","configOptions":config}}))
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
async fn antigravity_open_sets_advertised_model_then_effort_and_custom_non_plan_mode() {
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        snapshots: vec![],
        usage_receipts: None,
        events: vec![],
        questions: tx,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("Gemini 4 Neon".into()),
        effort: Some("XHigh".into()),
        ..Default::default()
    };
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: false,
        plan: false,
        prompt: "hello",
        images: &[],
        session_file: None,
        resume: false,
        cancellation: CancellationToken::new(),
        steer: None,
    };
    let config_options = json!([
        {
            "id": "model",
            "category": "model",
            "currentValue": "gemini-flash",
            "options": [
                {"group": "gemini", "name": "Gemini", "options": [
                    {"value": "gemini-flash", "name": "Gemini Flash"},
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"}
                ]}
            ]
        },
        {
            "id": "mode",
            "category": "mode",
            "currentValue": "plan",
            "options": [
                {"value": "code", "name": "Code"},
                {"value": "plan", "name": "Plan"}
            ]
        }
    ]);
    let session = Session {
        last_session_usd: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: config_options.clone(),
        commands: json!([{"name": "/compact", "description": "Compact context"}]),
        images: Some(true),
    };
    assert_eq!(
        session.select_option_entries("model").unwrap(),
        vec![
            ("Gemini Flash".into(), "gemini-flash".into()),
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
        assert_eq!(mode["params"]["value"], "code");
        server
            .send(json!({"id":mode["id"], "result":{}}))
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
        Some("Gemini Flash")
    );
    assert_eq!(host.snapshots.last(), Some(&outcome.request_usage));
}

#[test]
fn antigravity_combined_acp_choices_resolve_to_the_advertised_variant() {
    let session = Session {
        last_session_usd: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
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

#[tokio::test]
async fn form_review_validation_failure_returns_to_edit_instead_of_aborting() {
    let dialog = AcpDialog::new(
        &json!({
            "id": 9,
            "method": "elicitation/create",
            "params": {
                "sessionId": "s",
                "message": "Pick at least one",
                "requestedSchema": {
                    "type": "object",
                    "minProperties": 1,
                    "properties": {
                        "note": {"type": "string"}
                    }
                }
            }
        }),
        &HarnessOptions::default(),
        false,
        Utf8Path::new("."),
    )
    .unwrap()
    .unwrap();
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                match n {
                    // First pass: skip optional field, then try to submit empty object (fails minProperties).
                    0 => Ok(HarnessLiveAnswer {
                        selected_index: q.options.iter().position(|o| o.label == "Skip").unwrap(),
                        notes: None,
                        answer: Value::Null,
                    }),
                    1 => Ok(HarnessLiveAnswer {
                        selected_index: 0,
                        notes: None,
                        answer: Value::Null,
                    }),
                    // Second pass: prompt mentions validation failure; provide value and submit.
                    2 => {
                        assert!(
                            q.question.contains("Form validation failed"),
                            "{}",
                            q.question
                        );
                        Ok(HarnessLiveAnswer {
                            selected_index: 0,
                            notes: Some("provided".into()),
                            answer: Value::Null,
                        })
                    }
                    _ => Ok(HarnessLiveAnswer {
                        selected_index: 0,
                        notes: None,
                        answer: Value::Null,
                    }),
                }
            }
        })
        .await
        .unwrap();
    assert!(matches!(
        result,
        DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"note":"provided"}})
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
                    "rawInput": {"AbsolutePath": file.as_str()},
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
        let (a, b) = tokio::io::duplex(8192);
        let (mut client, mut server) = (wire(a), wire(b));
        let (questions, mut dialogs) = mpsc::unbounded_channel();
        let (steer, steering) = mpsc::unbounded_channel();
        let token = CancellationToken::new();
        let mut host = TestHost {
            idle_timeout: None,
            opened: false,
            events: vec![],
            snapshots: vec![],
            usage_receipts: None,
            questions,
        };
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            cwd: &root,
            environment: &env,
            options: &opts,
            read_only: true,
            plan: false,
            prompt: "primary",
            images: &[],
            resume: false,
            session_file: Some(&path),
            cancellation: token.clone(),
            steer: Some(steering),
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
            server.send(json!({"id":new["id"],"result":{"sessionId":"s","configOptions":config("orch")}})).await.unwrap();
            let primary = server.read().await.unwrap();
            let balance =
                json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.20}});
            update(&mut server, balance.clone()).await;
            update(
                &mut server,
                json!({"sessionUpdate":"config_option_update","configOptions":config("gemini")}),
            )
            .await;
            permission(&mut server, 101).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(
                read_json::<Session>(&path).unwrap().last_session_usd,
                Some(0.20)
            );
            steer.send("steer".into()).unwrap();
            answer.send(json!({})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 101);
            let added = server.read().await.unwrap();
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
            update(&mut server, balance).await;
            if cancel {
                token.cancel();
                assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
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
        let records = host.snapshots.last().unwrap();
        assert_eq!(records[0].model.as_deref(), Some("Orchestrator"));
        assert_eq!(records[0].input_tokens, 10_000);
        assert_eq!(
            records[0]
                .reported_turn_usd
                .as_ref()
                .and_then(|n| n.as_f64()),
            cancel.then_some(0.20)
        );
        assert_eq!(
            read_json::<Session>(&path).unwrap().last_session_usd,
            cancel.then_some(0.20)
        );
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
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (questions, _) = mpsc::unbounded_channel();
    let (receipts, mut pending) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        events: vec![],
        snapshots: vec![],
        usage_receipts: Some(receipts),
        questions,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: true,
        plan: false,
        prompt: "cost",
        images: &[],
        resume: false,
        session_file: Some(&path),
        cancellation: CancellationToken::new(),
        steer: None,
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
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert_eq!(result.unwrap().request_usage, host.snapshots[0]);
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
        ("USD", vec![0.32, 0.32], None, Some(0.32)),
        ("USD", vec![0.10, 0.13], None, Some(0.13)),
        ("credits", vec![99.0], None, None),
        ("USD", vec![1.50], None, Some(1.50)),
        ("USD", vec![1.70], Some(0.20), Some(1.70)),
    ] {
        let (a, b) = tokio::io::duplex(8192);
        let (mut client, mut server) = (wire(a), wire(b));
        let (questions, _rx) = mpsc::unbounded_channel();
        let mut host = TestHost {
            idle_timeout: None,
            opened: false,
            events: vec![],
            snapshots: vec![],
            usage_receipts: None,
            questions,
        };
        let turn = Turn {
            cwd: &root,
            environment: &env,
            options: &opts,
            read_only: true,
            plan: false,
            prompt: "cost",
            images: &[],
            session_file: Some(&path),
            resume,
            cancellation: CancellationToken::new(),
            steer: None,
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
async fn acp_session_load_replay_balance_does_not_override_saved_checkpoint() {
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
            session_id: "s".into(),
            cwd: root.clone(),
            images: Some(false),
            commands: Value::Null,
            config: json!([]),
            last_session_usd: saved,
        },
    )
    .unwrap();
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (questions, _rx) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        events: vec![],
        snapshots: vec![],
        usage_receipts: None,
        questions,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: true,
        plan: false,
        prompt: "resumed",
        images: &[],
        session_file: Some(&path),
        resume: true,
        cancellation: CancellationToken::new(),
        steer: None,
    };
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let load = server.read().await.unwrap();
        assert_eq!(load["method"], "session/load");
        // Replay an older historical balance before completing session/load.
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":0.10}}),
        )
        .await;
        let config = if fresh.is_some() {
            json!({"modes": {"currentModeId":"plan","availableModes":[{"id":"plan"},{"id":"default"}]}})
        } else {
            json!({"configOptions":[]})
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
                json!({"sessionUpdate":"usage_update","cost":{"currency":"USD","amount":balance}}),
            )
            .await;
            server
                .send(json!({"id":set_mode["id"],"result":{}}))
                .await
                .unwrap();
        }
        let prompt = server.read().await.unwrap();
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
    assert_eq!(
        read_json::<Session>(&path).unwrap().last_session_usd,
        Some(0.30)
    );
}

#[tokio::test]
async fn acp_untagged_balance_during_steering_does_not_cover_later_steer_tokens() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (questions, mut dialogs) = mpsc::unbounded_channel();
    let (steer, steering) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        events: vec![],
        snapshots: vec![],
        usage_receipts: None,
        questions,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: true,
        plan: false,
        prompt: "primary",
        images: &[],
        resume: false,
        session_file: Some(&path),
        cancellation: CancellationToken::new(),
        steer: Some(steering),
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
async fn acp_cumulative_model_switch_preserves_earlier_tokens_and_splits_delta() {
    assert_model_switch_delta(false).await;
}

#[tokio::test]
async fn acp_model_switch_at_zero_delta_applies_to_next_unlabeled_usage() {
    assert_model_switch_delta(true).await;
}

async fn assert_model_switch_delta(report_switch_early: bool) {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("session.json");
    let (a, b) = tokio::io::duplex(8192);
    let (mut client, mut server) = (wire(a), wire(b));
    let (questions, _rx) = mpsc::unbounded_channel();
    let mut host = TestHost {
        idle_timeout: None,
        opened: false,
        events: vec![],
        snapshots: vec![],
        usage_receipts: None,
        questions,
    };
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        cwd: &root,
        environment: &env,
        options: &opts,
        read_only: true,
        plan: false,
        prompt: "switch",
        images: &[],
        resume: false,
        session_file: Some(&path),
        cancellation: CancellationToken::new(),
        steer: None,
    };
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","usage":{"inputTokens":40000,"outputTokens":0,"model":"gemini-4-neon"}}),
        )
        .await;
        let mut usage = json!({"inputTokens":41000,"outputTokens":0});
        if report_switch_early {
            update(&mut server, json!({"sessionUpdate":"usage_update","usage":{"inputTokens":40000,"outputTokens":0,"model":"gemini-4-argon"}})).await;
        } else {
            usage["model"] = json!("gemini-4-argon");
        }
        server
            .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn","usage":usage}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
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
