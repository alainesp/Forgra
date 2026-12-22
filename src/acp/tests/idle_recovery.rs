use super::*;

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
