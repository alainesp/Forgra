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
    let guard = AcpGuard::new(
        "setup_notifications_drive_later_selections_and_survive_empty_replies",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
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
        let model = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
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
        let effort = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        assert_eq!(effort["params"]["value"], "high");
        update(&mut server, completion("config")).await;
        update(&mut server, json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"/late"}]})).await;
        server.send(json!({"method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"config_option_update","configOptions":[]}}})).await.unwrap();
        server
            .send(json!({"id":effort["id"],"result":{}}))
            .await
            .unwrap();
    };
    let (opened, ()) = guard.run(client.open(&turn, &mut host), script).await;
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
    let guard = AcpGuard::new(
        "agent_progress_resets_on_primary_continuation",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let primary = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
        let next = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
    let guard = AcpGuard::new(
        "invalid_prompt_ids_never_fall_back_to_a_single_prompt",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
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
    let (outcome, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
        let guard = AcpGuard::new(
            "compactions_are_session_scoped_and_replay_is_silent",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
            let init = server
                .expect_read("initialize", |msg| msg["method"] == "initialize")
                .await;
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
            let open = server
                .expect_read(method, |msg| msg["method"] == method)
                .await;
            assert_eq!(open["method"], method);
            update(&mut server, completion(method)).await;
            server
                .send(json!({"id":open["id"],"result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
                .await
                .unwrap();
            let prompt = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
            update(
                &mut server,
                json!({"sessionUpdate":"usage_update","used":42,"size":100}),
            )
            .await;
            update(&mut server, completion(method)).await;
            update(&mut server, completion("live")).await;
            finish(&mut server, &prompt, Value::Null).await;
        };
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::ZERO),
                script,
            )
            .await;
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
        ("opening", ApprovalPolicy::Auto, false),
        ("model", ApprovalPolicy::Auto, false),
        ("thought_level", ApprovalPolicy::Auto, false),
        ("model", ApprovalPolicy::Auto, true),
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
        let guard = AcpGuard::new(
            "manual_acp_reselects_default_after_setup_mode_changes",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
            let init = server
                .expect_read("initialize", |msg| msg["method"] == "initialize")
                .await;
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
                let request = if step == "opening" {
                    server
                        .expect_read("session/new", |msg| msg["method"] == "session/new")
                        .await
                } else {
                    server
                        .expect_read("session/set_config_option", |msg| {
                            msg["method"] == "session/set_config_option"
                        })
                        .await
                };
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
            let set = server
                .expect_read("session/set_config_option", |msg| {
                    msg["method"] == "session/set_config_option"
                })
                .await;
            assert_eq!(set["params"]["configId"], "mode");
            assert_eq!(set["params"]["value"], "default");
            server
                .send(json!({"id":set["id"],"result":{"configOptions":config}}))
                .await
                .unwrap();
            let prompt = server
                .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                .await;
            finish(&mut server, &prompt, json!({})).await;
        };
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
                script,
            )
            .await;
        assert_eq!(
            result.unwrap().approval.unwrap().effective,
            EffectiveApproval::from_policy(policy)
        );
    }
}

#[tokio::test]
async fn manual_acp_waits_for_legacy_confirmation_and_checks_live_changes() {
    for (policy, confirmed, changed) in [
        (ApprovalPolicy::Auto, false, false),
        (ApprovalPolicy::Auto, true, false),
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
        let guard = AcpGuard::new(
            "manual_acp_waits_for_legacy_confirmation_and_checks_live_changes",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
            let init = server
                .expect_read("initialize", |msg| msg["method"] == "initialize")
                .await;
            server
                .send(json!({"id":init["id"],"result":{"protocolVersion":1}}))
                .await
                .unwrap();
            let open = server
                .expect_read("session/new", |msg| msg["method"] == "session/new")
                .await;
            server
                .send(json!({"id":open["id"],"result":{"sessionId":"s","modes":{
                "currentModeId":"auto","availableModes":[{"id":"auto"},{"id":"default"}]}}}))
                .await
                .unwrap();
            let set = server
                .expect_read("session/set_mode", |msg| {
                    msg["method"] == "session/set_mode"
                })
                .await;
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
                let prompt = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
                if changed {
                    update(&mut server, json!({"sessionUpdate":"current_mode_update","currentModeId":"auto","promptId":prompt["id"]})).await;
                }
                finish(&mut server, &prompt, json!({})).await;
            }
        };
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
                script,
            )
            .await;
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
            approval_policy: Some(ApprovalPolicy::Auto),
            ..Default::default()
        };
        assert_eq!(command_args(false, &options), ["acp", "--sandbox"]);
        let mut approval = Resolution::resolve_for_provider(
            &options,
            crate::harness_adapters::CodexSandboxMode::WorkspaceWrite,
            true,
            Some(crate::workflows::types::HarnessKind::Antigravity),
        );
        if case == "recovery" {
            approval.fallback("Saved permission recovery uses local Auto for this turn");
        }
        let turn = Turn {
            approval,
            read_only: false,
            ..test_turn(&root, &env, &options)
        };
        let guard = AcpGuard::new(
            "native_acp_requires_fresh_matching_selection_before_prompt",
            client.provider,
            turn.read_only,
            server.trace(),
        );
        let script = async {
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
            if case == "legacy" {
                server.send(json!({"id":new["id"],"result":{"sessionId":"s","modes":{"availableModes":[{"id":"auto"},{"id":"default"}],"currentModeId":"default"}}})).await.unwrap();
                let select = server
                    .expect_read("session/set_mode", |msg| {
                        msg["method"] == "session/set_mode"
                    })
                    .await;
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
                let prompt = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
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
                let select = server
                    .expect_read("session/set_config_option", |msg| {
                        msg["method"] == "session/set_config_option"
                    })
                    .await;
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
            if !matches!(case, "ok" | "notification" | "recovery") {
                let fallback = server
                    .expect_read("session/set_config_option", |msg| {
                        msg["method"] == "session/set_config_option"
                    })
                    .await;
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
                let prompt = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
                finish(&mut server, &prompt, json!({})).await;
            }
        };
        let (result, ()) = guard
            .run(
                run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
                script,
            )
            .await;
        if matches!(case, "unsafe" | "wrong-session" | "past-default") {
            assert!(result.is_err());
            drop(client);
            assert!(server.read().await.is_err());
        } else {
            let a = result.unwrap().approval.unwrap();
            assert_eq!(
                a.effective,
                match case {
                    "ok" | "legacy" | "notification" => EffectiveApproval::ProviderAuto,
                    _ => EffectiveApproval::LocalAuto,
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

#[tokio::test]
async fn antigravity_local_checkpoints_seed_silently_and_tail_on_resume() {
    for method in ["session/load", "session/resume"] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let home = root.join("home");
        let transcript = create_antigravity_transcript(&home, "s");
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(10, "seeded private"));
        append_antigravity_transcript(
            &transcript,
            &antigravity_checkpoint(20, "seeded private two"),
        );
        let path = root.join("session.json");
        let env = antigravity_home_env(&home);
        let opts = HarnessOptions::default();
        crate::artifacts::write_json(
            &path,
            &Session {
                provider: Some(Provider::Antigravity.harness_kind()),
                copilot: None,
                session_id: "s".into(),
                completed_compaction_ids: Default::default(),
                last_session_usd: Some(0.0),
                opencode_context: None,
                cwd: root.clone(),
                config: Value::Null,
                commands: Value::Null,
                images: Some(false),
                writable_agent: None,
            },
        )
        .unwrap();
        for phase in 0..2 {
            let (mut client, mut server) = wires();
            let (mut host, _) = test_host();
            let turn = Turn {
                session_file: Some(&path),
                resume: true,
                ..test_turn(&root, &env, &opts)
            };
            let guard = AcpGuard::new(
                "antigravity_local_checkpoints_seed_silently_and_tail_on_resume",
                client.provider,
                turn.read_only,
                server.trace(),
            );
            let script = async {
                let init = server
                    .expect_read("initialize", |msg| msg["method"] == "initialize")
                    .await;
                let caps = if method == "session/resume" {
                    json!({"sessionCapabilities":{"resume":{}}})
                } else {
                    json!({"loadSession":true})
                };
                server
                    .send(json!({"id":init["id"],"result":{"protocolVersion":1,
                        "agentCapabilities":caps}}))
                    .await
                    .unwrap();
                let open = server
                    .expect_read(method, |msg| msg["method"] == method)
                    .await;
                server
                    .send(json!({"id":open["id"],"result":{"sessionId":"s",
                        "modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
                    .await
                    .unwrap();
                let prompt = server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await;
                if phase == 0 {
                    append_antigravity_transcript(
                        &transcript,
                        &antigravity_checkpoint(30, "live private"),
                    );
                } else {
                    append_antigravity_transcript(
                        &transcript,
                        &antigravity_checkpoint(30, "duplicate private"),
                    );
                    append_antigravity_transcript(
                        &transcript,
                        &antigravity_checkpoint(40, "live private two"),
                    );
                }
                update(
                    &mut server,
                    json!({"sessionUpdate":"plan","entries":[
                        {"content":"work","status":"in_progress"}
                    ]}),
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
            assert_eq!(
                result.usage.context_window_compactions, 1,
                "{method} phase {phase}"
            );
            let expected_id = if phase == 0 { 30 } else { 40 };
            let compaction = TranscriptEvent::context_compaction().with_item_id(Some(format!(
                "acp:{}",
                json!(["s", format!("agy-checkpoint:{expected_id}")])
            )));
            assert_eq!(host.events, [compaction], "{method} phase {phase}");
            let saved = read_json::<Session>(&path).unwrap();
            let expected_ids: Vec<_> = if phase == 0 {
                vec![10, 20, 30]
            } else {
                vec![10, 20, 30, 40]
            };
            for id in expected_ids {
                assert!(
                    saved
                        .completed_compaction_ids
                        .contains(&format!("agy-checkpoint:{id}")),
                    "{method} phase {phase}"
                );
            }
            assert!(
                saved
                    .completed_compaction_ids
                    .iter()
                    .all(|id| id.starts_with("agy-checkpoint:")),
                "{method} phase {phase}"
            );
            assert!(
                !std::fs::read_to_string(&path).unwrap().contains("private"),
                "{method} phase {phase}"
            );
        }
    }
}

#[tokio::test]
async fn antigravity_setup_replay_native_compaction_disables_local_fallback() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    append_antigravity_transcript(&transcript, &antigravity_checkpoint(10, "baseline private"));
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    crate::artifacts::write_json(
        &path,
        &Session {
            provider: Some(Provider::Antigravity.harness_kind()),
            copilot: None,
            session_id: "s".into(),
            completed_compaction_ids: Default::default(),
            last_session_usd: Some(0.0),
            opencode_context: None,
            cwd: root.clone(),
            config: Value::Null,
            commands: Value::Null,
            images: Some(false),
            writable_agent: None,
        },
    )
    .unwrap();
    let (mut client, mut server) = wires();
    let (mut host, _) = test_host();
    let turn = Turn {
        session_file: Some(&path),
        resume: true,
        ..test_turn(&root, &env, &opts)
    };
    let guard = AcpGuard::new(
        "antigravity_setup_replay_native_compaction_disables_local_fallback",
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
                "agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let open = server
            .expect_read("session/load", |msg| msg["method"] == "session/load")
            .await;
        update(
            &mut server,
            json!({"sessionUpdate":"compaction_update","status":"in_progress"}),
        )
        .await;
        server
            .send(json!({"id":open["id"],"result":{"sessionId":"s",
                "modes":{"currentModeId":"default","availableModes":[{"id":"default"}]}}}))
            .await
            .unwrap();
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(11, "live private"));
        update(
            &mut server,
            json!({"sessionUpdate":"plan","entries":[
                {"content":"work","status":"in_progress"}
            ]}),
        )
        .await;
        update(&mut server, completion("live")).await;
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
        .with_item_id(Some(format!("acp:{}", json!(["s", "live"]))));
    assert!(host.events.contains(&compaction));
    assert!(!host.events.iter().any(|event| {
        event
            .item_id()
            .is_some_and(|id| id.contains("agy-checkpoint"))
    }));
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(
        saved.completed_compaction_ids,
        BTreeSet::from(["live".to_owned()])
    );
    assert!(!std::fs::read_to_string(&path).unwrap().contains("private"));
}

#[tokio::test]
async fn non_antigravity_provider_ignores_antigravity_transcript_checkpoints() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let home = root.join("home");
    let transcript = create_antigravity_transcript(&home, "s");
    append_antigravity_transcript(&transcript, &antigravity_checkpoint(1, "baseline private"));
    let path = root.join("session.json");
    let env = antigravity_home_env(&home);
    let opts = HarnessOptions::default();
    let mut turn = opencode_writable_turn(&root, &env, &opts);
    turn.session_file = Some(&path);
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    host.provider = Provider::OpenCode;
    let guard = AcpGuard::new(
        "non_antigravity_provider_ignores_antigravity_transcript_checkpoints",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        let prompt = opencode_writable_boot(&mut server).await;
        append_antigravity_transcript(&transcript, &antigravity_checkpoint(2, "live private"));
        update(
            &mut server,
            json!({"sessionUpdate":"plan","entries":[
                {"content":"work","status":"in_progress"}
            ]}),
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
    assert!(!host.events.iter().any(|event| {
        event.body().contains("Context compacted")
            || event
                .item_id()
                .is_some_and(|id| id.contains("agy-checkpoint"))
    }));
    let saved = read_json::<Session>(&path).unwrap();
    assert!(saved.completed_compaction_ids.is_empty());
}
