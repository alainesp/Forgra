use super::*;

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
            copilot: None,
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
    check_native_steering(Provider::OpenCode).await;
}

async fn check_native_steering(provider: Provider) {
    let (mut client, mut server) = wires();
    client.provider = provider;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let (steer, rx) = mpsc::unbounded_channel();
    let (mut host, _qrx) = test_host();
    host.provider = provider;
    if provider == Provider::Copilot {
        crate::git::run_git_at(&root, ["init", "-q"]).unwrap();
    }
    let deliveries: DeliveryLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    host.deliveries = Some(deliveries.clone());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("opencode/deepseek-v4.1-flash-free".into()),
        ..Default::default()
    };
    let mut turn = opencode_writable_turn(&root, &env, &opts);
    turn.steer = Some(rx);
    let script = async {
        let init = server.read().await.unwrap();
        assert_eq!(init["method"], "initialize");
        if provider == Provider::Copilot {
            server.send(json!({"id":init["id"],"result":{
                "agentInfo":{"name":"Copilot","version":"1.0.129"},"protocolVersion":1,
                "agentCapabilities":{"loadSession":true},
                "_meta":{"steering":{"supported":true},"github.com/copilot":{"approveReadOnlyShellCommands":false}}
            }})).await.unwrap();
            let new = server.read().await.unwrap();
            assert_eq!(new["method"], "session/new");
            let mode = "https://agentclientprotocol.com/protocol/session-modes#agent";
            let config = json!({"sessionId":"s","configOptions":[
                {"id":"mode","currentValue":mode},{"id":"allow_all","currentValue":"off"},
                {"id":"model","category":"model","currentValue":opts.model,"options":[{"value":opts.model,"name":"Model"}]}
            ]});
            server
                .send(json!({"id":new["id"],"result":config}))
                .await
                .unwrap();
            let set = server.read().await.unwrap();
            assert_eq!(set["method"], "session/set_config_option");
            server
                .send(json!({"id":set["id"],"result":config}))
                .await
                .unwrap();
        } else {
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
        }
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
    if provider == Provider::OpenCode {
        assert!(host.events.iter().any(|event| {
            event
                .body()
                .contains("Warning: OpenCode uses its configured primary agent")
        }));
    }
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
    let mut turn = opencode_writable_turn(Utf8Path::new("."), &env, &opts);
    turn.steer = Some(rx);
    let script = async {
        let prompt = opencode_writable_boot(&mut server).await;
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

#[tokio::test(start_paused = true)]
async fn workflow_steering_acp_capabilities_pauses_and_receipts() {
    use crate::workflow_steering::{Original, fixture, test_request};
    use crate::workflows::types::{HarnessKind, PngAttachment};
    for (kind, supported) in [
        (HarnessKind::OpenCode, true),
        (HarnessKind::OpenCode, false),
        (HarnessKind::Copilot, true),
    ] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        if kind == HarnessKind::OpenCode {
            client.provider = Provider::OpenCode;
        } else {
            client.provider = Provider::Copilot;
            crate::git::run_git_at(&root, ["init", "-q"]).unwrap();
        }
        let (mut host, mut dialogs) = test_host();
        let mut request = test_request(&root, kind);
        let (mut active, _events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
        host.workflow = Some(request);
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions {
            model: (kind == HarnessKind::Copilot)
                .then(|| "opencode/deepseek-v4.1-flash-free".to_owned()),
            ..Default::default()
        };
        let copilot_model = opts.model.clone().unwrap_or_default();
        let turn = Turn {
            read_only: false,
            ..test_turn(&root, &env, &opts)
        };
        let start = tokio::time::Instant::now();
        let script = async {
            if kind == HarnessKind::Copilot {
                let init = server.read().await.unwrap();
                server.send(json!({"id":init["id"],"result":{
                    "agentInfo":{"name":"Copilot","version":"1.0.129"},"protocolVersion":1,
                    "agentCapabilities":{"loadSession":true},
                    "_meta":{"steering":{"supported":true},"github.com/copilot":{"approveReadOnlyShellCommands":false}}
                }})).await.unwrap();
                let new = server.read().await.unwrap();
                assert_eq!(new["method"], "session/new");
                let mode = "https://agentclientprotocol.com/protocol/session-modes#agent";
                let config = json!({"sessionId":"s","configOptions":[
                    {"id":"mode","currentValue":mode},{"id":"allow_all","currentValue":"off"},
                    {"id":"model","category":"model","currentValue":copilot_model,"options":[{"value":copilot_model,"name":"Model"}]}
                ]});
                server
                    .send(json!({"id":new["id"],"result":config}))
                    .await
                    .unwrap();
                let set = server.read().await.unwrap();
                assert_eq!(set["method"], "session/set_config_option");
                server
                    .send(json!({"id":set["id"],"result":config}))
                    .await
                    .unwrap();
            } else {
                let init = server.read().await.unwrap();
                server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true}},"_meta":{"steering":{"supported":supported}}}})).await.unwrap();
                let new = server.read().await.unwrap();
                opencode_open_reply(&mut server, &new).await;
            }
            let primary = server.read().await.unwrap();
            if !supported {
                assert!(active.borrow().is_none());
                finish(&mut server, &primary, Value::Null).await;
                return (Some(server), None);
            }
            if kind == HarnessKind::OpenCode {
                permission(&mut server, 100).await;
                let (_, answer) = dialogs.recv().await.unwrap();
                assert!(active.borrow().as_ref().unwrap().paused);
                answer.send(json!({"choice":1})).unwrap();
                assert_eq!(server.read().await.unwrap()["id"], 100);
            }
            let endpoint = active.borrow().clone().unwrap();
            let first = endpoint.text("first");
            let second = if kind == HarnessKind::Copilot {
                endpoint.text("second")
            } else {
                endpoint
                    .submit(std::sync::Arc::new(Original {
                        text: String::new(),
                        images: vec![PngAttachment {
                            name: "photo.png".into(),
                            width: 1,
                            height: 1,
                            size_bytes: 3,
                            png_bytes: b"abc".to_vec(),
                        }],
                    }))
                    .unwrap()
            };
            let missing = endpoint.text("missing");
            let a = server.read().await.unwrap();
            let b = server.read().await.unwrap();
            let c = server.read().await.unwrap();
            for input in [&a, &b, &c] {
                assert_eq!(input["method"], "_session/steering");
                assert_eq!(input["params"]["sessionId"], "s");
            }
            assert_eq!(a["params"]["prompt"][0]["text"], "first");
            let expected_b = if kind == HarnessKind::Copilot {
                json!([{"type":"text","text":"second"}])
            } else {
                json!([{"type":"image","mimeType":"image/png","data":"YWJj"}])
            };
            assert_eq!(b["params"]["prompt"], expected_b);
            assert!(!std::fs::read_dir(&root).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("steer-")
            }));
            update(&mut server,json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"handoff"}})).await;
            // Replies can race completion. Stop new input at the primary
            // response while still correlating the two earlier submissions.
            finish(&mut server, &primary, Value::Null).await;
            drop(active.wait_for(Option::is_none).await.unwrap());
            assert!(endpoint.submit(second.original.clone()).is_none());
            server
                .send(json!({"id":b["id"],"result":{"outcome":"injected"}}))
                .await
                .unwrap();
            server
                .send(json!({"id":a["id"],"error":{"code":-32601,"message":"unsupported"}}))
                .await
                .unwrap();
            // Exercise both receipt-drain exits: OpenCode keeps the pipe open so
            // the 1-second receipt deadline fires; Copilot closes the pipe to
            // exercise EOF grace on the missing receipt.
            let keep_open = if kind == HarnessKind::OpenCode {
                Some(server)
            } else {
                drop(server);
                None
            };
            (keep_open, Some((first, second, missing)))
        };
        let (result, (_keep_open, receipts)) =
            tokio::time::timeout(Duration::from_secs(8), async {
                tokio::join!(
                    run_connected(&mut client, turn, &mut host, Duration::ZERO),
                    script
                )
            })
            .await
            .unwrap();
        let output = result.unwrap();
        assert!(active.borrow().is_none());
        if let Some((first, second, missing)) = receipts {
            if kind == HarnessKind::OpenCode {
                assert!(
                    start.elapsed() >= Duration::from_secs(1),
                    "OpenCode must wait for the 1s receipt deadline"
                );
            } else {
                assert!(
                    start.elapsed() < Duration::from_secs(1),
                    "Copilot EOF grace must settle immediately"
                );
            }
            assert_eq!(output.text, "handoff");
            assert_eq!(*first.status.borrow(), Delivery::NotSent);
            assert_eq!(*second.status.borrow(), Delivery::Accepted);
            assert_eq!(*missing.status.borrow(), Delivery::Unconfirmed);
            // Native steering RPCs report only the parent prompt.
            assert_eq!(output.request_usage.len(), 1);
            assert!(
                output
                    .request_usage
                    .iter()
                    .all(|usage| usage.turn_id == output.request_usage[0].turn_id)
            );
        }
    }
}

const ANTIGRAVITY_HANDOFF: &str = "{\"summary\":\"done\",\"validation_summary\":\"ok\",\"changed_files\":[],\"file_line_stats\":null,\"patch_artifact\":null}";

fn accepted_steer_ids(
    events: &mut mpsc::UnboundedReceiver<crate::harness_adapters::HarnessStreamEvent>,
) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
        event, ..
    }) = events.try_recv()
    {
        if let TranscriptEvent::ToolOutput { method, name, .. } = &event
            && method.as_deref() == Some("forgra/steer")
            && name.as_deref() == Some("AcceptedCorrection")
        {
            ids.push(event.item_id().unwrap().to_owned());
        }
    }
    ids
}

#[tokio::test(start_paused = true)]
async fn workflow_steering_antigravity_outlives_primary_beyond_receipt_grace_and_replaces_interim_text()
 {
    use crate::workflow_steering::{fixture, test_request};
    use crate::workflows::types::HarnessKind;
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut dialogs) = test_host();
    let mut request = test_request(&root, HarnessKind::Antigravity);
    let (active, mut events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
    host.workflow = Some(request);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot_with_images(&mut server, "session/new", true).await;
        let primary = server.read().await.unwrap();
        assert_eq!(primary["method"], "session/prompt");
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Waiting for background tasks to finish."}}),
        )
        .await;
        let endpoint = active.borrow().clone().unwrap();
        let first = endpoint.text("speed up");
        let first_rpc = server.read().await.unwrap();
        assert_eq!(first_rpc["method"], "session/prompt");
        assert_eq!(first_rpc["params"]["prompt"][0]["text"], "speed up");
        finish(
            &mut server,
            &primary,
            json!({"inputTokens":10,"outputTokens":2}),
        )
        .await;
        // Virtual time passes the old 1-second receipt grace; the steered
        // turn must keep running instead of timing out on stale prose.
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(active.borrow().is_some(), "endpoint closed at primary end");
        update(
            &mut server,
            json!({"sessionUpdate":"config_option_update","configOptions":[
                {"id":"model","category":"model","currentValue":"steered-model","options":[{"value":"steered-model","name":"Steered Model"}]}
            ]}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working on it."}}),
        )
        .await;
        permission(&mut server, 100).await;
        let (_, answer) = dialogs.recv().await.unwrap();
        let current = active.borrow().clone().unwrap();
        assert!(current.paused);
        assert_eq!(current.model.as_deref(), Some("steered-model"));
        assert_eq!(
            *first.status.borrow(),
            Delivery::Accepted,
            "steer must confirm from activity before its RPC finishes"
        );
        answer.send(json!({"choice":1})).unwrap();
        assert_eq!(server.read().await.unwrap()["id"], 100);
        let second = endpoint.text("second steer");
        let second_rpc = server.read().await.unwrap();
        assert_eq!(second_rpc["params"]["prompt"][0]["text"], "second steer");
        assert!(!active.borrow().as_ref().unwrap().paused);
        finish(
            &mut server,
            &first_rpc,
            json!({"inputTokens":5,"outputTokens":1}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"\n\n"}}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":ANTIGRAVITY_HANDOFF}}),
        )
        .await;
        finish(
            &mut server,
            &second_rpc,
            json!({"inputTokens":7,"outputTokens":3}),
        )
        .await;
        (first, second)
    };
    let (result, (first, second)) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let output = result.unwrap();
    assert!(
        active.borrow().is_none(),
        "endpoint must close after last prompt"
    );
    assert_eq!(*first.status.borrow(), Delivery::Accepted);
    assert_eq!(*second.status.borrow(), Delivery::Accepted);
    let accepted_ids = accepted_steer_ids(&mut events);
    assert_eq!(accepted_ids.len(), 2, "each steer accepted exactly once");
    assert_ne!(accepted_ids[0], accepted_ids[1]);
    let parsed = parse_json_output(&output.text).expect("clean JSON handoff");
    assert_eq!(parsed["summary"], "done");
    assert!(
        host.events
            .iter()
            .any(|e| e.body().contains("Waiting for background tasks to finish.")),
        "interim prose stays in the transcript"
    );
    assert_eq!(output.request_usage.len(), 3);
    assert_eq!(output.usage.tokens_read, 22);
    assert_eq!(output.usage.tokens_written, 6);
}

#[tokio::test]
async fn workflow_steering_antigravity_preserves_primary_handoff_when_raced_steer_is_rejected() {
    use crate::workflow_steering::{fixture, test_request};
    use crate::workflows::types::HarnessKind;
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _dialogs) = test_host();
    let mut request = test_request(&root, HarnessKind::Antigravity);
    let (active, _events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
    host.workflow = Some(request);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot_with_images(&mut server, "session/new", true).await;
        let primary = server.read().await.unwrap();
        let endpoint = active.borrow().clone().unwrap();
        let steer = endpoint.text("late steer");
        let steer_rpc = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":ANTIGRAVITY_HANDOFF}}),
        )
        .await;
        finish(
            &mut server,
            &primary,
            json!({"inputTokens":3,"outputTokens":1}),
        )
        .await;
        // Metadata updates and whitespace-only chunks must not confirm the
        // raced steer or clear the completed handoff.
        for passive in [
            json!({"sessionUpdate":"usage_update","used":10,"size":100}),
            json!({"sessionUpdate":"available_commands_update","availableCommands":[]}),
            json!({"sessionUpdate":"current_mode_update","currentModeId":"default"}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"   \n"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"\n\n"}}),
        ] {
            update(&mut server, passive).await;
        }
        server
            .send(json!({"id":steer_rpc["id"],"error":{"code":-32601,"message":"declined"}}))
            .await
            .unwrap();
        steer
    };
    let (result, steer) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    let output = result.unwrap();
    assert_eq!(output.text, ANTIGRAVITY_HANDOFF);
    assert!(parse_json_output(&output.text).is_some());
    assert_eq!(*steer.status.borrow(), Delivery::NotSent);
}

#[tokio::test]
async fn workflow_steering_antigravity_propagates_surviving_steer_errors_stop_reasons_and_eof() {
    use crate::workflow_steering::{fixture, test_request};
    use crate::workflows::types::HarnessKind;
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fail {
        Eof,
        Quota,
        Auth,
        ActivityError,
        Cancelled,
        MaxTokens,
        Refusal,
        EarlyConfirmed,
    }
    for (fail, expected, status) in [
        (Fail::Eof, "closed its connection", Delivery::Unconfirmed),
        (
            Fail::Quota,
            "Individual quota reached",
            Delivery::Unconfirmed,
        ),
        (Fail::Auth, "authentication required", Delivery::Unconfirmed),
        (Fail::ActivityError, "boom", Delivery::Accepted),
        (Fail::Cancelled, "cancelled", Delivery::Accepted),
        (Fail::MaxTokens, "max_tokens", Delivery::Accepted),
        (Fail::Refusal, "refusal", Delivery::Accepted),
        (Fail::EarlyConfirmed, "cancelled", Delivery::Accepted),
    ] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        let (mut host, _dialogs) = test_host();
        let mut request = test_request(&root, HarnessKind::Antigravity);
        let (active, mut events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
        host.workflow = Some(request);
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            boot_with_images(&mut server, "session/new", true).await;
            let primary = server.read().await.unwrap();
            let endpoint = active.borrow().clone().unwrap();
            let steer = endpoint.text("steer");
            let steer_rpc = server.read().await.unwrap();
            if fail == Fail::EarlyConfirmed {
                // Explicit promptId confirms the steer before primary finishes;
                // primary end_turn must not mask the steer's later cancellation.
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_thought_chunk","promptId":steer_rpc["id"],"content":{"type":"text","text":"planning"}}),
                )
                .await;
                finish(&mut server, &primary, Value::Null).await;
                server
                    .send(json!({"id":steer_rpc["id"],"result":{"stopReason":"cancelled"}}))
                    .await
                    .unwrap();
                return steer;
            }
            finish(&mut server, &primary, Value::Null).await;
            match fail {
                Fail::Eof => drop(server),
                Fail::Quota => {
                    server
                        .send(json!({"id":steer_rpc["id"],"error":{"code":-32603,"message":"⚠ Individual quota reached. Your quota will reset soon."}}))
                        .await
                        .unwrap();
                }
                Fail::Auth => {
                    server
                        .send(json!({"id":steer_rpc["id"],"error":{"code":-32000,"message":"authentication required"}}))
                        .await
                        .unwrap();
                }
                Fail::ActivityError | Fail::Cancelled | Fail::MaxTokens | Fail::Refusal => {
                    update(
                        &mut server,
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working"}}),
                    )
                    .await;
                    match fail {
                        Fail::ActivityError => {
                            server
                                .send(json!({"id":steer_rpc["id"],"error":{"code":-32603,"message":"boom"}}))
                                .await
                                .unwrap();
                        }
                        Fail::Cancelled => {
                            server
                                .send(json!({"id":steer_rpc["id"],"result":{"stopReason":"cancelled"}}))
                                .await
                                .unwrap();
                        }
                        Fail::MaxTokens => {
                            server
                                .send(json!({"id":steer_rpc["id"],"result":{"stopReason":"max_tokens"}}))
                                .await
                                .unwrap();
                        }
                        _ => {
                            server
                                .send(
                                    json!({"id":steer_rpc["id"],"result":{"stopReason":"refusal"}}),
                                )
                                .await
                                .unwrap();
                        }
                    }
                }
                Fail::EarlyConfirmed => unreachable!(),
            }
            steer
        };
        let (result, steer) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            )
        })
        .await
        .unwrap();
        let err = result.err().unwrap();
        let error = err.to_string();
        assert!(error.contains(expected), "{expected} in {error}");
        if fail == Fail::Quota {
            assert!(err.chain().any(|cause| {
                cause
                    .downcast_ref::<crate::rate_limits::AntigravityQuotaBannerStop>()
                    .is_some()
            }));
        }
        assert_eq!(*steer.status.borrow(), status);
        assert_eq!(
            accepted_steer_ids(&mut events).len(),
            usize::from(status == Delivery::Accepted)
        );
    }
}

#[tokio::test]
async fn antigravity_tool_call_on_surviving_steer_clears_stale_direct_images() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (images, chart) = crate::tui::image_history::tests::execution(&root, "ask");
    let png = chart.split_once(',').unwrap().1.trim_end_matches(')');
    let (mut client, mut server) = wires();
    let (mut host, _dialogs) = test_host();
    host.ask = true;
    host.images = Some(images);
    let (steer_tx, steer_rx) = mpsc::unbounded_channel();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        steer: Some(steer_rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot_with_images(&mut server, "session/new", true).await;
        let primary = server.read().await.unwrap();
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","mimeType":"image/png","data":png}}),
        )
        .await;
        steer_tx.send(Steer::from("switch to tools")).unwrap();
        let steer_rpc = server.read().await.unwrap();
        finish(&mut server, &primary, Value::Null).await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"Inspect"}),
        )
        .await;
        finish(&mut server, &steer_rpc, Value::Null).await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap().text, "");
}

#[tokio::test]
async fn antigravity_early_acceptance_respects_prompt_id_and_multi_steer_ambiguity() {
    use crate::workflow_steering::{fixture, test_request};
    use crate::workflows::types::HarnessKind;
    // Workflow host: ambiguous untagged activity confirms neither steer,
    // an explicit promptId confirms only its steer, and untagged activity
    // on the sole surviving steer confirms it before completion.
    {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        let (mut host, mut dialogs) = test_host();
        let mut request = test_request(&root, HarnessKind::Antigravity);
        let (active, _events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
        host.workflow = Some(request);
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            read_only: false,
            ..test_turn(&root, &env, &opts)
        };
        let script = async {
            boot_with_images(&mut server, "session/new", true).await;
            let primary = server.read().await.unwrap();
            let endpoint = active.borrow().clone().unwrap();
            let first = endpoint.text("one");
            let first_rpc = server.read().await.unwrap();
            let second = endpoint.text("two");
            let second_rpc = server.read().await.unwrap();
            finish(&mut server, &primary, Value::Null).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}),
            )
            .await;
            permission(&mut server, 200).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(*first.status.borrow(), Delivery::Dispatched);
            assert_eq!(*second.status.borrow(), Delivery::Dispatched);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 200);
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","promptId":second_rpc["id"],"content":{"type":"text","text":"for two"}}),
            )
            .await;
            permission(&mut server, 201).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(*first.status.borrow(), Delivery::Dispatched);
            assert_eq!(*second.status.borrow(), Delivery::Accepted);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 201);
            finish(&mut server, &second_rpc, Value::Null).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"for one"}}),
            )
            .await;
            permission(&mut server, 202).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(*first.status.borrow(), Delivery::Accepted);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 202);
            finish(&mut server, &first_rpc, Value::Null).await;
            (first, second)
        };
        let (result, (first, second)) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            )
        })
        .await
        .unwrap();
        let output = result.unwrap();
        assert_eq!(output.text, "for one");
        assert_eq!(*first.status.borrow(), Delivery::Accepted);
        assert_eq!(*second.status.borrow(), Delivery::Accepted);
    }
    // Interactive chat host: the same rules produce exactly one Accepted
    // delivery per steer and no duplicate at RPC completion.
    {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        let (mut host, mut dialogs) = test_host();
        let deliveries: DeliveryLog = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        host.deliveries = Some(deliveries.clone());
        let (steer_tx, steer_rx) = mpsc::unbounded_channel();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = Turn {
            steer: Some(steer_rx),
            ..test_turn(&root, &env, &opts)
        };
        let accepted = |id: uuid::Uuid| {
            deliveries
                .lock()
                .unwrap()
                .iter()
                .filter(|(d, s)| *d == id && *s == Delivery::Accepted)
                .count()
        };
        let script = async {
            boot(&mut server, "session/new").await;
            let primary = server.read().await.unwrap();
            let one = Steer::from("one");
            let one_id = one.id;
            steer_tx.send(one).unwrap();
            let first_rpc = server.read().await.unwrap();
            let two = Steer::from("two");
            let two_id = two.id;
            steer_tx.send(two).unwrap();
            let second_rpc = server.read().await.unwrap();
            finish(&mut server, &primary, Value::Null).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}),
            )
            .await;
            permission(&mut server, 300).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(accepted(one_id), 0);
            assert_eq!(accepted(two_id), 0);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 300);
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","promptId":second_rpc["id"],"content":{"type":"text","text":"for two"}}),
            )
            .await;
            permission(&mut server, 301).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(accepted(one_id), 0);
            assert_eq!(accepted(two_id), 1);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 301);
            finish(&mut server, &second_rpc, Value::Null).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"for one"}}),
            )
            .await;
            permission(&mut server, 302).await;
            let (_, answer) = dialogs.recv().await.unwrap();
            assert_eq!(accepted(one_id), 1);
            answer.send(json!({"choice":1})).unwrap();
            assert_eq!(server.read().await.unwrap()["id"], 302);
            finish(&mut server, &first_rpc, Value::Null).await;
            (one_id, two_id)
        };
        let (result, (one_id, two_id)) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script
            )
        })
        .await
        .unwrap();
        result.unwrap();
        assert_eq!(accepted(one_id), 1);
        assert_eq!(accepted(two_id), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn workflow_steering_antigravity_idle_recovery_preserves_active_endpoint_and_pending_steers()
{
    use crate::workflow_steering::{fixture, test_request};
    use crate::workflows::types::HarnessKind;
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _dialogs) = test_host();
    host.idle_timeout = Some(MINUTE * 10);
    let mut request = test_request(&root, HarnessKind::Antigravity);
    let (active, _events) = fixture(&mut request, uuid::Uuid::new_v4(), &root);
    host.workflow = Some(request);
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot_with_images(&mut server, "session/new", true).await;
        let primary = server.read().await.unwrap();
        let endpoint = active.borrow().clone().unwrap();
        let generation = endpoint.target.generation;
        let steer = endpoint.text("steer");
        let steer_rpc = server.read().await.unwrap();
        tokio::time::sleep(MINUTE * 15).await;
        let recovery = server.read().await.unwrap();
        assert_eq!(recovery["method"], "session/prompt");
        assert_eq!(recovery["params"]["prompt"][0]["text"], "continue");
        let current = active.borrow().clone().expect("endpoint replaced");
        assert_eq!(current.target.generation, generation);
        assert_eq!(*steer.status.borrow(), Delivery::Dispatched);
        finish(&mut server, &primary, Value::Null).await;
        finish(&mut server, &recovery, Value::Null).await;
        finish(&mut server, &steer_rpc, Value::Null).await;
        steer
    };
    let (result, steer) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let output = result.unwrap();
    assert_eq!(output.text, "");
    assert_eq!(*steer.status.borrow(), Delivery::Accepted);
    assert!(active.borrow().is_none());
    assert_eq!(host.recoveries.len(), 1);
}
