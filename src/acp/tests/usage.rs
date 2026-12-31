use super::*;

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
    let guard = AcpGuard::new(
        "live_usage_counts_unicode_and_merged_tools_without_changing_saved_reports",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
        server
            .expect_read("response id=70", |msg| msg["id"] == 70)
            .await;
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
        server
            .expect_read("response id=71", |msg| msg["id"] == 71)
            .await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
        let guard = AcpGuard::new(
            "acp_steering_preserves_prompt_models_and_balance_coverage",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
            let config = |model: &str| {
                json!([{"id":"model","currentValue":model,
                "options":[{"value":"orch","name":"Orchestrator"},{"value":"gemini","name":"Gemini 3.1 Pro"}]}])
            };
            let init = server
                .expect_read("initialize", |msg| msg["method"] == "initialize")
                .await;
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let new = server
                .expect_read("session/new", |msg| msg["method"] == "session/new")
                .await;
            server.send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]},"configOptions":config("orch")}})).await.unwrap();
            let primary = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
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
            server
                .expect_read("response id=101", |msg| msg["id"] == 101)
                .await;
            let added = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
            update(&mut server, balance).await;
            update(&mut server, completion("primary")).await;
            if cancel {
                token.cancel();
                server
                    .expect_read("session/cancel", |msg| msg["method"] == "session/cancel")
                    .await;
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
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script,
            )
            .await;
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
    let guard = AcpGuard::new(
        "acp_session_checkpoint_waits_for_durable_usage",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
        let guard = AcpGuard::new(
            "acp_session_usd_survives_resume_and_excludes_unattributable_balances",
            client.provider,
            turn.read_only,
            server.trace(),
        );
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
            let prompt = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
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
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script,
            )
            .await;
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
    assert_resumed_session_charge(
        "acp_session_load_ignores_replayed_model_and_balance_without_reply_config",
        Some(0.20),
        None,
    )
    .await;
}

#[tokio::test]
async fn acp_resumed_session_uses_balance_observed_during_configuration() {
    for saved in [None, Some(0.20)] {
        assert_resumed_session_charge(
            "acp_resumed_session_uses_balance_observed_during_configuration",
            saved,
            Some(0.25),
        )
        .await;
    }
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
    let guard = AcpGuard::new(
        "acp_untagged_balance_during_steering_does_not_cover_later_steer_tokens",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        permission(&mut server, 101).await;
        let (_, answer) = dialogs.recv().await.unwrap();
        steer.send("steer".into()).unwrap();
        answer.send(json!({})).unwrap();
        server
            .expect_read("response id=101", |msg| msg["id"] == 101)
            .await;
        let added = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
            let guard = AcpGuard::new(
                "overlapping_usage_requires_fresh_coverage_of_the_last_outstanding_prompt",
                client.provider,
                turn.read_only,
                server.trace(),
            );
            let script = async {
                boot(&mut server, "session/new").await;
                let primary = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
                let added = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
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
            let (outcome, ()) = guard
                .run(
                    run_connected(&mut client, turn, &mut host, Duration::ZERO),
                    script,
                )
                .await;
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
    let guard = AcpGuard::new(
        "declining_a_steer_cannot_transfer_its_balance_to_a_newer_steer",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        let first = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
        server
            .expect_read("response id=101", |msg| msg["id"] == 101)
            .await;
        let second = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (outcome, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
async fn older_usage_cannot_fill_missing_counters_on_the_active_model() {
    let first = json!({"model":"first","inputTokens":10,"outputTokens":2,"cachedWriteTokens":4});
    let (outcome, _) = run_usage_reports(
        "older_usage_cannot_fill_missing_counters_on_the_active_model",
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
        "older_models_are_ignored_but_partial_counter_advances_still_split_usage",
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
    assert_model_switch_delta(
        "acp_cumulative_model_switch_preserves_earlier_tokens_and_splits_delta",
        false,
    )
    .await;
}

#[tokio::test]
async fn acp_model_switch_at_zero_delta_applies_to_next_unlabeled_usage() {
    assert_model_switch_delta(
        "acp_model_switch_at_zero_delta_applies_to_next_unlabeled_usage",
        true,
    )
    .await;
}

#[tokio::test]
async fn compactions_preserve_partial_text_and_usage() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "compactions_preserve_partial_text_and_usage",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
    let guard = AcpGuard::new(
        "failed_compaction_usage_ack_does_not_checkpoint_id",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let _prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        update(&mut server, completion("live")).await;
        drop(pending.recv().await.unwrap());
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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

#[tokio::test(start_paused = true)]
async fn opencode_setup_usage_context_is_saved_and_seeded() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let mut turn = opencode_writable_turn(&root, &env, &opts);
    turn.session_file = Some(&path);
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

#[tokio::test]
async fn antigravity_transcript_compaction_is_chronological_and_private() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let (mut client, mut server) = wires();
    let (mut host, mut questions) = test_host();
    let guard = AcpGuard::new(
        "antigravity_transcript_compaction_is_chronological_and_private",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","used":500,"size":1000}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"pre","title":"Before"}),
        )
        .await;
        permission(&mut server, 70).await;
        let (_, answer) = questions.recv().await.unwrap();
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(269, "private summary"));
        answer.send(json!({})).unwrap();
        server
            .expect_read("response id=70", |msg| msg["id"] == 70)
            .await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"post","title":"After"}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"agent_message_chunk","messageId":"m1",
                "content":{"type":"text","text":"After compaction\n"}}),
        )
        .await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let result = result.unwrap();
    assert_eq!(result.usage.context_window_compactions, 1);
    assert!(host.progress.context.is_none());
    let compaction = TranscriptEvent::context_compaction()
        .with_item_id(Some(format!("acp:{}", json!(["s", "agy-checkpoint:269"]))));
    let pre = host
        .events
        .iter()
        .position(|event| event.item_id() == Some("pre"))
        .unwrap();
    let compacted = host
        .events
        .iter()
        .position(|event| *event == compaction)
        .unwrap();
    let post = host
        .events
        .iter()
        .position(|event| event.item_id() == Some("post"))
        .unwrap();
    let text = host
        .events
        .iter()
        .position(|event| event.body() == "After compaction\n")
        .unwrap();
    assert!(pre < compacted && compacted < post && post < text);
    assert!(
        host.progress_updates
            .iter()
            .position(|update| matches!(update, crate::agent_progress::Update::Context(None)))
            .is_some()
    );
    let saved = read_json::<Session>(&path).unwrap();
    assert!(
        saved
            .completed_compaction_ids
            .contains("agy-checkpoint:269")
    );
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("private summary")
    );
    let retained: String = host.events.iter().map(TranscriptEvent::body).collect();
    assert!(!retained.contains("private summary"));
}

#[tokio::test(start_paused = true)]
async fn antigravity_transcript_poll_surfaces_compaction_during_silence_and_refreshes_idle() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.idle_timeout = Some(Duration::from_secs(4));
    let (receipts, mut pending) = mpsc::unbounded_channel();
    host.usage_receipts = Some(receipts);
    let start = tokio::time::Instant::now();
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        update(
            &mut server,
            json!({"sessionUpdate":"usage_update","used":800,"size":1000}),
        )
        .await;
        pending.recv().await.unwrap().send(()).unwrap();
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(300, "polled private"));
        // Periodic poll detects the checkpoint at POLL_INTERVAL (2s) during silence.
        let compacted = pending.recv().await.unwrap();
        assert_eq!(start.elapsed(), antigravity_compaction::POLL_INTERVAL);
        compacted.send(()).unwrap();
        // Advance past the original 4s idle timeout; poll activity refreshed it to 6s.
        tokio::time::sleep(Duration::from_millis(3500)).await;
        assert_eq!(start.elapsed(), Duration::from_millis(5500));
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    let result = result.unwrap();
    assert_eq!(result.usage.context_window_compactions, 1);
    assert_eq!(host.counts.last(), Some(&1));
    assert!(host.recoveries.is_empty());
    assert!(host.progress.context.is_none());
    assert!(
        host.events.contains(
            &TranscriptEvent::context_compaction()
                .with_item_id(Some(format!("acp:{}", json!(["s", "agy-checkpoint:300"]))))
        )
    );
    assert!(
        host.progress_updates
            .iter()
            .any(|update| matches!(update, crate::agent_progress::Update::Context(None)))
    );
}

#[tokio::test]
async fn antigravity_manual_compact_settles_for_flushed_checkpoint() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = Turn {
        prompt: "/compact",
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    host.compaction = true;
    let guard = AcpGuard::new(
        "antigravity_manual_compact_settles_for_flushed_checkpoint",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        update(
            &mut server,
            json!({"sessionUpdate":"available_commands_update",
                "availableCommands":[{"name":"/compact"}]}),
        )
        .await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        assert_eq!(prompt["params"]["prompt"][0]["text"], "/compact");
        server
            .send(json!({"id":prompt["id"],"result":{"stopReason":"end_turn"}}))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(742, "compact private"));
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let result = result.unwrap();
    assert_eq!(result.usage.context_window_compactions, 1);
    assert_eq!(
        host.events,
        [TranscriptEvent::context_compaction()
            .with_item_id(Some(format!("acp:{}", json!(["s", "agy-checkpoint:742"]))))]
    );
    assert!(
        read_json::<Session>(&path)
            .unwrap()
            .completed_compaction_ids
            .contains("agy-checkpoint:742")
    );
}

#[tokio::test]
async fn antigravity_native_compaction_capability_disables_local_fallback() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    append_antigravity_transcript(&transcript, &antigravity_checkpoint(1, "baseline private"));
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let guard = AcpGuard::new(
        "antigravity_native_compaction_capability_disables_local_fallback",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,
                "agentCapabilities":{"sessionCapabilities":{"compaction":{}}}}}))
            .await
            .unwrap();
        let open = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server
            .send(json!({"id":open["id"],"result":{"sessionId":"s",
                "modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
            .await
            .unwrap();
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(2, "live private"));
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Inspect"}),
        )
        .await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let result = result.unwrap();
    assert_eq!(result.usage.context_window_compactions, 0);
    assert!(
        !host
            .events
            .iter()
            .any(|event| event.body().contains("Context compacted"))
    );
    let saved = read_json::<Session>(&path).unwrap();
    assert!(saved.completed_compaction_ids.is_empty());
}

#[tokio::test]
async fn antigravity_native_compaction_update_disables_local_fallback() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let guard = AcpGuard::new(
        "antigravity_native_compaction_update_disables_local_fallback",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(3, "local private"));
        update(
            &mut server,
            json!({"sessionUpdate":"compaction_update","status":"in_progress"}),
        )
        .await;
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Inspect"}),
        )
        .await;
        update(&mut server, completion("native-1")).await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    let result = result.unwrap();
    assert_eq!(result.usage.context_window_compactions, 1);
    let compaction = TranscriptEvent::context_compaction()
        .with_item_id(Some(format!("acp:{}", json!(["s", "native-1"]))));
    assert!(host.events.contains(&compaction));
    assert!(!host.events.iter().any(|event| {
        event
            .item_id()
            .is_some_and(|id| id.contains("agy-checkpoint"))
    }));
    let saved = read_json::<Session>(&path).unwrap();
    assert!(saved.completed_compaction_ids.contains("native-1"));
    assert!(
        !saved
            .completed_compaction_ids
            .iter()
            .any(|id| id.starts_with("agy-checkpoint:"))
    );
}

#[tokio::test]
async fn failed_fallback_compaction_usage_ack_does_not_checkpoint_id() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let turn = Turn {
        session_file: Some(&path),
        ..test_turn(&root, &env, &opts)
    };
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let (receipts, mut pending) = mpsc::unbounded_channel();
    host.usage_receipts = Some(receipts);
    let guard = AcpGuard::new(
        "failed_fallback_compaction_usage_ack_does_not_checkpoint_id",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let _prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(5, "private"));
        update(
            &mut server,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Inspect"}),
        )
        .await;
        drop(pending.recv().await.unwrap());
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    assert!(result.is_err());
    assert_eq!(host.events.len(), 1);
    let saved = read_json::<Session>(&path).unwrap();
    assert!(saved.completed_compaction_ids.is_empty());
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("agy-checkpoint:5")
    );
}

#[tokio::test]
async fn antigravity_cancel_drains_local_checkpoint_unless_native_seen() {
    for native_during_cancel in [false, true] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let home = root.join("home");
        let transcript = create_antigravity_transcript(&home, "s");
        let path = root.join("session.json");
        let env = antigravity_home_env(&home);
        let opts = HarnessOptions::default();
        let token = CancellationToken::new();
        let turn = Turn {
            session_file: Some(&path),
            cancellation: token.clone(),
            ..test_turn(&root, &env, &opts)
        };
        let (mut client, mut server) = wires();
        let (mut host, _) = test_host();
        let guard = AcpGuard::new(
            "antigravity_cancel_drains_local_checkpoint_unless_native_seen",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
            boot(&mut server, "session/new").await;
            let prompt = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
            token.cancel();
            server
                .expect_read("session/cancel", |msg| msg["method"] == "session/cancel")
                .await;
            append_antigravity_transcript(
                &transcript,
                &antigravity_checkpoint(99, "cancel private"),
            );
            if native_during_cancel {
                update(
                    &mut server,
                    json!({"sessionUpdate":"compaction_update","status":"in_progress"}),
                )
                .await;
            }
            server
                .send(json!({"id":prompt["id"],"result":{"stopReason":"cancelled"}}))
                .await
                .unwrap();
        };
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script,
            )
            .await;
        assert_eq!(result.err().unwrap().to_string(), "aborted by user");
        let saved = read_json::<Session>(&path).unwrap();
        if native_during_cancel {
            assert!(host.events.is_empty());
            assert!(saved.completed_compaction_ids.is_empty());
        } else {
            assert_eq!(
                host.events,
                [TranscriptEvent::context_compaction()
                    .with_item_id(Some(format!("acp:{}", json!(["s", "agy-checkpoint:99"]))))]
            );
            assert_eq!(
                saved.completed_compaction_ids,
                BTreeSet::from(["agy-checkpoint:99".to_owned()])
            );
            assert_eq!(host.counts.last(), Some(&1));
        }
    }
}
