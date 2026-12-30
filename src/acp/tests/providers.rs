use super::*;

fn opened_claude(turn: &Turn<'_>) -> (Session, bool, Resolution) {
    let session = serde_json::from_value(json!({
        "provider": "claude", "session_id": "s", "cwd": turn.cwd
    }))
    .unwrap();
    (session, false, turn.approval.clone())
}

#[tokio::test(start_paused = true)]
async fn claude_idle_cancels_without_sending_a_second_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::Claude;
    client.claude_scope = Some("inspect");
    let (mut host, _) = test_host();
    host.idle_timeout = Some(Duration::from_secs(30));
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = test_turn(Utf8Path::new("."), &env, &opts);
    let opened = opened_claude(&turn);
    let script = async {
        assert_eq!(server.read().await.unwrap()["method"], "session/prompt");
        assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
    };
    let (result, ()) = tokio::join!(
        run_connected_with_session(&mut client, turn, &mut host, Duration::ZERO, Some(opened)),
        script
    );
    assert!(result.err().unwrap().to_string().contains("fresh session"));
    assert!(host.recoveries.is_empty());
}

#[test]
fn claude_scope_maps_roles_directly_without_trust_grants() {
    use crate::workflows::types::HarnessRole::{ImplementMedium, ReviewHigh, WorkflowAsk};
    let (_temp, root) = crate::test_support::temp_git_repo();
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let manual = HarnessOptions::default();
    let full = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let review = test_turn(&root, &env, &manual);
    let full_review = test_turn(&root, &env, &full);
    let default_chat = Turn {
        read_only: false,
        ..test_turn(&root, &env, &full)
    };
    host.role_override = Some(ReviewHigh);
    assert_eq!(claude::scope(&review, &host), "review");
    assert_eq!(claude::scope(&full_review, &host), "review");
    host.role_override = Some(ImplementMedium);
    assert_eq!(claude::scope(&default_chat, &host), "write");
    host.role_override = Some(WorkflowAsk);
    assert_eq!(claude::scope(&review, &host), "research");
}

#[tokio::test]
async fn opencode_resolves_display_model_and_resets_default_effort() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("DeepSeek V4.1 Flash Free".into()),
        effort: Some("default".into()),
        ..Default::default()
    };
    let turn = test_turn(&root, &env, &opts);
    let config = |model: &str, effort: &str| {
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"opencode/other","name":"Other"},
                {"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":effort,"options":[
                {"value":"default","name":"Default"},
                {"value":"high","name":"High"}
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
        config: config("opencode/other", "high"),
        commands: Value::Null,
        images: Some(false),
        copilot: None,
        writable_agent: None,
    };
    let guard = AcpGuard::new(
        "opencode_resolves_display_model_and_resets_default_effort",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        let model = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        assert_eq!(model["params"]["configId"], "model");
        assert_eq!(
            model["params"]["value"],
            "opencode/deepseek-v4.1-flash-free"
        );
        server
            .send(json!({
                "id": model["id"],
                "result": {"configOptions": config("opencode/deepseek-v4.1-flash-free", "high")}
            }))
            .await
            .unwrap();
        let effort = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        assert_eq!(effort["params"]["configId"], "effort");
        assert_eq!(effort["params"]["value"], "default");
        server
            .send(json!({
                "id": effort["id"],
                "result": {"configOptions": config("opencode/deepseek-v4.1-flash-free", "default")}
            }))
            .await
            .unwrap();
    };
    let mut updates = Vec::new();
    let (result, ()) = guard
        .run(
            client.configure_opencode_session(&turn, &mut session, &mut updates),
            script,
        )
        .await;
    result.unwrap();
    assert_eq!(
        session.current_value("model"),
        Some("opencode/deepseek-v4.1-flash-free")
    );
    assert_eq!(session.current_value("thought_level"), Some("default"));
}

#[tokio::test]
async fn opencode_effort_discovery_learns_each_offered_model_and_deletes_session() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str| {
        let mut options = vec![json!({
            "id": "model",
            "category": "model",
            "currentValue": model,
            "options": [
                {"value": "p/one", "name": "One"},
                {"value": "p/two", "name": "Two"},
                {"value": "p/plain", "name": "Plain"}
            ]
        })];
        let efforts = match model {
            "p/one" => Some(json!([
                {"value": "low", "name": "Low"},
                {"value": "default", "name": "Default"}
            ])),
            "p/two" => Some(json!([
                {"value": "none", "name": "None"},
                {"value": "low", "name": "Low"},
                {"value": "default", "name": "Default"}
            ])),
            _ => None,
        };
        if let Some(efforts) = efforts {
            options.push(json!({
                "id": "effort",
                "category": "thought_level",
                "currentValue": "default",
                "options": efforts
            }));
        }
        Value::Array(options)
    };
    let models = vec![
        "p/one".to_owned(),
        "p/two".to_owned(),
        "p/plain".to_owned(),
        "missing".to_owned(),
    ];
    let guard = AcpGuard::new(
        "opencode_effort_discovery_learns_each_offered_model_and_deletes_session",
        client.provider,
        false,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one")}
            }))
            .await
            .unwrap();
        for model in ["p/one", "p/two", "p/plain"] {
            let select = server
                .expect_read("session/set_config_option", |msg| {
                    msg["method"] == "session/set_config_option"
                })
                .await;
            assert_eq!(select["params"]["sessionId"], "probe");
            assert_eq!(select["params"]["configId"], "model");
            assert_eq!(select["params"]["value"], model);
            server
                .send(json!({
                    "id": select["id"],
                    "result": {"configOptions": config(model)}
                }))
                .await
                .unwrap();
        }
        let delete = server
            .expect_read("session/delete", |msg| msg["method"] == "session/delete")
            .await;
        assert_eq!(delete["params"]["sessionId"], "probe");
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = guard
        .run(
            probe_opencode_model_efforts(&mut client, &root, &models),
            script,
        )
        .await;
    let efforts = result.unwrap();
    assert_eq!(efforts["p/one"], ["low"]);
    assert_eq!(efforts["p/two"], ["none", "low"]);
    assert!(efforts["p/plain"].is_empty());
    assert!(!efforts.contains_key("missing"));
}

#[tokio::test]
async fn opencode_effort_discovery_continues_after_per_model_failures() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str| {
        let efforts = match model {
            "p/one" => json!([{"value":"low","name":"Low"},{"value":"default","name":"Default"}]),
            "p/two" => json!([{"value":"high","name":"High"},{"value":"default","name":"Default"}]),
            _ => json!([{"value":"default","name":"Default"}]),
        };
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"p/one","name":"One"},
                {"value":"p/bad","name":"Bad"},
                {"value":"p/no-config","name":"No Config"},
                {"value":"p/two","name":"Two"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":"default","options":efforts}
        ])
    };
    let models = vec![
        "p/one".to_owned(),
        "p/bad".to_owned(),
        "p/no-config".to_owned(),
        "p/two".to_owned(),
    ];
    let guard = AcpGuard::new(
        "opencode_effort_discovery_continues_after_per_model_failures",
        client.provider,
        false,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one")}
            }))
            .await
            .unwrap();
        for model in ["p/one", "p/bad", "p/no-config", "p/two"] {
            let select = server
                .expect_read("session/set_config_option", |msg| {
                    msg["method"] == "session/set_config_option"
                })
                .await;
            assert_eq!(select["params"]["value"], model);
            match model {
                "p/bad" => server
                    .send(json!({
                        "id": select["id"],
                        "error": {"code": -32603, "message": "model selection failed"}
                    }))
                    .await
                    .unwrap(),
                "p/no-config" => server
                    .send(json!({"id": select["id"], "result": {}}))
                    .await
                    .unwrap(),
                _ => server
                    .send(json!({
                        "id": select["id"],
                        "result": {"configOptions": config(model)}
                    }))
                    .await
                    .unwrap(),
            }
        }
        let delete = server
            .expect_read("session/delete", |msg| msg["method"] == "session/delete")
            .await;
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = guard
        .run(
            probe_opencode_model_efforts_outcome(&mut client, &root, &models),
            script,
        )
        .await;
    let probe = result.unwrap();
    assert_eq!(probe.discovery.efforts["p/one"], ["low"]);
    assert_eq!(probe.discovery.efforts["p/two"], ["high"]);
    assert!(!probe.discovery.efforts.contains_key("p/bad"));
    assert!(!probe.discovery.efforts.contains_key("p/no-config"));
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/bad") && warning.contains("model selection failed")),
        "{:?}",
        probe.discovery.warnings
    );
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/no-config")
                && warning.contains("omitted config options")),
        "{:?}",
        probe.discovery.warnings
    );
}

#[tokio::test]
async fn opencode_effort_discovery_rejects_unconfirmed_model_selection() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (_tmp, root) = crate::test_support::temp_utf8_dir();
    let config = |model: &str, effort: &str| {
        json!([
            {"id":"model","category":"model","currentValue":model,"options":[
                {"value":"p/one","name":"One"},
                {"value":"p/two","name":"Two"}
            ]},
            {"id":"effort","category":"thought_level","currentValue":"default","options":[
                {"value":effort,"name":effort},
                {"value":"default","name":"Default"}
            ]}
        ])
    };
    let models = vec!["p/one".to_owned(), "p/two".to_owned()];
    let guard = AcpGuard::new(
        "opencode_effort_discovery_rejects_unconfirmed_model_selection",
        client.provider,
        false,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config("p/one", "low")}
            }))
            .await
            .unwrap();
        let first = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        assert_eq!(first["params"]["value"], "p/one");
        server
            .send(json!({
                "id": first["id"],
                "result": {"configOptions": config("p/one", "low")}
            }))
            .await
            .unwrap();
        let second = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        assert_eq!(second["params"]["value"], "p/two");
        server
            .send(json!({
                "id": second["id"],
                "result": {"configOptions": config("p/one", "high")}
            }))
            .await
            .unwrap();
        let delete = server
            .expect_read("session/delete", |msg| msg["method"] == "session/delete")
            .await;
        server
            .send(json!({"id": delete["id"], "result": {}}))
            .await
            .unwrap();
    };
    let (result, ()) = guard
        .run(
            probe_opencode_model_efforts_outcome(&mut client, &root, &models),
            script,
        )
        .await;
    let probe = result.unwrap();
    assert_eq!(probe.discovery.efforts["p/one"], ["low"]);
    assert!(!probe.discovery.efforts.contains_key("p/two"));
    assert!(
        probe
            .discovery
            .warnings
            .iter()
            .any(|warning| warning.contains("p/two") && warning.contains("did not confirm")),
        "{:?}",
        probe.discovery.warnings
    );
}

#[tokio::test]
async fn opencode_effort_discovery_reports_session_delete_failure() {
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
    let guard = AcpGuard::new(
        "opencode_effort_discovery_reports_session_delete_failure",
        client.provider,
        false,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id": init["id"], "result": {"protocolVersion": 1}}))
            .await
            .unwrap();
        let new = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server
            .send(json!({
                "id": new["id"],
                "result": {"sessionId": "probe", "configOptions": config}
            }))
            .await
            .unwrap();
        let select = server
            .expect_read("session/set_config_option", |msg| {
                msg["method"] == "session/set_config_option"
            })
            .await;
        server
            .send(json!({
                "id": select["id"],
                "result": {"configOptions": config}
            }))
            .await
            .unwrap();
        let delete = server
            .expect_read("session/delete", |msg| msg["method"] == "session/delete")
            .await;
        server
            .send(json!({
                "id": delete["id"],
                "error": {"code": -32603, "message": "delete failed"}
            }))
            .await
            .unwrap();
    };
    let (result, ()) = guard
        .run(
            probe_opencode_model_efforts(&mut client, &root, &models),
            script,
        )
        .await;
    let error = format!("{:#}", result.unwrap_err());
    assert!(
        error.contains("deleting OpenCode discovery session"),
        "{error}"
    );
    assert!(error.contains("delete failed"), "{error}");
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
    let rejected = "Antigravity did not confirm thought_level";
    let cases = [
        (
            true,
            true,
            Some("Gemini Neon"),
            Some("High"),
            false,
            vec![neon, "high"],
            Some(rejected),
        ),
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
    ];
    let retry = (true, true, None, None, false, vec![], None);
    for (provider_defaults, case) in cases
        .into_iter()
        .map(|case| (false, case))
        .chain([(true, retry)])
    {
        let (has_neon, has_high, explicit_model, explicit_effort, resume, selections, error) = case;
        let (mut client, mut server) = wires();
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let path = root.join("acp.json");
        if resume {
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
                    config: json!([model(true), effort(true)]),
                    images: None,
                    copilot: None,
                    writable_agent: None,
                },
            )
            .unwrap();
        }
        let (mut host, _) = test_host();
        host.provider_defaults = provider_defaults;
        let opts = HarnessOptions {
            model: explicit_model.map(str::to_owned),
            effort: explicit_effort.map(str::to_owned),
            ..Default::default()
        };
        let env = ProjectCommandEnvironment::default();
        let turn = Turn {
            prompt: "hello",
            session_file: Some(&path),
            resume,
            ..test_turn(&root, &env, &opts)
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
                .send(json!({"id":open["id"], "result":{"sessionId":"s","modes":{"currentModeId":"default","availableModes":[{"id":"default"}]},"configOptions":config}}))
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
                    if error != Some(rejected) {
                        config[1]["currentValue"] = json!(value);
                    }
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
            if expected == rejected {
                for detail in ["Gemini Neon", "High", "Settings"] {
                    assert!(message.contains(detail), "{message}");
                }
            }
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
async fn antigravity_open_sets_advertised_model_then_effort_and_default_mode() {
    let (mut client, mut server) = wires();
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("Gemini 4 Neon".into()),
        effort: Some("XHigh".into()),
        ..Default::default()
    };
    let turn = Turn {
        read_only: false,
        prompt: "hello",
        ..test_turn(&root, &env, &opts)
    };
    let config_options = json!([
        {
            "id": "model",
            "category": "model",
            "currentValue": "claude-opus",
            "options": [
                {"group": "models", "name": "Models", "options": [
                    {"value": "claude-opus", "name": "Claude Opus"},
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"}
                ]}
            ]
        },
        {
            "id": "mode",
            "category": "mode",
            "currentValue": "plan",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "plan", "name": "Plan"}
            ]
        }
    ]);
    let session = Session {
        provider: None,
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: config_options.clone(),
        commands: json!([{"name": "/compact", "description": "Compact context"}]),
        images: Some(true),
        copilot: None,
        writable_agent: None,
    };
    assert_eq!(
        session.select_option_entries("model").unwrap(),
        vec![
            ("Claude Opus".into(), "claude-opus".into()),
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
        updated[0]["currentValue"] = json!("gemini-4-neon");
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
        assert_eq!(mode["params"]["value"], "default");
        updated[1]["currentValue"] = json!("default");
        server
            .send(json!({"id":mode["id"], "result":{"configOptions":updated}}))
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
    assert_eq!(host.first_model.as_deref(), Some("gemini-4-neon"));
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
        Some("Gemini 4 Neon")
    );
    assert_eq!(host.snapshots.last(), Some(&outcome.request_usage));
}

#[test]
fn antigravity_saved_neon_aliases_resolve_across_rollout_states() {
    let session = |options: Value| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        copilot: None,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": "other", "options": options}]),
    };

    let new_only = session(json!([
        {"value": "opaque-high", "name": "Gemini Neon (High)"},
        {"value": "opaque-low", "name": "Gemini Neon (Low)"},
        {"value": "helium-high", "name": "Gemini Helium (High)"}
    ]));
    for requested in ["Gemini 4 Neon", "gemini-4-neon", "Gemini Neon"] {
        assert_eq!(
            new_only
                .provider_model_selection(Some(requested), None, true)
                .unwrap(),
            (Some("opaque-high".into()), None),
            "{requested}"
        );
    }
    assert_eq!(
        new_only
            .provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("opaque-low".into()), None)
    );

    let legacy_only = session(json!([
        {"value": "legacy-high", "name": "Gemini 4 Neon (High)"},
        {"value": "legacy-low", "name": "Gemini 4 Neon (Low)"}
    ]));
    for requested in ["Gemini Neon", "Gemini 4 Neon", "gemini-4-neon"] {
        assert_eq!(
            legacy_only
                .provider_model_selection(Some(requested), None, true)
                .unwrap(),
            (Some("legacy-high".into()), None),
            "{requested}"
        );
    }
    assert_eq!(
        legacy_only
            .provider_model_selection(Some("Gemini Neon"), Some("Low"), true)
            .unwrap(),
        (Some("legacy-low".into()), None)
    );

    let both = session(json!([
        {"value": "legacy-high", "name": "Gemini 4 Neon (High)"},
        {"value": "legacy-low", "name": "Gemini 4 Neon (Low)"},
        {"value": "new-high", "name": "Gemini Neon (High)"},
        {"value": "new-low", "name": "Gemini Neon (Low)"}
    ]));
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Neon"), None, true)
            .unwrap(),
        (Some("new-high".into()), None)
    );
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("new-low".into()), None)
    );

    let both_with_family_ids = session(json!([
        {"value": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"},
        {"value": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)"},
        {"value": "new-high", "name": "Gemini Neon (High)"},
        {"value": "new-low", "name": "Gemini Neon (Low)"}
    ]));
    assert_eq!(
        both_with_family_ids
            .provider_model_selection(Some("Gemini Neon"), None, true)
            .unwrap(),
        (Some("new-high".into()), None)
    );
    assert_eq!(
        both_with_family_ids
            .provider_model_selection(Some("Gemini 4 Neon"), Some("Low"), true)
            .unwrap(),
        (Some("new-low".into()), None)
    );

    let neither = session(json!([
        {"value": "helium-high", "name": "Gemini Helium (High)"},
        {"value": "custom", "name": "Custom Model"}
    ]));
    assert_eq!(
        neither
            .provider_model_selection(Some("Gemini 4 Neon"), None, true)
            .unwrap(),
        (Some("Gemini 4 Neon".into()), None)
    );
    assert_eq!(
        neither
            .provider_model_selection(Some("gemini-4-neon"), None, true)
            .unwrap(),
        (Some("gemini-4-neon".into()), None)
    );
    assert_eq!(
        neither
            .provider_model_selection(Some("Gemini 4 Hydrogen"), None, true)
            .unwrap(),
        (Some("Gemini 4 Hydrogen".into()), None)
    );
}

#[test]
fn antigravity_changes_model_treats_family_aliases_as_unchanged() {
    let session = |current: &str, label: &str| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        copilot: None,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": current, "options": [
            {"value": current, "name": label}
        ]}]),
    };
    let canonical = session("neon-high", "Gemini Neon (High)");
    for requested in [
        "Gemini Neon",
        "Gemini 4 Neon",
        "gemini-4-neon",
        "gemini-4-neon-high",
        "neon-high",
        "Gemini Neon (High)",
    ] {
        assert!(!canonical.changes_model(Some(requested)), "{requested}");
    }
    for requested in [
        "Gemini Helium",
        "Gemini Hydrogen",
        "Orchestrator (Neon)",
        "Custom",
    ] {
        assert!(canonical.changes_model(Some(requested)), "{requested}");
    }
    let legacy = session("gemini-4-neon-high", "Gemini 4 Neon (High)");
    assert!(!legacy.changes_model(Some("Gemini Neon")));
    assert!(!legacy.changes_model(Some("gemini-4-neon")));
    assert!(legacy.changes_model(Some("Gemini Helium")));
}

#[test]
fn antigravity_saved_hydrogen_never_selects_helium() {
    let session = |options: Value| Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        copilot: None,
        writable_agent: None,
        config: json!([{"id": "model", "currentValue": "other", "options": options}]),
    };
    let helium_only = session(json!([
        {"value": "opaque-helium-high", "name": "Gemini Helium (High)"},
        {"value": "opaque-helium-low", "name": "Gemini Helium (Low)"}
    ]));
    for requested in ["Gemini 4 Hydrogen", "Gemini Hydrogen", "gemini-4-hydrogen"] {
        let (model, effort) = helium_only
            .provider_model_selection(Some(requested), None, true)
            .unwrap();
        assert_eq!(model.as_deref(), Some(requested), "{requested}");
        assert_eq!(effort, None);
    }
    let both = session(json!([
        {"value": "helium-high", "name": "Gemini Helium (High)"},
        {"value": "hydrogen-high", "name": "Gemini Hydrogen (High)"},
        {"value": "hydrogen-low", "name": "Gemini Hydrogen (Low)"}
    ]));
    assert_eq!(
        both.provider_model_selection(Some("Gemini 4 Hydrogen"), None, true)
            .unwrap(),
        (Some("hydrogen-high".into()), None)
    );
}

#[tokio::test]
async fn opencode_multiselect_custom_review_and_draft() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let schema = json!({"type":"object","properties":{
        "a":{"type":"array","items":{"type":"string","enum":["A","B"]},"minItems":1},
        "a_custom":{"type":"string"},
        "b":{"type":"string","oneOf":[{"title":"Yes","const":"yes"}]},
        "b_custom":{"type":"string"}
    },"required":["a"]});
    let mut d = form_dialog(&schema);
    d.opencode = true;
    d.bind_form(Some(&root.join("session.json")), &root, "s", Some(7))
        .unwrap();
    let mut first = true;
    let reply = d
        .interact(|q| {
            if q.kind.is_multi_select() {
                assert!(first);
                first = false;
                assert_eq!(
                    q.kind,
                    crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                        other_index: Some(2),
                        multi: true,
                    }
                );
                assert_eq!(
                    q.options
                        .iter()
                        .map(|o| o.label.as_str())
                        .collect::<Vec<_>>(),
                    ["A", "B", "Other"]
                );
                std::future::ready(Ok(multi_live_answer(&[0, 1], Some("extra"))))
            } else {
                assert_eq!(
                    q.kind,
                    crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                        other_index: Some(1),
                        multi: false,
                    }
                );
                std::future::ready(Ok(live_answer(1, "replace")))
            }
        })
        .await
        .unwrap();
    let DialogAnswer::Reply(v) = reply else {
        panic!()
    };
    assert_eq!(
        v["content"],
        json!({"a":["A","B"],"a_custom":"extra","b_custom":"replace"})
    );
    assert_eq!(
        read_json::<Value>(d.draft.as_ref().unwrap()).unwrap(),
        v["content"]
    );
    let interrupted = d
        .interact(|q| {
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["A", "B", "Other"]
            );
            assert!(q.question.contains("extra"));
            std::future::ready(Err(anyhow::anyhow!("interrupted")))
        })
        .await;
    assert!(interrupted.is_err());
    d.bind_form(Some(&root.join("session.json")), &root, "s", Some(8))
        .unwrap();
    assert!(!d.draft.unwrap().exists());
}

#[tokio::test]
async fn opencode_multiselect_collects_checked_indices_and_custom_text_in_one_answer() {
    let schema = json!({"type":"object","properties":{
        "pick":{"type":"array","items":{"type":"string","enum":["A","B","C"]},"minItems":1},
        "pick_custom":{"type":"string"}
    },"required":["pick"]});
    let dialog = opencode_dialog(&schema, Some("Pick"));
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                    other_index: Some(3),
                    multi: true,
                }
            );
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["A", "B", "C", "Other"]
            );
            std::future::ready(Ok(multi_live_answer(&[2, 0], Some("custom"))))
        })
        .await
        .unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"pick":["C","A"],"pick_custom":"custom"}})));
}

#[tokio::test]
async fn opencode_fallback_uses_custom_companion_as_parent_other() {
    let schema = json!({
        "type": "object",
        "properties": {
            "count": {"type": "number", "title": "Count"},
            "scope": {"type": "string", "title": "Scope", "enum": ["alpha", "beta"]},
            "scope_custom": {"type": "string"}
        },
        "required": ["scope"]
    });
    for (choice, notes, expected) in [
        (0, "", json!({"count": 7, "scope": "alpha"})),
        (
            2,
            "custom",
            json!({"count": 7, "scope": "alpha", "scope_custom": "custom"}),
        ),
    ] {
        let dialog = opencode_dialog(&schema, Some("Configure"));
        let mut prompts = Vec::new();
        let result = dialog
            .interact(|q| {
                let labels = q
                    .options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>();
                prompts.push((q.question.clone(), labels.clone(), q.kind));
                if q.question.starts_with("Count\n") {
                    std::future::ready(Ok(live_answer(0, "7")))
                } else {
                    std::future::ready(Ok(live_answer(choice, notes)))
                }
            })
            .await
            .unwrap();
        assert_eq!(prompts.len(), 2, "{prompts:?}");
        assert!(
            prompts
                .iter()
                .all(|(question, _, _)| !question.starts_with("scope_custom")
                    && !question.contains("scope_custom"))
        );
        assert_eq!(prompts[1].1, ["alpha", "beta", "Other"]);
        assert_eq!(prompts[1].2.other_option_index(), Some(2));
        assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":expected})));
    }
}

#[test]
fn opencode_concurrent_catalog_writers_preserve_confirmed_empty_variants() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for id in ["provider/one", "provider/two"] {
            let root = &root;
            let barrier = &barrier;
            scope.spawn(move||{
                let mut config=json!([{"category":"model","currentValue":id,"options":[{"name":"One","value":"provider/one"},{"name":"Two","value":"provider/two"}]}]);
                if id=="provider/two"{config.as_array_mut().unwrap().push(json!({"category":"thought_level","currentValue":"high","options":[{"value":"high","name":"High"}]}));}
                let session=Session{provider:Some(Provider::OpenCode.harness_kind()),session_id:id.into(),completed_compaction_ids:Default::default(),last_session_usd:None, opencode_context: None,cwd:root.clone(),config,commands:Value::Null,images:None,copilot: None, writable_agent: None};
                barrier.wait();
                crate::harness_catalog::persist_acp_session_catalog(root,&session).unwrap();
            });
        }
    });
    let (catalog, warning) = crate::harness_catalog::load_tui_model_catalog(&root);
    assert!(warning.is_none());
    let entry = catalog.harness(Provider::OpenCode.harness_kind());
    assert_eq!(entry.discovered_effort_models.len(), 2);
    assert!(
        entry
            .models
            .iter()
            .find(|m| m.value == "provider/one")
            .unwrap()
            .efforts
            .is_empty()
    );
    assert_eq!(
        entry
            .models
            .iter()
            .find(|m| m.value == "provider/two")
            .unwrap()
            .efforts,
        ["high"]
    );
}

#[tokio::test]
async fn opencode_unadvertised_agent_is_rejected_before_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _rx) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        opencode_agent: Some("absent".into()),
        ..Default::default()
    };
    let turn = opencode_writable_turn(Utf8Path::new("."), &env, &opts);
    let guard = AcpGuard::new(
        "opencode_unadvertised_agent_is_rejected_before_prompt",
        client.provider,
        turn.read_only,
        server.trace(),
    );
    let script = async {
        let init = server
            .expect_read("initialize", |msg| msg["method"] == "initialize")
            .await;
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .await
            .unwrap();
        let open = server
            .expect_read("session/new", |msg| msg["method"] == "session/new")
            .await;
        server.send(json!({"id":open["id"],"result":{"sessionId":"s","configOptions":[
            {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]}
        ]}})).await.unwrap();
    };
    let (result, ()) = guard
        .run(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(3)),
            script,
        )
        .await;
    assert!(result.err().unwrap().to_string().contains("absent"));
}

#[tokio::test(start_paused = true)]
async fn opencode_settlement_confirms_exact_before_or_after_response() {
    for report_after in [false, true] {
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
            let prompt = opencode_writable_boot(&mut server).await;
            let report = opencode_usd_update(0.20, 420, 1000);
            if report_after {
                finish(
                    &mut server,
                    &prompt,
                    json!({"inputTokens":10,"outputTokens":4}),
                )
                .await;
                update(&mut server, report).await;
            } else {
                update(&mut server, report).await;
                finish(
                    &mut server,
                    &prompt,
                    json!({"inputTokens":10,"outputTokens":4}),
                )
                .await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        let result = result.unwrap();
        let record = &result.request_usage[0];
        assert_eq!(
            record.reported_turn_usd.as_ref().and_then(|n| n.as_f64()),
            Some(0.20),
            "report_after={report_after}"
        );
        assert!(record.reported_turn_usd_partial.is_none());
        let saved = read_json::<Session>(&path).unwrap();
        assert_eq!(saved.last_session_usd, Some(0.20));
        assert_eq!(
            saved.opencode_context,
            Some(OpenCodeContext {
                used: 420,
                capacity: Some(1000),
                model_id: "p/m".into(),
            })
        );
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_terminal_report_requires_following_activity_but_tolerates_other_updates() {
    for trailing_activity in [false, true] {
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
            let prompt = opencode_writable_boot(&mut server).await;
            if trailing_activity {
                update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}),
                )
                .await;
                finish(&mut server, &prompt, Value::Null).await;
            } else {
                finish(&mut server, &prompt, Value::Null).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late settlement"}}),
                )
                .await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"late"}]}),
                )
                .await;
                update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        let result = result.unwrap();
        let record = &result.request_usage[0];
        if trailing_activity {
            assert_eq!(
                record
                    .reported_turn_usd_partial
                    .as_ref()
                    .and_then(|n| n.as_f64()),
                Some(0.20)
            );
            assert!(record.reported_turn_usd.is_none());
            assert_eq!(read_json::<Session>(&path).unwrap().last_session_usd, None);
        } else {
            assert_eq!(
                record.reported_turn_usd.as_ref().and_then(|n| n.as_f64()),
                Some(0.20)
            );
            assert_eq!(
                read_json::<Session>(&path).unwrap().last_session_usd,
                Some(0.20)
            );
            assert_eq!(result.text, "");
            assert!(
                !host
                    .events
                    .iter()
                    .any(|event| event.body().contains("late settlement")),
                "late settlement text must not be emitted"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_context_survives_resume_but_not_load_history_or_model_change() {
    // Restored session retains its matching saved context and ignores load replay.
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    write_json(
        &path,
        &Session {
            provider: Some(Provider::OpenCode.harness_kind()),
            completed_compaction_ids: Default::default(),
            last_session_usd: Some(0.0),
            opencode_context: Some(OpenCodeContext {
                used: 420,
                capacity: Some(1000),
                model_id: "p/m".into(),
            }),
            session_id: "s".into(),
            cwd: root.clone(),
            config: json!([
                {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                {"category":"model","id":"model","currentValue":"p/m","options":[{"value":"p/m","name":"Model"}]}
            ]),
            commands: Value::Null,
            images: Some(false),
            copilot: None, writable_agent: None,
        },
    )
    .unwrap();
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let mut turn = opencode_writable_turn(&root, &env, &opts);
    turn.resume = true;
    turn.session_file = Some(&path);
    let script = async {
        let init = server.read().await.unwrap();
        server
            .send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}))
            .await
            .unwrap();
        let load = server.read().await.unwrap();
        assert_eq!(load["method"], "session/load");
        update(&mut server, opencode_usd_update(0.99, 999, 1000)).await;
        server
            .send(json!({"id":load["id"],"result":{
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
            used: 420,
            capacity: Some(1000),
        })
    );
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(
        saved.opencode_context,
        Some(OpenCodeContext {
            used: 420,
            capacity: Some(1000),
            model_id: "p/m".into(),
        })
    );

    // A confirmed model identity change clears and persists the removal.
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("acp.json");
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    {
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let mut turn = opencode_writable_turn(&root, &env, &opts);
        turn.session_file = Some(&path);
        let script = async {
            let prompt = opencode_writable_boot(&mut server).await;
            update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
            update(
                &mut server,
                json!({"sessionUpdate":"config_option_update","configOptions":[
                    {"category":"mode","id":"mode","currentValue":"build","options":[{"value":"build","name":"Build"}]},
                    {"category":"model","id":"model","currentValue":"p/n","options":[{"value":"p/m","name":"Model"},{"value":"p/n","name":"Other"}]}
                ]}),
            )
            .await;
            finish(&mut server, &prompt, Value::Null).await;
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::ZERO),
            script
        );
        result.unwrap();
        assert!(host.progress.context.is_none());
        assert_eq!(read_json::<Session>(&path).unwrap().opencode_context, None);
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_compaction_clears_saved_context() {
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
        let prompt = opencode_writable_boot(&mut server).await;
        update(&mut server, opencode_usd_update(0.20, 420, 1000)).await;
        update(
            &mut server,
            json!({"sessionUpdate":"compaction_update","status":"completed","compactionId":"compact-1"}),
        )
        .await;
        finish(&mut server, &prompt, Value::Null).await;
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    result.unwrap();
    assert!(host.progress.context.is_none());
    let saved = read_json::<Session>(&path).unwrap();
    assert_eq!(saved.opencode_context, None);
    assert!(saved.completed_compaction_ids.contains("compact-1"));
}

#[tokio::test]
async fn opencode_multiselect_keep_accepts_restored_checks_during_review() {
    let schema = json!({"type":"object","properties":{
        "a":{"type":"array","items":{"type":"string","enum":["A","B"]}},
        "b":{"type":"string","enum":["A","B"]}
    },"required":["a","b"],"not":{"properties":{"b":{"const":"A"}},"required":["b"]}});
    let mut step = 0;
    let reply = opencode_dialog(&schema, Some("Configure"))
        .interact(|q| {
            step += 1;
            std::future::ready(Ok(match step {
                1 => multi_live_answer(&[0], None),
                2 => live_answer(0, ""),
                3 => {
                    assert_eq!(q.restored_indices, [0]);
                    let id = q.explain.unwrap();
                    let keep =
                        id.submission(&q.question, "A, Keep current answer", 0, &[0, 2], None);
                    assert_eq!(keep.status(), Some("resolved"));
                    assert!(keep.body().is_empty());
                    assert_eq!(
                        id.submission(&q.question, "A", 0, &[0], None).status(),
                        Some("answered")
                    );
                    multi_live_answer(&[0, 2], None)
                }
                4 => live_answer(1, ""),
                _ => panic!("unexpected question"),
            }))
        })
        .await
        .unwrap();
    assert!(matches!(reply, DialogAnswer::Reply(v) if v["content"] == json!({"a":["A"],"b":"B"})));
}

#[tokio::test(start_paused = true)]
async fn opencode_settlement_only_after_success() {
    for (complete, close, timeout) in [(true, true, 1000), (false, true, 1000), (true, false, 40)] {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        let env = ProjectCommandEnvironment::default();
        let opts = HarnessOptions::default();
        let turn = opencode_writable_turn(&root, &env, &opts);
        let script = async move {
            let prompt = opencode_writable_boot(&mut server).await;
            if complete {
                finish(&mut server, &prompt, json!({})).await;
            }
            if !close {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_millis(timeout)),
            script
        );
        assert_eq!(result.is_ok(), complete, "{:?}", result.err());
    }
}

#[tokio::test]
async fn claude_configure_handles_effortless_haiku_and_incompatible_reset_effort() {
    // Case 1: Switching Sonnet (thought_level=medium) -> Haiku (no thought_level) with effort=None.
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    client.provider = Provider::Claude;
    client.claude_scope = Some("inspect");
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        model: Some("claude-haiku-4-5".into()),
        effort: None,
        ..Default::default()
    };
    let turn = test_turn(&root, &env, &opts);
    let initial_config = json!([
        {"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"}]},
        {"id":"model","category":"model","currentValue":"claude-sonnet-4-6","options":[
            {"value":"claude-sonnet-4-6","name":"Sonnet"},
            {"value":"claude-haiku-4-5","name":"Haiku"}
        ]},
        {"id":"thought_level","category":"thought_level","currentValue":"medium","options":[
            {"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"}
        ]}
    ]);
    let haiku_config = json!([
        {"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"}]},
        {"id":"model","category":"model","currentValue":"claude-haiku-4-5","options":[
            {"value":"claude-sonnet-4-6","name":"Sonnet"},
            {"value":"claude-haiku-4-5","name":"Haiku"}
        ]}
    ]);
    let mut session = Session {
        provider: Some(crate::workflows::types::HarnessKind::Claude),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: initial_config.clone(),
        commands: Value::Null,
        images: None,
        copilot: None,
        writable_agent: None,
    };
    let script = async {
        // Initial select_mode("default")
        let req = server.read().await.unwrap();
        assert_eq!(req["method"], "session/set_config_option");
        assert_eq!(req["params"]["configId"], "mode");
        server
            .send(json!({"id":req["id"],"result":{"configOptions":initial_config}}))
            .await
            .unwrap();
        // Model switch -> haiku_config omits thought_level
        let req = server.read().await.unwrap();
        assert_eq!(req["method"], "session/set_config_option");
        assert_eq!(req["params"]["configId"], "model");
        assert_eq!(req["params"]["value"], "claude-haiku-4-5");
        server
            .send(json!({"id":req["id"],"result":{"configOptions":haiku_config}}))
            .await
            .unwrap();
        // Final select_mode("default") — NO thought_level call attempted!
        let req = server.read().await.unwrap();
        assert_eq!(req["method"], "session/set_config_option");
        assert_eq!(req["params"]["configId"], "mode");
        server
            .send(json!({"id":req["id"],"result":{"configOptions":haiku_config}}))
            .await
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        client.configure_claude(&turn, &mut session, &Value::Null),
        script
    );
    result.expect("switching to effort-less Haiku with Automatic effort must succeed");
    assert_eq!(session.current_value("model"), Some("claude-haiku-4-5"));

    // Case 2: Switching Opus (thought_level=max) -> Sonnet (offers low/medium/high, no max) with effort=None.
    let (mut client2, mut server2) = wires();
    client2.provider = Provider::Claude;
    client2.claude_scope = Some("inspect");
    let opts2 = HarnessOptions {
        model: Some("claude-sonnet-4-6".into()),
        effort: None,
        ..Default::default()
    };
    let turn2 = test_turn(&root, &env, &opts2);
    let opus_config = json!([
        {"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"}]},
        {"id":"model","category":"model","currentValue":"claude-opus-4-6","options":[
            {"value":"claude-opus-4-6","name":"Opus"},
            {"value":"claude-sonnet-4-6","name":"Sonnet"}
        ]},
        {"id":"thought_level","category":"thought_level","currentValue":"max","options":[
            {"value":"high","name":"High"},{"value":"max","name":"Max"}
        ]}
    ]);
    let sonnet_config = json!([
        {"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"}]},
        {"id":"model","category":"model","currentValue":"claude-sonnet-4-6","options":[
            {"value":"claude-opus-4-6","name":"Opus"},
            {"value":"claude-sonnet-4-6","name":"Sonnet"}
        ]},
        {"id":"thought_level","category":"thought_level","currentValue":"medium","options":[
            {"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"}
        ]}
    ]);
    let mut session2 = Session {
        config: opus_config.clone(),
        ..session.clone()
    };
    let script2 = async {
        let req = server2.read().await.unwrap();
        assert_eq!(req["params"]["configId"], "mode");
        server2
            .send(json!({"id":req["id"],"result":{"configOptions":opus_config}}))
            .await
            .unwrap();
        let req = server2.read().await.unwrap();
        assert_eq!(req["params"]["configId"], "model");
        server2
            .send(json!({"id":req["id"],"result":{"configOptions":sonnet_config}}))
            .await
            .unwrap();
        let req = server2.read().await.unwrap();
        assert_eq!(req["params"]["configId"], "mode");
        server2
            .send(json!({"id":req["id"],"result":{"configOptions":sonnet_config}}))
            .await
            .unwrap();
    };
    let (result2, ()) = tokio::join!(
        client2.configure_claude(&turn2, &mut session2, &Value::Null),
        script2
    );
    result2.expect("incompatible reset_effort must fall back to target model default");
    assert_eq!(session2.current_value("thought_level"), Some("medium"));

    // Case 3: Explicit effort on effort-less Haiku still fails strictly.
    let (mut client3, mut server3) = wires();
    client3.provider = Provider::Claude;
    client3.claude_scope = Some("inspect");
    let opts3 = HarnessOptions {
        model: Some("claude-haiku-4-5".into()),
        effort: Some("high".into()),
        ..Default::default()
    };
    let turn3 = test_turn(&root, &env, &opts3);
    let mut session3 = Session {
        config: haiku_config.clone(),
        ..session
    };
    let script3 = async {
        let req = server3.read().await.unwrap();
        assert_eq!(req["params"]["configId"], "mode");
        server3
            .send(json!({"id":req["id"],"result":{"configOptions":haiku_config}}))
            .await
            .unwrap();
    };
    let (result3, ()) = tokio::join!(
        client3.configure_claude(&turn3, &mut session3, &Value::Null),
        script3
    );
    assert!(
        format!("{:#}", result3.unwrap_err()).contains("does not advertise effort"),
        "explicit effort on effort-less model must remain strict"
    );
}

#[tokio::test]
async fn antigravity_read_only_full_access_reports_dangerously_skip_permissions() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    client.provider = Provider::Antigravity;
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions {
        approval_policy: Some(ApprovalPolicy::FullAccess),
        ..Default::default()
    };
    let mut turn = test_turn(&root, &env, &opts);
    turn.read_only = true;
    turn.approval = Resolution::resolve(
        &opts,
        crate::harness_adapters::CodexSandboxMode::ReadOnly,
        false,
    );
    let mode_config = json!([
        {"id":"mode","category":"mode","currentValue":"default","options":[{"value":"default","name":"Default"}]}
    ]);
    let mut session = Session {
        provider: Some(crate::workflows::types::HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root.clone(),
        config: mode_config,
        commands: Value::Null,
        images: None,
        copilot: None,
        writable_agent: None,
    };
    let script = async {
        // Default mode already selected; no set_config_option RPC expected.
        let _ = &mut server;
    };
    let (result, ()) = tokio::join!(
        client.configure_mode(&turn, &mut session, &Value::Null, &[]),
        script
    );
    let approval = result.unwrap();
    assert_eq!(
        approval.provider_sandbox.as_deref(),
        Some("--dangerously-skip-permissions")
    );
}

#[tokio::test]
async fn claude_probe_model_efforts_records_empty_haiku_and_populates_sonnet_opus() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let (mut client, mut server) = wires();
    client.provider = Provider::Claude;
    client.claude_scope = Some("inspect");
    let models_option = json!([
        {"value": "claude-sonnet-4-6", "name": "Claude Sonnet 4.6"},
        {"value": "claude-haiku-4-5", "name": "Claude Haiku 4.5"},
        {"value": "claude-opus-4-6", "name": "Claude Opus 4.6"}
    ]);
    let sonnet_config = json!([
        {"id": "model", "category": "model", "currentValue": "claude-sonnet-4-6", "options": models_option},
        {"id": "thought_level", "category": "thought_level", "currentValue": "medium", "options": [
            {"value": "low", "name": "Low"},
            {"value": "medium", "name": "Medium"},
            {"value": "high", "name": "High"}
        ]}
    ]);
    let haiku_config = json!([
        {"id": "model", "category": "model", "currentValue": "claude-haiku-4-5", "options": models_option}
    ]);
    let opus_config = json!([
        {"id": "model", "category": "model", "currentValue": "claude-opus-4-6", "options": models_option},
        {"id": "thought_level", "category": "thought_level", "currentValue": "high", "options": [
            {"value": "low", "name": "Low"},
            {"value": "medium", "name": "Medium"},
            {"value": "high", "name": "High"},
            {"value": "max", "name": "Max"}
        ]}
    ]);
    let mut session = Session {
        provider: Some(crate::workflows::types::HarnessKind::Claude),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root,
        config: sonnet_config,
        commands: Value::Null,
        images: None,
        copilot: None,
        writable_agent: None,
    };
    let mut entry = session.model_catalog(&Default::default()).unwrap();
    let script = async {
        // Sonnet is already active; probe switches to Haiku then Opus.
        let req1 = server.read().await.unwrap();
        assert_eq!(req1["method"], "session/set_config_option");
        assert_eq!(req1["params"]["value"], "claude-haiku-4-5");
        server
            .send(json!({"id": req1["id"], "result": {"configOptions": haiku_config}}))
            .await
            .unwrap();
        let req2 = server.read().await.unwrap();
        assert_eq!(req2["method"], "session/set_config_option");
        assert_eq!(req2["params"]["value"], "claude-opus-4-6");
        server
            .send(json!({"id": req2["id"], "result": {"configOptions": opus_config}}))
            .await
            .unwrap();
    };
    let (res, ()) = tokio::join!(
        client.probe_claude_model_efforts(&mut session, &mut entry),
        script
    );
    res.unwrap();
    let haiku = entry
        .models
        .iter()
        .find(|m| m.value == "claude-haiku-4-5")
        .unwrap();
    assert!(haiku.efforts.is_empty(), "{haiku:?}");
    assert_eq!(haiku.default_effort, None);
    assert!(entry.discovered_effort_models.contains("claude-haiku-4-5"));
    let sonnet = entry
        .models
        .iter()
        .find(|m| m.value == "claude-sonnet-4-6")
        .unwrap();
    assert_eq!(sonnet.efforts, vec!["low", "medium", "high"]);
    assert_eq!(sonnet.default_effort.as_deref(), Some("medium"));
    let opus = entry
        .models
        .iter()
        .find(|m| m.value == "claude-opus-4-6")
        .unwrap();
    assert_eq!(opus.efforts, vec!["low", "medium", "high", "max"]);
    assert_eq!(opus.default_effort.as_deref(), Some("high"));
    // Verify Cheap preset selects Haiku with effort = None while keeping explicit efforts for Sonnet.
    let mut catalog = crate::harness_catalog::HarnessCatalog::default();
    catalog
        .harnesses
        .insert(crate::workflows::types::HarnessKind::Claude, entry);
    assert_eq!(
        crate::harness_config::claude_preset_selection(
            &catalog,
            crate::harness_config::ModelPreset::Cheap,
            crate::workflows::types::HarnessRole::ImplementLow,
        ),
        Some(("claude-haiku-4-5".to_owned(), None))
    );
    assert_eq!(
        crate::harness_config::claude_preset_selection(
            &catalog,
            crate::harness_config::ModelPreset::Cheap,
            crate::workflows::types::HarnessRole::WorkflowPlan,
        ),
        Some(("claude-sonnet-4-6".to_owned(), Some("high".to_owned())))
    );
}
