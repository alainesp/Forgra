use super::*;

pub(super) fn run_fake_acp(record_path: &OsStr) -> Result<()> {
    let model = json!({"id":"model","category":"model","type":"select","currentValue":"Gemini Probe","options":[{"name":"Gemini Probe","value":"Gemini Probe"},{"name":"Gemini 3.5 Flash","value":"Gemini 3.5 Flash"}]});
    let thinking = json!({"id":"thought_level","category":"thought_level","type":"select","currentValue":"High","options":[{"name":"High","value":"High"},{"name":"Low","value":"Low"}]});
    let settings = json!({"sessionId":"probe-acp","modes":{"availableModes":[{"id":"plan"},{"id":"default"}],"currentModeId":"default"},"configOptions":[model,thinking]});
    let mut pending = Value::Null;
    let mut held = false;
    let mut resumed = false;
    let mut plan_mode = false;
    let mut partial_edit = false;
    let mut resolving_conflict = false;
    let mut commit_message_permission = false;
    let update = |u: Value| {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"probe-acp","update":u}})
        )
    };
    let mut lines = std::io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let message: Value = serde_json::from_str(&line?)?;
        let id = &message["id"];
        let result = match message["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"resume":{}},"promptCapabilities":{"image":true}}})
            }
            Some("session/new" | "session/resume" | "session/load") => {
                resumed = message["method"] != "session/new";
                if message["method"] != "session/new"
                    && env::var_os("FORGRA_FAKE_ACP_MISSING").is_some()
                {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32001,"message":"unknown session"}})
                    );
                    continue;
                }
                if message["method"] == "session/load" {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"REPLAY"}}),
                    );
                }
                settings.clone()
            }
            Some("session/set_config_option") => settings.clone(),
            Some("session/set_mode") => {
                plan_mode = message["params"]["modeId"] == "plan";
                settings.clone()
            }
            Some("session/prompt") => {
                let prompt = message
                    .pointer("/params/prompt/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let prompt_args = ["acp-prompt".to_owned()];
                record_fake_harness_invocation(record_path, "agy", &prompt_args, prompt, "")?;
                if prompt.contains("probe agy interactive session")
                    || prompt.contains("FORGRA_ACP_PERMISSION")
                {
                    let total = if resumed { 0.32 } else { 0.20 };
                    let cost = json!({"sessionUpdate":"usage_update","size":1000,"used":400,"cost":{"currency":"USD","amount":total}});
                    update(cost.clone());
                    update(cost);
                }
                if held {
                    held = false;
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"steered"}}),
                    );
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":pending,"result":{"stopReason":"end_turn"}})
                    );
                }
                let schema = prompt
                    .rsplit_once("\n\nRespond with JSON matching this schema:\n")
                    .and_then(|(_, schema)| schema_title_from_json_text(schema));
                if prompt.contains("FORGRA_ACP_PLANNING_QUESTION") && schema.is_none() {
                    anyhow::ensure!(
                        plan_mode && prompt.contains("Leave all workspace files unchanged."),
                        "expected Plan mode and a read-only planning prompt"
                    );
                    request_planning_commands(&mut lines)?;
                    println!(
                        "{}",
                        json!({
                            "jsonrpc":"2.0", "id":"plan-question", "method":"elicitation/create",
                            "params":{"sessionId":"probe-acp", "message":"Which file should the plan cover?",
                                "requestedSchema":{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}}
                        })
                    );
                    pending = id.clone();
                    continue;
                }
                partial_edit = schema.as_deref() == Some("ImplementationResult")
                    && env::var_os("FORGRA_FAKE_ACP_PARTIAL").is_some();
                resolving_conflict = schema.as_deref() == Some("ConflictResolutionResult");
                commit_message_permission = schema.as_deref() == Some("CommitMessage")
                    && env::var_os("FORGRA_FAKE_ACP_GIT_PERMISSION").is_some();
                if partial_edit {
                    if resumed {
                        anyhow::ensure!(
                            fs::read_to_string(PROBE_IMPLEMENTATION_FILE)?
                                == PROBE_IMPLEMENTATION_CONTENT,
                            "partial edit was lost"
                        );
                    } else {
                        fs::write(PROBE_IMPLEMENTATION_FILE, PROBE_IMPLEMENTATION_CONTENT)?;
                    }
                }
                if prompt.contains("FORGRA_ACP_PERMISSION")
                    || partial_edit
                    || resolving_conflict
                    || commit_message_permission
                {
                    let path = env::var("FORGRA_FAKE_ACP_READ_PATH")
                        .unwrap_or_else(|_| "README.md".into());
                    update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"read","kind":"read",
                        "rawInput":{"path":path},"title":"Inspect","status":"in_progress"}),
                    );
                    update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"write","kind":"edit",
                        "title":"Edit","status":"in_progress"}),
                    );
                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"write","status":"completed","content":[{"type":"diff","path":"result.txt","oldText":"old","newText":"new"}]}),
                    );
                    if !plan_mode
                        && !partial_edit
                        && !resolving_conflict
                        && !commit_message_permission
                    {
                        update(
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial answer\n"}}),
                        );
                    }
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":"permission-1","method":"session/request_permission","params":{"sessionId":"probe-acp","toolCall":{"toolCallId":"read"},"options":[{"optionId":"this-one","kind":"allow_once","name":"Allow once"},{"optionId":"deny","kind":"reject_once","name":"Deny"}]}})
                    );
                    pending = id.clone();
                    continue;
                }
                if prompt.contains("FORGRA_ACP_HOLD") {
                    held = true;
                    pending = id.clone();
                    continue;
                }
                let output = if schema.is_some() {
                    fake_json_output_for_schema(schema.as_deref())?
                } else if plan_mode && prompt.contains("<forgra_plan>") {
                    FakeHarnessOutput::text("<forgra_plan>Gemini ACP response</forgra_plan>")
                } else {
                    FakeHarnessOutput::text("Gemini ACP response")
                };
                apply_fake_implementation_mutation(&output)?;
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":output.stdout}}),
                );
                json!({"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4}})
            }
            Some("session/cancel") => {
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":pending,"result":{"stopReason":"cancelled"}})
                );
                continue;
            }
            None if id == "permission-1" => {
                let text = if resolving_conflict {
                    anyhow::ensure!(
                        message.pointer("/result/outcome/optionId") == Some(&json!("this-one")),
                        "resolver permission declined"
                    );
                    fs::write(PROBE_IMPLEMENTATION_FILE, "resolved probe change\n")?;
                    anyhow::ensure!(
                        std::process::Command::new("git")
                            .args(["add", "--", PROBE_IMPLEMENTATION_FILE])
                            .status()?
                            .success(),
                        "staging probe resolution"
                    );
                    json!({"resolved":true,"remaining_paths":[],"summary":"resolved probe change","blocker":null}).to_string()
                } else if partial_edit {
                    fake_json_value_for_schema(Some("ImplementationResult")).to_string()
                } else if commit_message_permission {
                    anyhow::ensure!(
                        message.pointer("/result/outcome/optionId") == Some(&json!("this-one")),
                        "commit message permission declined"
                    );
                    fake_json_value_for_schema(Some("CommitMessage")).to_string()
                } else if plan_mode {
                    "<forgra_plan>Inspect the selected file</forgra_plan>".to_owned()
                } else {
                    "finished".to_owned()
                };
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
                );
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":pending,"result":{"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4}}})
                );
                continue;
            }
            None if id == "plan-question" => {
                anyhow::ensure!(
                    resumed
                        && message["result"]
                            == json!({"action":"accept","content":{"file":"README.md"}}),
                    "expected the saved planning answer on resume"
                );
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"<forgra_plan>Plan for README.md</forgra_plan>"}}),
                );
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":pending,"result":{"stopReason":"end_turn"}})
                );
                continue;
            }
            _ => continue,
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush()?;
    }
    Ok(())
}

fn request_planning_commands(
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
) -> Result<()> {
    for n in 1..=10 {
        let id = format!("command-{n}");
        let mut options =
            vec![json!({"optionId":"remember","kind":"allow_always","name":"Always allow"})];
        if n < 10 {
            options.push(json!({"optionId":"once","kind":"allow_once","name":"Allow once"}));
        }
        println!(
            "{}",
            json!({
                "jsonrpc":"2.0", "id":id, "method":"session/request_permission",
                "params":{"sessionId":"probe-acp", "toolCall":{"toolCallId":id,"kind":"execute",
                    "rawInput":{"CommandLine":format!("cargo check -p crate-{n}")}}, "options":options}
            })
        );
        std::io::stdout().flush()?;
        let reply: Value = serde_json::from_str(&lines.next().context("missing command reply")??)?;
        let expected = if n < 10 { "once" } else { "remember" };
        anyhow::ensure!(
            reply["id"] == id
                && reply["result"]["outcome"] == json!({"outcome":"selected","optionId":expected}),
            "unexpected reply to {id}: {reply}"
        );
    }
    Ok(())
}
