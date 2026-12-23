use super::*;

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
            let mut config = json!([
                {"id":"model","currentValue":"first","options":[{"value":"second"}]},
                {"id":"thought_level","currentValue":"low","options":[{"value":"high"}]},
                {"id":"mode","currentValue":"default","options":[{"value":"default"},{"value":"auto"}]}
            ]);
            for step in ["opening", "model", "thought_level"] {
                let request = server.read().await.unwrap();
                if step != "opening" {
                    let index = usize::from(step == "thought_level");
                    config[index]["currentValue"] = request["params"]["value"].clone();
                }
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
