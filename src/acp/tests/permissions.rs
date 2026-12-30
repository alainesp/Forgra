use super::*;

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

    let writable_turn = opencode_writable_turn(&root, &env, &opts);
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
        let turn = opencode_writable_turn(&root, &env, &opts);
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
    let guard = AcpGuard::new(
        "cancel_with_pending_permission_discards_its_reply",
        c.provider,
        turn.read_only,
        s.trace(),
    );
    let script = async {
        boot(&mut s, "session/new").await;
        let msg = s
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        let cost = json!({"sessionUpdate":"usage_update","size":1000,"used":50,"cost":{"currency":"USD","amount":0.20}});
        update(&mut s, cost.clone()).await;
        update(&mut s, cost).await;
        permission(&mut s, 7).await;
        let (_, answer) = questions.recv().await.unwrap();
        token.cancel();
        let cancel = s
            .expect_read("session/cancel", |msg| msg["method"] == "session/cancel")
            .await;
        assert_eq!(cancel["params"]["sessionId"], "s");
        s.send(json!({"id":msg["id"],"result":{"stopReason":"cancelled"}}))
            .await
            .unwrap();
        answer
    };
    let (result, late) = guard
        .run(
            run_connected(&mut c, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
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
    let guard = AcpGuard::new(
        "live_usage_keeps_permission_arguments_and_later_results_on_their_own_models",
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
        server
            .expect_read("response id=60", |msg| msg["id"] == 60)
            .await;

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
        server
            .expect_read("response id=61", |msg| msg["id"] == 61)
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
    assert_eq!(result.usage.tool_calls, 1);
    assert_eq!(result.usage.tokens_read, 0);
    assert_eq!(result.usage.tokens_written, 0);
    assert_eq!(result.request_usage.len(), 1);
}

#[test]
fn launch_flags_follow_approval_policy_and_read_only_intent() {
    // Auto (and the omitted default) resolves to provider-native Auto for
    // Antigravity writable launches, which selects the sandbox flag.
    for policy in [None, Some(ApprovalPolicy::Auto)] {
        let options = HarnessOptions {
            approval_policy: policy,
            ..Default::default()
        };
        for read_only in [false, true] {
            assert_eq!(command_args(read_only, &options), ["acp", "--sandbox"]);
        }
    }
    let options = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    for read_only in [false, true] {
        assert_eq!(
            command_args(read_only, &options),
            ["acp", "--dangerously-skip-permissions"]
        );
    }
}

#[test]
fn opencode_read_only_shell_uses_one_time_grants_for_inspection() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let request = |policy: EffectiveApproval, kind: &str, raw: Value| {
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
        AcpDialog::new_for(Provider::OpenCode, &msg, policy, true, &root)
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
            EffectiveApproval::LocalAuto,
            "execute",
            json!({"command":command, "cwd":root}),
        );
        assert_eq!(dialog.automatic, selected("once"), "{command}");
        let dialog = request(
            EffectiveApproval::FullAccess,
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
            request(EffectiveApproval::LocalAuto, "execute", raw.clone()).automatic,
            selected("reject"),
            "{raw}"
        );
        assert_eq!(
            request(EffectiveApproval::FullAccess, "execute", raw).automatic,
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
            request(EffectiveApproval::LocalAuto, "execute", raw.clone()).automatic,
            None,
            "{raw}"
        );
        assert_eq!(
            request(EffectiveApproval::FullAccess, "execute", raw).automatic,
            selected("once")
        );
    }
    for kind in ["edit", "delete", "move"] {
        assert_eq!(
            request(EffectiveApproval::LocalAuto, kind, json!({})).automatic,
            selected("reject")
        );
        // Read-only edit denial sits above every FullAccess branch.
        assert_eq!(
            request(EffectiveApproval::FullAccess, kind, json!({})).automatic,
            selected("reject")
        );
        assert_eq!(
            request(EffectiveApproval::LocalAuto, kind, json!({})).automatic,
            selected("reject")
        );
    }
    // Local Auto (the former conservative evaluator) auto-allows the
    // positively classified inspection command.
    let local = request(
        EffectiveApproval::LocalAuto,
        "execute",
        json!({"command":"git diff"}),
    );
    assert_eq!(local.automatic, selected("once"));
    let destructive = request(
        EffectiveApproval::LocalAuto,
        "execute",
        json!({"command":"git reset --hard"}),
    );
    assert_eq!(destructive.automatic, selected("reject"));
    // Provider-native escalations still open the one-time question.
    let native = request(
        EffectiveApproval::ProviderAuto,
        "execute",
        json!({"command":"git diff"}),
    );
    assert_eq!(native.automatic, None);
    assert_eq!(native.question.options.len(), 2);
    assert_eq!(
        Some(native.reply_permission(1).unwrap()),
        selected("reject")
    );
}

#[test]
fn opencode_read_only_full_access_approves_every_request_with_one_time_grants() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let request = |tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(
            Provider::OpenCode,
            &msg,
            EffectiveApproval::FullAccess,
            true,
            &root,
        )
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
        let expected = if matches!(tool["kind"].as_str(), Some("edit" | "delete" | "move")) {
            selected("reject")
        } else {
            selected("once")
        };
        assert_eq!(dialog.automatic, expected, "{tool}");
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
    let request = |tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(
            Provider::OpenCode,
            &msg,
            EffectiveApproval::FullAccess,
            true,
            &root,
        )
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
fn writable_opencode_and_antigravity_never_select_persistent_grants() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let request = |provider, read_only, tool: Value, choices: Value| {
        let msg = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(
            provider,
            &msg,
            EffectiveApproval::FullAccess,
            read_only,
            &root,
        )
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
        // Persistent grants are stripped uniformly; an always-only offer
        // leaves no usable option, so the dialog cancels instead.
        assert_eq!(
            request(provider, read_only, tool.clone(), json!([always.clone()])).automatic,
            cancelled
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
    let reply = |policy: EffectiveApproval, read_only, tool: &Value, choices: &[Value]| {
        let request = json!({
            "method": "session/request_permission",
            "params": {"toolCall": tool, "options": choices}
        });
        AcpDialog::new_for(Provider::Antigravity, &request, policy, read_only, &root)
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
            EffectiveApproval::ProviderAuto,
            EffectiveApproval::LocalAuto,
            EffectiveApproval::FullAccess,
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
            reply(EffectiveApproval::LocalAuto, true, &tool, &choices),
            expected,
            "{command}"
        );
        assert_eq!(
            reply(EffectiveApproval::FullAccess, false, &tool, &choices),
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
        assert_eq!(
            reply(EffectiveApproval::LocalAuto, false, action, &choices),
            None
        );
        assert_eq!(
            reply(EffectiveApproval::FullAccess, false, action, &choices),
            selected("one")
        );
    }
    assert_eq!(
        reply(
            EffectiveApproval::LocalAuto,
            true,
            &conflicting_edit,
            &[once.clone(), reject.clone()]
        ),
        selected("deny")
    );
    let both = [always.clone(), once];
    for read_only in [false, true] {
        assert_eq!(
            reply(EffectiveApproval::FullAccess, read_only, &edit, &both),
            if read_only {
                Some(json!({"outcome":{"outcome":"cancelled"}}))
            } else {
                selected("one")
            }
        );
        assert_eq!(
            reply(EffectiveApproval::ProviderAuto, read_only, &tool, &both),
            None
        );
        assert_eq!(
            reply(EffectiveApproval::LocalAuto, read_only, &tool, &both),
            selected("one")
        );
        assert_eq!(
            reply(EffectiveApproval::LocalAuto, read_only, &build, &both),
            None
        );
        assert_eq!(
            reply(
                EffectiveApproval::LocalAuto,
                read_only,
                &tool,
                std::slice::from_ref(&always)
            ),
            Some(json!({"outcome":{"outcome":"cancelled"}}))
        );
    }
    for policy in [
        EffectiveApproval::ProviderAuto,
        EffectiveApproval::LocalAuto,
        EffectiveApproval::FullAccess,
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
        reply(EffectiveApproval::FullAccess, true, &tool, &[reject_always]),
        Some(json!({"outcome":{"outcome":"cancelled"}}))
    );
}

#[test]
fn claude_auto_checks_every_spelling_of_the_edit_path() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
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
            EffectiveApproval::LocalAuto,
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

#[tokio::test]
async fn undecided_permission_waits_for_the_selected_answer() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut questions) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "undecided_permission_waits_for_the_selected_answer",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        for (id, expected) in [(70_u64, "once"), (71_u64, "deny")] {
            server
                .send(json!({
                    "id": id,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": "s",
                        "toolCall": {
                            "kind": "execute",
                            "rawInput": {"command": "cargo check", "cwd": root}
                        },
                        "options": [
                            {"name": "Allow once", "optionId": "once", "kind": "allow_once"},
                            {"name": "Reject", "optionId": "deny", "kind": "reject_once"}
                        ]
                    }
                }))
                .await
                .unwrap();
            let (question_id, answer) = questions.recv().await.unwrap();
            assert_eq!(question_id, json!(id));
            assert!(
                tokio::time::timeout(Duration::from_millis(250), server.read())
                    .await
                    .is_err(),
                "permission answered before the user selected an option"
            );
            answer
                .send(json!({"outcome": {"outcome": "selected", "optionId": expected}}))
                .unwrap();
            let reply = server
                .expect_read("permission response", |msg| msg["id"] == id)
                .await;
            assert_eq!(
                reply["result"],
                json!({"outcome": {"outcome": "selected", "optionId": expected}})
            );
        }
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    result.unwrap();
}

#[tokio::test]
async fn automatic_permission_replies_without_a_user_question() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    let (mut host, mut questions) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::Auto),
        ..Default::default()
    };
    let turn = test_turn(&root, &env, &opts);
    let guard = AcpGuard::new(
        "automatic_permission_replies_without_a_user_question",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        boot(&mut server, "session/new").await;
        let prompt = server
            .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
            .await;
        server
            .send(json!({
                "id": 72,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "s",
                    "toolCall": {
                        "kind": "execute",
                        "rawInput": {"command": "git status --short", "cwd": root}
                    },
                    "options": [
                        {"name": "Allow once", "optionId": "once", "kind": "allow_once"},
                        {"name": "Reject", "optionId": "deny", "kind": "reject_once"}
                    ]
                }
            }))
            .await
            .unwrap();
        let reply = server
            .expect_read("automatic permission response", |msg| msg["id"] == 72)
            .await;
        assert_eq!(
            reply["result"],
            json!({"outcome": {"outcome": "selected", "optionId": "once"}})
        );
        assert!(
            questions.try_recv().is_err(),
            "automatic permission opened a user question"
        );
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script,
        )
        .await;
    result.unwrap();
}
