use super::*;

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
    let role = host.role().unwrap();
    let load = || crate::opencode_trust::chat::Scope::load(&root, role, None);
    host.scope = Some(load()?.authorization());
    writable_opencode_scope(&turn, &host)?;
    // Adding an independent grant is harmless. Revoking the grant used by
    // the queued turn must still stop dispatch in either direction.
    load()?.grant(true)?;
    writable_opencode_scope(&turn, &host)?;
    crate::opencode_trust::revoke_opencode_profile_trust(&root, "first")?;
    assert!(writable_opencode_scope(&turn, &host).is_err());
    host.scope = Some(load()?.authorization());
    writable_opencode_scope(&turn, &host)?;
    grant("first")?;
    load()?.forget()?;
    assert!(writable_opencode_scope(&turn, &host).is_err());
    host.scope = Some(load()?.authorization());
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
    for (chat, during_dispatch) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut host, _) = test_host();
        host.trust_root = Some(root.clone());
        let scope = || {
            crate::opencode_trust::chat::Scope::load(
                &root,
                crate::workflows::types::HarnessRole::ImplementMedium,
                None,
            )
        };
        if chat {
            scope()?.grant(true)?;
            host.scope = Some(scope()?.authorization());
        } else {
            crate::opencode_trust::trust_opencode_config(&root, &settings)?;
        }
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
                if chat {
                    scope().unwrap().forget().unwrap();
                } else {
                    crate::opencode_trust::revoke_opencode_profile_trust(&root, "work").unwrap();
                }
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
    let correction = Steer::from("correction");
    let id = correction.id;
    let turn = Turn {
        steer: Some(rx),
        ..test_turn(&root, &env, &opts)
    };
    let script = async {
        boot(&mut server, "session/new").await;
        assert_eq!(server.read().await.unwrap()["method"], "session/prompt");
        revoked.store(true, std::sync::atomic::Ordering::SeqCst);
        steer.send(correction).unwrap();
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
    assert_eq!(*deliveries.lock().unwrap(), [(id, Delivery::NotSent)]);
    drop(client);
    assert!(server.read().await.is_err());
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
        copilot: None,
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
fn claude_auto_checks_every_spelling_of_the_edit_path() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let opts = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::Auto),
        ..Default::default()
    };
    let decide = |raw: Value| {
        AcpDialog::new_for(
            Provider::Claude,
            &json!({
                "id": 1,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "s",
                    "toolCall": {"kind":"edit", "rawInput":raw},
                    "options": [{"optionId":"ok", "kind":"allow_once", "name":"Allow once"}]
                }
            }),
            &opts,
            false,
            &root,
        )
        .unwrap()
        .unwrap()
        .automatic
    };
    for key in ["file_path", "notebook_path"] {
        let allowed = decide(json!({(key): "src/lib.rs"})).unwrap();
        assert_eq!(allowed["outcome"]["optionId"], "ok");
        assert!(decide(json!({"path":"src/lib.rs", (key):"../outside"})).is_none());
    }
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

#[test]
fn writable_opencode_chat_grant_requires_runtime_scope() -> Result<()> {
    let (_temp, root) = crate::test_support::temp_git_repo();
    let (mut host, _) = test_host();
    host.trust_root = Some(root.clone());
    let env = ProjectCommandEnvironment::default();
    let options = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        ..test_turn(&root, &env, &options)
    };
    let load = || {
        crate::opencode_trust::chat::Scope::load(
            &root,
            crate::workflows::types::HarnessRole::ImplementMedium,
            None,
        )
    };
    load()?.grant(true)?;
    assert!(writable_opencode_scope(&turn, &host).is_err());
    host.scope = Some(load()?.authorization());
    writable_opencode_scope(&turn, &host)?;
    load()?.forget()?;
    assert!(writable_opencode_scope(&turn, &host).is_err());
    Ok(())
}
