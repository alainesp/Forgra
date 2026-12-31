use super::*;

#[tokio::test]
async fn auto_answer_uses_recommended_choice_and_falls_back_on_schema_failure() {
    let schema = json!({
        "type":"object",
        "properties":{
            "mode":{
                "title":"Mode",
                "oneOf":[
                    {"title":"Alpha","const":"a","recommended":true},
                    {"title":"Beta","const":"b"}
                ]
            }
        }
    });
    let dialog = form_dialog(&schema);
    let mut auto = Vec::new();
    let result = dialog
        .auto_answer_only(|q, a| {
            auto.push((q.question.clone(), a.answer.clone()));
            Ok(())
        })
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"mode":"a"}}))
    );
    assert_eq!(auto.len(), 1);
    assert!(auto[0].0.contains("Mode"));

    let invalid_schema = json!({
        "type":"object",
        "properties":{
            "tags":{
                "title":"Tags",
                "type":"array",
                "maxItems":1,
                "items":{
                    "oneOf":[
                        {"title":"One","const":"one","recommended":true},
                        {"title":"Two","const":"two","isRecommended":true}
                    ]
                }
            }
        }
    });
    let mut auto = Vec::new();
    let paused = form_dialog(&invalid_schema)
        .auto_answer_only(|q, a| {
            auto.push((q.question.clone(), a.answer.clone()));
            Ok(())
        })
        .await
        .unwrap();
    assert!(paused.is_none());
    assert!(auto.is_empty());
}

#[tokio::test]
async fn mixed_choices_keep_typed_values_and_root_definitions() {
    let schema = json!({
        "type":"object",
        "$defs":{
            "count":{"type":"integer","minimum":1},
            "disabled":{"const":false,"title":"Disabled"},
            "answer":{"$anchor":"answer","title":"Preset","const":42},
            "alias":{"$ref":"#answer"},
            "preset":{"anyOf":[{"$ref":"#/$defs/alias"},{"type":"string"}]}
        },
        "properties":{
            "count":{"oneOf":[{"$ref":"#/$defs/disabled"},{"$ref":"#/$defs/count"}]},
            "extra":{"$ref":"#/$defs/count"},
            "preset":{"$ref":"#/$defs/preset"}
        },
        "required":["count","preset"]
    });
    let dialog = form_dialog(&schema);
    let mut steps = [
        ("Other", "0"),
        ("Other", "7"),
        ("Other", "5"),
        ("Preset", ""),
    ]
    .into_iter();
    let reply = dialog
        .interact(|q| {
            let (action, notes) = steps.next().expect("unexpected prompt");
            let index = q.options.iter().position(|o| o.label == action).unwrap();
            std::future::ready(Ok(live_answer(index, notes)))
        })
        .await
        .unwrap();
    assert!(steps.next().is_none());
    let values = json!({"count":7,"extra":5,"preset":42});
    let accepted = validate_form_answer(&schema, values.clone()).unwrap();
    assert_eq!(accepted, json!({"action":"accept","content":values}));
    assert!(matches!(reply, DialogAnswer::Reply(v) if v == accepted));
}

#[tokio::test]
async fn whole_form_retries_invalid_json_and_schema_errors_with_local_references() {
    let schema = json!({
        "definitions":{"answer":{"type":"object","required":["note"],"properties":{"note":{"type":"string"}}}},
        "$ref":"#/definitions/answer"
    });
    let dialog = form_dialog(&schema);
    let mut answers = ["{", "{}", r#"{"note":"hello"}"#].into_iter().enumerate();
    let result = dialog
        .interact(|q| {
            let (attempt, text) = answers.next().expect("unexpected retry");
            assert_eq!(q.options[0].label, "Other");
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                    other_index: Some(0),
                    multi: false,
                }
            );
            assert_eq!(q.question.contains("Form validation failed"), attempt > 0);
            std::future::ready(Ok(live_answer(0, text)))
        })
        .await
        .unwrap();
    assert!(answers.next().is_none());
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"note":"hello"}}))
    );
    for (index, action) in [(1, "decline"), (2, "cancel")] {
        let result = form_dialog(&json!({"type":"object","properties":{}}))
            .interact(|_| std::future::ready(Ok(live_answer(index, ""))))
            .await
            .unwrap();
        assert!(matches!(result, DialogAnswer::Reply(v) if v == json!({"action":action})));
    }
}

#[test]
fn queued_form_exchanges_preserve_field_identity_choices_and_secrets() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "mode":{"description":"Which mode?", "enum":["a","b"],"enumNames":["Alpha (recommended)","Beta"]},
            "note":{"type":"string","title":"Why?"}
        }
    }));
    let id = dialog.queued_form_identity().unwrap();
    let pending = id.form_events(None);
    let restored: crate::user_questions::ExplainIdentity =
        serde_json::from_value(serde_json::to_value(&id).unwrap()).unwrap();
    let completed = restored.form_events(Some(
        &json!({"action":"accept","content":{"mode":"a","note":"  Line\n\n界"}}),
    ));
    assert_eq!(completed.len(), 2);
    for (before, after) in pending.iter().zip(&completed) {
        assert!(before.body().is_empty());
        assert_eq!(before.item_id(), after.item_id());
    }
    assert_eq!(
        completed[0].body(),
        "> **Model** Which mode?\n>\n> **You** Alpha\n"
    );
    assert!(completed[1].body().contains("> **You**   Line\n>\n> 界"));
    let private = form_dialog(
        &json!({"type":"object","properties":{"value":{"type":"string","writeOnly":true}}}),
    );
    let events = private
        .queued_form_identity()
        .unwrap()
        .form_events(Some(&json!({"content":{"value":"private-text"}})));
    assert!(events[0].body().contains("[REDACTED]"));
    assert!(
        !crate::artifacts::encode_transcript_event(&events[0])
            .unwrap()
            .contains("private-text")
    );
}

#[test]
fn queued_form_exchanges_use_provider_companions_and_referenced_labels() {
    let id = plan_question_dialog(|_| {}).queued_form_identity().unwrap();
    let answer = id.form_events(Some(&json!({"content":{"q1_other":"my choice"}})));
    assert_eq!(answer.len(), 1);
    assert!(answer[0].body().contains("> **You** my choice"));

    let schema = json!({
        "type":"object","required":["mode"],
        "$defs":{"choice":{"type":"string","enum":["a","b"],"enumNames":["Alpha","Beta"]}},
        "properties":{
            "mode":{"$ref":"#/$defs/choice","description":"Mode?"},
            "mode_custom":{"type":"string"},
            "tags":{"type":"array","items":{"$ref":"#/$defs/choice"}},
            "tags_custom":{"type":"string"}
        }
    });
    let id = opencode_dialog(&schema, None)
        .queued_form_identity()
        .unwrap();
    assert_eq!(id.form_events(None).len(), 2);
    let answer = id.form_events(Some(&json!({"content":{
        "mode":"a","mode_custom":"custom","tags":["b"],"tags_custom":"extra"
    }})));
    assert_eq!(answer[0].body(), "> **Model** Mode?\n>\n> **You** custom\n");
    assert!(answer[1].body().contains("> **You** Beta  \n> extra"));
    let answer = id.form_events(Some(&json!({"content":{"mode":"b"}})));
    assert!(answer[0].body().contains("> **You** Beta"));
    assert_eq!(answer[1].status(), Some("unanswered"));
}

#[tokio::test]
async fn opencode_form_exchange_checks_message_and_description_before_retries() {
    for (message, description) in [("Enter password", "Value?"), ("Configure", "Password?")] {
        let schema = json!({"type":"object","properties":{
            "value":{"type":"string","description":description,"enum":["a","b"]},
            "value_custom":{"type":"string","minLength":5}
        }});
        let dialog = opencode_dialog(&schema, Some(message));
        let id = dialog.queued_form_identity().unwrap();
        let reply = json!({"content":{"value_custom":"orchid"}});
        let events = id.form_events(Some(&reply));
        assert_eq!(events.len(), 1);
        assert!(events[0].body().contains("[REDACTED]"));
        assert!(
            !crate::artifacts::encode_transcript_event(&events[0])
                .unwrap()
                .contains("orchid")
        );
        let rejected = id.rejected_form_events("Configure", &json!({"value_custom":"bad"}));
        assert!(rejected[0].body().contains("[REDACTED]"));
        assert!(
            !crate::artifacts::encode_transcript_event(&rejected[0])
                .unwrap()
                .contains("\"bad\"")
        );
        let mut retry = false;
        dialog
            .interact(|q| {
                let id = q.explain.unwrap();
                assert!(id.secret);
                assert_eq!(id.decision.as_deref(), Some(description));
                assert_eq!(id.retry, retry);
                let notes = if retry { "orchid" } else { "bad" };
                retry = true;
                std::future::ready(Ok(live_answer(2, notes)))
            })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn acp_form_transcript_sensitivity_covers_password_and_write_only_fields() {
    for (field, secret) in [
        (json!({"type":"string","format":"password"}), true),
        (json!({"type":"string","writeOnly":true}), true),
        (json!({"type":"string"}), false),
    ] {
        let schema = json!({"type":"object","properties":{"value":field}});
        for dialog in [form_dialog(&schema), opencode_dialog(&schema, None)] {
            let result = dialog
                .interact(|q| {
                    assert!(matches!(
                        q.kind,
                        crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion { .. }
                    ));
                    assert_eq!(q.explain.unwrap().secret, secret);
                    std::future::ready(Ok(live_answer(0, "orchid")))
                })
                .await
                .unwrap();
            assert!(matches!(result, DialogAnswer::Reply(v) if v["content"]["value"] == "orchid"));
        }
    }
}

#[tokio::test]
async fn acp_question_preserves_model_choices_and_requires_nonblank_other() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["q1"] =
            json!({"title":"Choose", "enum":[42,false], "enumNames":["Skip","Decline"]});
    });
    for (index, expected) in [
        (0, json!({"q1":42})),
        (1, json!({"q1":false})),
        (2, json!({"q1_other":"custom"})),
    ] {
        let mut attempts = 0;
        let result = dialog
            .interact(|q| {
                attempts += 1;
                assert_eq!(
                    q.options
                        .iter()
                        .map(|o| o.label.as_str())
                        .collect::<Vec<_>>(),
                    ["Skip", "Decline", "Other"]
                );
                let notes = if attempts == 1 { " " } else { " custom " };
                std::future::ready(Ok(live_answer(index, notes)))
            })
            .await
            .unwrap();
        assert_eq!(attempts, if index == 2 { 2 } else { 1 });
        assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":expected})));
    }
    for index in 3..=5 {
        let result = dialog
            .interact(|_| std::future::ready(Ok(live_answer(index, ""))))
            .await;
        assert!(result.is_err());
    }
}

#[tokio::test]
async fn general_form_requires_every_optional_field_without_skip_actions() {
    let schema = json!({
        "type": "object",
        "properties": {
            "a_choice": {"title": "Choose", "type": "string", "enum": ["a", "b"]},
            "b_text": {"title": "Note", "type": "string"}
        }
    });
    let dialog = form_dialog(&schema);
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            let labels = q
                .options
                .iter()
                .map(|option| option.label.clone())
                .collect::<Vec<_>>();
            assert!(!labels.iter().any(|label| label == "Skip"), "{labels:?}");
            assert!(
                !labels.iter().any(|label| label == "Cancel form"),
                "{labels:?}"
            );
            questions.push((q.question.clone(), labels));
            if q.options.iter().any(|o| o.label == "Other") {
                std::future::ready(Ok(live_answer(0, "note")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].1, ["a", "b"]);
    assert_eq!(questions[1].1, ["Other"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a_choice":"a","b_text":"note"}})));
}

#[tokio::test]
async fn general_form_accepts_only_real_choices_and_supported_other() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["q2"] = json!({"title":"Second", "enum":["yes","no"]});
        schema["properties"]["q2_other"] = json!({"type":"string"});
        schema["properties"]["extra"] = json!({"type":"string"});
        schema["required"] = json!([]);
    });
    let mut labels = Vec::new();
    let result = dialog
        .interact(|q| {
            labels.push(
                q.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>(),
            );
            if q.options
                .iter()
                .any(|o| o.label == "Other" && q.options.len() == 1)
            {
                std::future::ready(Ok(live_answer(0, "text")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(labels.len(), 5, "{labels:?}");
    assert!(labels.iter().all(|options| !options.iter().any(|label| {
        matches!(
            label.as_str(),
            "Skip" | "Cancel form" | "Enter value" | "Submit" | "Decline"
        )
    })));
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"extra":"text","q1":"1","q1_other":"text","q2":"yes","q2_other":"text"}})));
}

#[tokio::test]
async fn acp_question_pair_requiring_both_values_accepts_after_both_fields() {
    let dialog = plan_question_dialog(|schema| schema["minProperties"] = json!(2));
    let mut questions = 0;
    let result = dialog
        .interact(|q| {
            questions += 1;
            if q.options.len() == 1 && q.options[0].label == "Other" {
                assert_eq!(q.kind.other_option_index(), Some(0));
                assert!(!q.kind.is_multi_select());
                std::future::ready(Ok(live_answer(0, "details")))
            } else {
                assert_eq!(q.kind.other_option_index(), None);
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(questions, 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"q1":"1","q1_other":"details"}})));
}

#[tokio::test]
async fn acp_question_batch_reopens_only_the_invalid_answer() {
    let dialog = plan_question_dialog(|schema| {
        schema["minProperties"] = json!(3);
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
                selected_indices: Vec::new(),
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
async fn acp_unrelated_field_keeps_whole_form_and_accepts_after_final_field() {
    let dialog = plan_question_dialog(|schema| {
        schema["properties"]["project"] = json!({"type":"string"});
    });
    let mut prompts = vec![];
    let result = dialog
        .interact(|q| {
            prompts.push(q.question.clone());
            assert!(q.kind.is_acp_question());
            if q.question.contains("(project,") {
                std::future::ready(Ok(live_answer(0, "Forgra")))
            } else if q.options.len() == 1 && q.options[0].label == "Other" {
                std::future::ready(Ok(live_answer(0, "details")))
            } else {
                std::future::ready(Ok(live_answer(0, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(prompts.len(), 3);
    assert!(prompts.iter().all(|p| !p.contains("Review")));
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
            json!({"action":"accept","content":{"project":"Forgra","q1":"1","q1_other":"details"}})));
}

#[tokio::test]
async fn acp_question_batch_answers_all_pairs_in_numbered_order() {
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
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(count, 10);
    let mut expected = json!({});
    for n in 1..=10 {
        expected[format!("q{n}")] = json!("yes");
    }
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":expected})));
}

#[tokio::test]
async fn form_preserves_ids_choice_values_types_and_answers_every_field() {
    let d=AcpDialog::new(&json!({"id":4,"method":"elicitation/create","params":{"sessionId":"s","message":"Configure","requestedSchema":{"type":"object","properties":{"enabled":{"type":"boolean"},"mode":{"type":"string","oneOf":[{"const":"a","title":"Choice A"}]},"optional":{"type":"string"}},"required":["enabled","mode"]}}}),&HarnessOptions::default(),false,Utf8Path::new(".")).unwrap().unwrap();
    let result = d
        .interact(|q| async move {
            let options = q
                .options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>();
            assert!(!options.contains(&"Skip"), "{options:?}");
            if options == ["Other"] {
                Ok(live_answer(0, "optional value"))
            } else {
                Ok(live_answer(0, ""))
            }
        })
        .await
        .unwrap();
    assert!(
        matches!(result,DialogAnswer::Reply(v) if v==json!({"action":"accept","content":{"enabled":true,"mode":"a","optional":"optional value"}}))
    );
}

#[test]
fn antigravity_combined_acp_choices_resolve_to_the_advertised_variant() {
    let session = Session {
        provider: None,
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: ".".into(),
        images: None,
        commands: Value::Null,
        copilot: None,
        writable_agent: None,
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
async fn whole_form_constraint_returns_to_offending_property_with_previous_answers() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {
            "mode": {"type": "string"},
            "note": {"type": "string"}
        },
        "allOf": [{
            "properties": {"mode": {"const": "valid"}},
            "required": ["mode"]
        }]
    }));
    let mut steps = [
        ("mode", "invalid", false),
        ("note", "kept", false),
        ("mode", "valid", true),
    ]
    .into_iter();
    let result = dialog
        .interact(|q| {
            let (field, answer, retry) = steps.next().expect("unexpected prompt");
            let identity = q.explain.as_ref().unwrap();
            assert_eq!(identity.decision.as_deref(), Some(field));
            assert_eq!(identity.retry, retry);
            assert_eq!(q.question.contains("Form validation failed"), retry);
            std::future::ready(Ok(live_answer(0, answer)))
        })
        .await
        .unwrap();
    assert!(steps.next().is_none());
    assert!(matches!(
        result,
        DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"mode":"valid","note":"kept"}})
    ));
}

#[tokio::test]
async fn whole_form_root_constraint_returns_to_first_field_with_message() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {"note": {"type": "string"}},
        "not": {"properties": {"note": {"const": "invalid"}}, "required": ["note"]}
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                if n == 1 {
                    assert!(!q.explain.as_ref().unwrap().retry);
                    assert!(
                        q.question.contains("Form validation failed"),
                        "{}",
                        q.question
                    );
                    Ok(live_answer(0, "valid"))
                } else {
                    assert_eq!(q.options.len(), 1);
                    assert_eq!(q.options[0].label, "Other");
                    Ok(live_answer(0, "invalid"))
                }
            }
        })
        .await
        .unwrap();
    assert!(matches!(
        result,
        DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"note":"valid"}})
    ));
}

#[tokio::test(start_paused = true)]
async fn opencode_idle_ignores_completed_interview_prompt() {
    let (mut client, mut server) = wires();
    client.provider = Provider::OpenCode;
    let (mut host, _) = test_host();
    host.continuation = Some("next question".into());
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    let turn = opencode_writable_turn(Utf8Path::new("."), &env, &opts);
    let script = async {
        let first = opencode_writable_boot(&mut server).await;
        let mut call =
            json!({"sessionUpdate":"tool_call_update","toolCallId":"old","status":"completed"});
        update(&mut server, call.clone()).await;
        call["status"] = json!("running");
        finish(&mut server, &first, Value::Null).await;
        let second = server.read().await.unwrap();
        assert_eq!(second["method"], "session/prompt");
        for prompt in [&second, &first, &first, &first] {
            tokio::time::sleep(Duration::from_secs(300)).await;
            update(
                &mut server,
                json!({"sessionUpdate":"agent_message_chunk","promptId":prompt["id"]}),
            )
            .await;
            update(&mut server, call.clone()).await;
        }
        let start = tokio::time::Instant::now();
        assert_eq!(server.read().await.unwrap()["method"], "session/cancel");
        assert_eq!(start.elapsed(), Duration::from_secs(300));
    };
    let (result, ()) = tokio::join!(
        run_connected(&mut client, turn, &mut host, Duration::ZERO),
        script
    );
    assert!(result.err().unwrap().is::<Stalled>());
    assert!(host.events.iter().any(|e| e.body().contains("10 minutes")));
}

#[tokio::test]
async fn opencode_choice_question_promotes_field_header_and_omits_form_chrome() {
    let schema = json!({"type":"object","properties":{
        "read_limits":{
            "type":"string",
            "title":" How to read\n limits ",
            "description":"Choose how limits are reported.",
            "oneOf":[{"title":"Status bar","const":"status"},{"title":"Report","const":"report"}]
        },
        "read_limits_custom":{"type":"string"}
    },"required":["read_limits"]});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut seen = None;
    let result = dialog
        .interact(|q| {
            seen = Some(q);
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    let q = seen.unwrap();
    let labels = q
        .options
        .iter()
        .map(|o| o.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        q.kind,
        crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: labels.iter().position(|label| *label == "Other"),
            multi: false,
        }
    );
    assert_eq!(
        q.question,
        "How to read limits\nChoose how limits are reported."
    );
    assert!(!q.question.contains("Questions"), "{}", q.question);
    assert!(!q.question.contains("1 / 1"), "{}", q.question);
    assert!(!q.question.contains("(required)"), "{}", q.question);
    assert_eq!(labels, ["Status bar", "Report", "Other"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"read_limits":"status"}})));
}

#[tokio::test]
async fn opencode_choice_batch_shows_progress_only_when_multiple_fields() {
    let schema = json!({"type":"object","properties":{
        "first":{"type":"string","title":"First","description":"First description","enum":["A","B"]},
        "second":{"type":"string","title":"Second","description":"Second description","enum":["X","Y"]}
    },"required":["first","second"]});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            questions.push(q);
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(
        questions[0].question,
        "First\nQuestion 1 of 2\nFirst description"
    );
    assert_eq!(
        questions[1].question,
        "Second\nQuestion 2 of 2\nSecond description"
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"first":"A","second":"X"}})));
}

#[tokio::test]
async fn opencode_choice_question_title_and_body_fallbacks() {
    async fn first_question(schema: &Value, message: Option<&str>) -> HarnessUserQuestion {
        let dialog = opencode_dialog(schema, message);
        let mut seen = None;
        let result = dialog
            .interact(|q| {
                seen = Some(q);
                std::future::ready(Ok(live_answer(0, "")))
            })
            .await
            .unwrap();
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"scope":"a"}}))
        );
        seen.unwrap()
    }
    let schema = |field: Value| json!({"type":"object","properties":{"scope":field,"scope_custom":{"type":"string"}}});
    let cases = [
        (
            schema(json!({"type":"string","description":"Pick a scope","enum":["a"]})),
            Some("Choose a scope"),
            "Choose a scope\nPick a scope",
        ),
        (
            schema(json!({"type":"string","title":"Scope","enum":["a"]})),
            Some("Choose a scope"),
            "Scope\nChoose a scope",
        ),
        (schema(json!({"type":"string","enum":["a"]})), None, "scope"),
        (
            schema(json!({"type":"string","title":"Scope","enum":["a"]})),
            Some("Scope"),
            "Scope",
        ),
        (
            schema(json!({"type":"string","title":"Scope","description":"Scope","enum":["a"]})),
            Some("Choose a scope"),
            "Scope",
        ),
    ];
    for (schema, message, expected) in cases {
        assert_eq!(
            first_question(&schema, message).await.question,
            expected,
            "{schema} {message:?}"
        );
    }
}

#[tokio::test]
async fn opencode_generic_form_hints_typed_fields_and_keeps_validation_guidance() {
    let schema = json!({"type":"object","properties":{
        "count":{
            "type":"number",
            "title":"Count",
            "description":"How many entries?"
        },
        "mode":{
            "type":"string",
            "title":"Mode",
            "description":"Pick a mode",
            "oneOf":[{"title":"Fast","const":"fast"}]
        }
    },"required":["count","mode"]});
    let dialog = opencode_dialog(&schema, Some("Configure"));
    let mut prompts = Vec::new();
    let mut count_attempts = 0;
    let result = dialog
        .interact(|q| {
            if q.options.iter().any(|o| o.label == "Submit") {
                return std::future::ready(Ok(live_answer(0, "")));
            }
            let prompt = q.question.clone();
            prompts.push(prompt.clone());
            if prompt.starts_with("Count\n") {
                count_attempts += 1;
                let notes = if count_attempts == 1 { "invalid" } else { "7" };
                return std::future::ready(Ok(live_answer(0, notes)));
            }
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(
        prompts[0],
        "Count\nQuestion 1 of 2\nHow many entries?\nEnter a JSON number (required)."
    );
    assert_eq!(
        prompts[1],
        format!(
            "{}\nEnter a value matching {}.",
            prompts[0], schema["properties"]["count"]
        )
    );
    assert_eq!(prompts[2], "Mode\nQuestion 2 of 2\nPick a mode");
    for prompt in &prompts {
        assert!(!prompt.contains("(count,"), "{prompt}");
        assert!(!prompt.contains("(mode,"), "{prompt}");
        assert!(!prompt.contains(", required"), "{prompt}");
        assert!(
            !prompt.lines().next().unwrap().contains("(required)"),
            "{prompt}"
        );
    }
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"count":7,"mode":"fast"}})));
}

#[tokio::test]
async fn opencode_whole_form_without_properties_keeps_json_body_and_fallback_title() {
    let schema = json!({"type":"object","properties":{}});
    let pretty = serde_json::to_string_pretty(&schema).unwrap();
    for (message, title) in [
        (Some("Configure"), "Configure"),
        (None, "OpenCode needs input"),
    ] {
        let dialog = opencode_dialog(&schema, message);
        let mut seen = None;
        let result = dialog
            .interact(|q| {
                seen = Some(q);
                std::future::ready(Ok(live_answer(0, "{}")))
            })
            .await
            .unwrap();
        let q = seen.unwrap();
        assert_eq!(
            q.kind,
            crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(0),
                multi: false,
            }
        );
        assert_eq!(
            q.question,
            format!("{title}\nSupply the form as JSON in the answer notes.\n{pretty}")
        );
        assert_eq!(
            q.options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["Other"]
        );
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{}}))
        );
    }
}

#[tokio::test]
async fn antigravity_generic_form_keeps_its_existing_prompt_format() {
    let schema = json!({"type":"object","properties":{
        "project":{"type":"string","title":"Project","description":"Project name"}
    },"required":["project"]});
    let dialog = form_dialog(&schema);
    let mut seen = None;
    let result = dialog
        .interact(|q| {
            seen = Some(q);
            std::future::ready(Ok(live_answer(0, "Forgra")))
        })
        .await
        .unwrap();
    let q = seen.unwrap();
    assert_eq!(
        q.kind,
        crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
            other_index: Some(0),
            multi: false,
        }
    );
    assert_eq!(
        q.question,
        "Configure\nProject (project, string, required)\nProject name"
    );
    assert_eq!(
        q.options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        ["Other"]
    );
    assert!(
        matches!(result, DialogAnswer::Reply(v) if v == json!({"action":"accept","content":{"project":"Forgra"}}))
    );
}

#[tokio::test]
async fn opencode_optional_choices_show_only_real_answers_and_supported_other() {
    let schema = json!({"type":"object","properties":{
        "a":{
            "type":"string",
            "enum":["Skip","Cancel form","Submit"]
        },
        "a_custom":{"type":"string"},
        "b":{"type":"string","enum":["Only"]}
    }});
    let dialog = opencode_dialog(&schema, Some("Questions"));
    let mut questions = Vec::new();
    let result = dialog
        .interact(|q| {
            let labels = q
                .options
                .iter()
                .map(|o| o.label.clone())
                .collect::<Vec<_>>();
            questions.push((q.kind, labels));
            std::future::ready(Ok(live_answer(0, "")))
        })
        .await
        .unwrap();
    assert_eq!(questions.len(), 2);
    assert_eq!(
        questions[0],
        (
            crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: Some(3),
                multi: false,
            },
            vec!["Skip", "Cancel form", "Submit", "Other"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        )
    );
    assert_eq!(
        questions[1],
        (
            crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: None,
                multi: false,
            },
            vec!["Only".to_owned()]
        )
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"Skip","b":"Only"}})));
}

#[tokio::test]
async fn opencode_field_validation_failure_stays_on_field_and_retains_earlier_answer() {
    let schema = json!({"type":"object","properties":{
        "a":{"type":"string","enum":["A"]},
        "b":{"type":"array","items":{"type":"string","enum":["B"]},"minItems":1},
        "b_custom":{"type":"string","maxLength":3}
    },"required":["a","b"]});
    let dialog = opencode_dialog(&schema, Some("Configure"));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, ""))),
                1 => std::future::ready(Ok(multi_live_answer(&[0], Some("toolong")))),
                2 => {
                    assert!(q.question.contains("Choose a value allowed by this field."));
                    std::future::ready(Ok(multi_live_answer(&[0], Some("ok"))))
                }
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"A","b":["B"],"b_custom":"ok"}})));
}

#[tokio::test]
async fn generic_form_real_choice_named_like_an_action_is_not_filtered_or_rewritten() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "choice":{"type":"string","oneOf":[
                {"const":"skip","title":"Skip"},
                {"const":"cancel","title":"Cancel form"},
                {"const":"submit","title":"Submit"}
            ]}
        }
    }));
    let mut labels = Vec::new();
    let result = dialog
        .interact(|q| {
            labels = q.options.iter().map(|o| o.label.clone()).collect();
            assert_eq!(q.kind.other_option_index(), None);
            let index = q
                .options
                .iter()
                .position(|o| o.label == "Cancel form")
                .unwrap();
            std::future::ready(Ok(live_answer(index, "")))
        })
        .await
        .unwrap();
    assert_eq!(labels, ["Skip", "Cancel form", "Submit"]);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"choice":"cancel"}})));
}

#[tokio::test]
async fn generic_form_typed_value_validation_retains_previous_fields() {
    let dialog = form_dialog(&json!({
        "type":"object",
        "properties":{
            "a":{"type":"string","title":"A"},
            "b":{"type":"integer","title":"B"}
        }
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, "first"))),
                1 => std::future::ready(Ok(live_answer(0, "not-json"))),
                2 => {
                    assert!(q.question.contains("Enter a value matching"));
                    std::future::ready(Ok(live_answer(0, "7")))
                }
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"a":"first","b":7}})));
}

#[tokio::test]
async fn generic_form_whole_object_invalid_json_stays_in_editor_unless_valid() {
    let dialog = form_dialog(&json!({"type":"object","properties":{}}));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["Other"]
            );
            assert_eq!(
                q.kind,
                crate::harness_adapters::HarnessQuestionKind::AcpFormQuestion {
                    other_index: Some(0),
                    multi: false,
                }
            );
            match step {
                0 => std::future::ready(Ok(live_answer(0, "{invalid"))),
                1 => std::future::ready(Ok(live_answer(0, r#"{"ok":true}"#))),
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"ok":true}})));
}

#[tokio::test]
async fn generic_form_accepts_json_array_for_string_list_property() {
    let dialog = form_dialog(&json!({
        "type": "object",
        "properties": {
            "tags": {"type": "array", "items": {"type": "string"}, "title": "Tags"}
        }
    }));
    let step = std::sync::atomic::AtomicUsize::new(0);
    let result = dialog
        .interact(|q| {
            assert_eq!(
                q.options
                    .iter()
                    .map(|o| o.label.as_str())
                    .collect::<Vec<_>>(),
                ["Other"]
            );
            let step = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match step {
                0 => std::future::ready(Ok(live_answer(0, "not json"))),
                1 => std::future::ready(Ok(live_answer(0, r#"["one","two"]"#))),
                _ => panic!("unexpected prompt"),
            }
        })
        .await
        .unwrap();
    assert_eq!(step.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"tags":["one","two"]}})));
}

#[tokio::test]
async fn opencode_draft_restoration_exposes_previous_choices() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let schema = json!({
        "type": "object",
        "properties": {
            "multi": {"type": "array", "items": {"type": "string", "enum": ["X", "Y"]}},
            "multi_custom": {"type": "string"},
            "single": {"type": "string", "enum": ["A", "B"]}
        },
        "required": ["multi", "single"]
    });
    let mut dialog = opencode_dialog(&schema, Some("Configure"));
    dialog
        .bind_form(Some(&root.join("session.json")), &root, "s", Some(7))
        .unwrap();
    dialog
        .interact(|q| {
            if q.kind.is_multi_select() {
                std::future::ready(Ok(multi_live_answer(&[1], None)))
            } else {
                std::future::ready(Ok(live_answer(1, "")))
            }
        })
        .await
        .unwrap();
    let mut restored = Vec::new();
    let result = dialog
        .interact(|q| {
            restored.push((
                q.restored_indices.clone(),
                q.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>(),
            ));
            if q.kind.is_multi_select() {
                std::future::ready(Ok(multi_live_answer(&[1], None)))
            } else {
                std::future::ready(Ok(live_answer(1, "")))
            }
        })
        .await
        .unwrap();
    assert_eq!(
        restored,
        [
            (
                vec![1],
                vec!["X".to_owned(), "Y".to_owned(), "Other".to_owned()]
            ),
            (vec![1], vec!["A".to_owned(), "B".to_owned()]),
        ]
    );
    assert!(matches!(result, DialogAnswer::Reply(v) if v ==
        json!({"action":"accept","content":{"multi":["Y"],"single":"B"}})));
}

#[test]
fn opencode_question_kind_round_trips_and_legacy_acp_question_stays_readable() {
    let kind = crate::harness_adapters::HarnessQuestionKind::AcpOpenCodeQuestion {
        other_index: Some(2),
        multi: false,
    };
    let encoded = serde_json::to_value(kind).unwrap();
    assert_eq!(
        serde_json::from_value::<crate::harness_adapters::HarnessQuestionKind>(encoded).unwrap(),
        kind
    );
    let legacy = json!({"acp_question":{"other_index":1}});
    assert_eq!(
        serde_json::from_value::<crate::harness_adapters::HarnessQuestionKind>(legacy.clone())
            .unwrap(),
        crate::harness_adapters::HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false
        }
    );
    assert_eq!(
        serde_json::to_value(crate::harness_adapters::HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        })
        .unwrap(),
        legacy
    );
    let question = HarnessUserQuestion {
        explain: None,
        question: "How to read limits\nChoose a limit source.".into(),
        options: vec![crate::workflows::types::UserQuestionOption {
            label: "Other".into(),
            description: "Write a custom answer".into(),
            recommended: false,
        }],
        kind,
        restored_indices: Vec::new(),
    };
    let encoded = serde_json::to_value(&question).unwrap();
    assert_eq!(
        serde_json::from_value::<HarnessUserQuestion>(encoded).unwrap(),
        question
    );
}

#[tokio::test]
async fn root_constraint_reviews_second_field() {
    let schema = json!({"type":"object","properties":{"a":{"type":"string","enum":["A","B"]},"b":{"type":"string","enum":["A","B"]}},"required":["a","b"],"not":{"properties":{"b":{"const":"A"}},"required":["b"]}});
    for dialog in [
        form_dialog(&schema),
        opencode_dialog(&schema, Some("Configure")),
    ] {
        let mut answers = [0, 0, 2, 1].into_iter();
        let result = dialog
            .interact(|_| std::future::ready(Ok(live_answer(answers.next().unwrap(), ""))))
            .await
            .unwrap();
        assert!(
            matches!(result, DialogAnswer::Reply(v) if v["content"] == json!({"a":"A","b":"B"}))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn opencode_interview_older_cost_does_not_replace_latest_balance() {
    let (_temp, root) = crate::test_support::temp_utf8_dir();
    let path = root.join("interview.json");
    let env = ProjectCommandEnvironment::default();
    let opts = HarnessOptions::default();
    for resume in [false, true] {
        let (mut client, mut server) = wires();
        client.provider = Provider::OpenCode;
        let (mut host, _) = test_host();
        if !resume {
            host.continuation = Some("next question".into());
        }
        let mut turn = opencode_writable_turn(&root, &env, &opts);
        turn.resume = resume;
        turn.session_file = Some(&path);
        let script = async {
            let first = if resume {
                let init = server
                    .expect_read("initialize", |msg| msg["method"] == "initialize")
                    .await;
                server.send(json!({"id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})).await.unwrap();
                let open = server
                    .expect_read("session/load", |msg| msg["method"] == "session/load")
                    .await;
                opencode_open_reply(&mut server, &open).await;
                server
                    .expect_read("session/prompt", |msg| msg["method"] == "session/prompt")
                    .await
            } else {
                opencode_writable_boot(&mut server).await
            };
            if resume {
                update(&mut server, opencode_usd_update(1.0, 50, 100)).await;
                finish(&mut server, &first, Value::Null).await;
            } else {
                let mut early = opencode_usd_update(0.25, 10, 100);
                early["promptId"] = first["id"].clone();
                update(&mut server, early.clone()).await;
                finish(&mut server, &first, Value::Null).await;
                let second = server.read().await.unwrap();
                assert_eq!(second["method"], "session/prompt");
                let mut latest = opencode_usd_update(0.75, 40, 100);
                latest["promptId"] = second["id"].clone();
                update(&mut server, latest).await;
                early["usage"]["inputTokens"] = json!(25);
                update(&mut server, early).await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"agent_message_chunk","promptId":first["id"]}),
                )
                .await;
                update(
                    &mut server,
                    json!({"sessionUpdate":"tool_call","_meta":{"opencode/child-session":{"id":"c"}}}),
                )
                .await;
                finish(&mut server, &second, Value::Null).await;
            }
        };
        let (result, ()) = tokio::join!(
            run_connected(&mut client, turn, &mut host, Duration::from_secs(10)),
            script
        );
        let outcome = result.unwrap();
        if !resume {
            assert_eq!(outcome.request_usage[0].input_tokens, 25);
            assert_eq!(outcome.request_usage[1].input_tokens, 10);
        }
        assert_eq!(
            outcome.request_usage[0]
                .reported_turn_usd
                .as_ref()
                .and_then(|n| n.as_f64()),
            Some(if resume { 0.25 } else { 0.75 })
        );
        assert_eq!(
            read_json::<Session>(&path).unwrap().last_session_usd,
            Some(if resume { 1.0 } else { 0.75 })
        );
    }
}
