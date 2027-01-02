mod claude;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, Write},
    path::Path,
};

const IMPLEMENTATION_FILE: &str = "fixture-implementation.txt";
const IMPLEMENTATION_CONTENT: &str = "changed by fake harness\n";

pub(super) fn run(mode: &str, harness: &str, args: &[String], record: &Path) -> Result<()> {
    match (mode, harness, args.first().map(String::as_str)) {
        ("identity", "muse", _) | ("integration", "muse", _) => muse_probe(args),
        ("integration", "claude", _) => claude::run(args, record),
        ("integration", "copilot", Some("--version")) => {
            println!("GitHub Copilot CLI 1.0.129.");
            Ok(())
        }
        ("integration", "copilot", Some("--acp")) => run_fake_copilot(record, args),
        ("integration", "agy", Some("acp")) => run_fake_acp(record),
        ("integration", "opencode", Some("acp")) => run_fake_opencode_acp(record),
        ("identity", "codex", Some("--version")) if args.len() == 1 => {
            println!("codex-cli 0.0.0-redaction-test");
            Ok(())
        }
        ("identity", "codex", Some("app-server")) if args == ["app-server", "--stdio"] => {
            super::run_fake_codex_app_server(mode);
            Ok(())
        }
        _ => bail!("unsupported {mode} command: {harness} {args:?}"),
    }
}

fn muse_probe(args: &[String]) -> Result<()> {
    assert_eq!(env::var("MUSE_LOGIN").as_deref(), Ok("0"));
    assert_eq!(env::var("MUSE_NO_AUTO_UPDATE").as_deref(), Ok("1"));
    if args == ["--version"] {
        println!("Muse Code 1.5.4 (1.5.4-R11531.1)");
        return Ok(());
    }
    if args == ["usage", "--json"] {
        println!("{}", json!({"schemaVersion":1,"allowance":null}));
        return Ok(());
    }
    assert_eq!(args.iter().filter(|a| *a == "--disable-sandbox").count(), 1);
    let execution = !args.iter().any(|a| a == "--no-session-log");
    if !execution {
        if let Some(path) = env::var_os("FORGRA_FIXTURE_MUSE_COUNT") {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?
                .write_all(b"probe\n")?;
        }
        assert_eq!(
            args,
            [
                "serve",
                "--disable-sandbox",
                "--no-session-log",
                "--disable-write",
                "--disable-shell"
            ]
        );
    }
    let mut ids = std::collections::HashSet::new();
    let root = env::current_dir()?;
    let session = json!({"sessionId":"probe","status":"idle","activeTurnId":null,"forkedFrom":null,"turnCount":0,"providerId":"meta","modelId":"muse-ember-1.1",
        "createdByClient":{"name":"forgra"},"workspaceRoot":root,"approvalMode":{"mode":"onRequest"}});
    let request = json!({"sessionId":"probe","turnId":"t","approvalId":"approval","currentRequirementId":{"approvalId":"approval","sourceIndex":0},"toolName":"read","subject":{"kind":"fileAccess","access":"read"},"rawArgs":"{}","availableChoices":[{"scope":"once","choiceId":"one","decision":"approved","label":"Once"}]});
    let mut terminal = None;
    let mut resuming = false;
    let usage = json!({"method":"session/tokenUsage","params":{"sessionId":"probe","turnId":"t",
        "viewCursor":"usage","modelId":"muse-ember-1.1","promptTokens":23,
        "usage":{"outputTokens":7,"cachedTokens":3,"reasoningTokens":1}}});
    let mut earlier = usage.clone();
    earlier["params"]["viewCursor"] = json!("before");
    earlier["params"]["promptTokens"] = json!(10);
    let mut selected_model = "muse-ember-1.1".to_owned();
    for line in std::io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        let Some(method) = msg["method"].as_str() else {
            continue;
        };
        if !execution {
            assert!(matches!(
                method,
                "initialize"
                    | "initialized"
                    | "session/start"
                    | "session/setApprovalMode"
                    | "session/setModel"
                    | "session/setReasoningEffort"
                    | "session/read"
                    | "model/list"
            ));
        }
        let params = &msg["params"];
        if method.starts_with("session/") && method != "session/read" {
            let command = uuid::Uuid::parse_str(params["commandId"].as_str().unwrap())?;
            assert_eq!(command.get_version_num(), 7);
            assert!(ids.insert(command));
        }
        let result = match method {
            "initialize" => match env::var("FORGRA_FIXTURE_MUSE_INIT") {
                Ok(result) => serde_json::from_str(&result)?,
                Err(_) => json!({"serverInfo":{"name":"muse","version":"1.5.4"},
                "schema":{"version":1,"compatibilityEpoch":2,"fingerprint":"sha256:2d615f67fd3e1a6f809d70d6943e761a0cb8c39b54315ee7be869c13c6dc9529"},
                "sandboxAvailability":"available","experimentalApi":false,"grantedCapabilities":[],"sessionDurability":if execution{"durable"}else{"ephemeral"}}),
            },
            "initialized" => continue,
            "session/start" => {
                assert_eq!(Path::new(params["workspaceRoot"].as_str().unwrap()), root);
                json!({"viewCursor":"head","session":session})
            }
            "session/read" => {
                let mut current = session.clone();
                current["modelId"] = json!(selected_model);
                json!({"session":current})
            }
            "session/resume" => {
                resuming = true;
                assert_eq!(params["history"], "snapshot");
                assert!(params.get("cursor").is_none());
                let mut active = session.clone();
                active["status"] = json!("running");
                active["activeTurnId"] = json!("t");
                json!({"viewCursor":"resumed","session":active,
                "pendingRequests":[{"kind":"approval","approvalId":"approval","viewCursor":"q"}],
                "history":{"mode":"snapshot","items":null,"snapshot":{"schemaVersion":1,
                    "viewCursor":"resumed","state":{"tokenUsage":{"promptTokens":1000},"items":[
                        {"turnId":"older","kind":"agentMessage","messagePhase":"finalAnswer",
                            "itemId":"prior","revision":1,"text":"Earlier turn","status":"completed"},
                        {"turnId":"t","kind":"toolCall","tool":"read","itemId":"tool",
                            "revision":2,"status":"completed"},
                        {"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer",
                            "itemId":"response","revision":2,"text":"Muse fixture answer","status":"completed"}
                    ]}}}})
            }
            "approval/listPending" => json!({"approvals":[request]}),
            "approval/decide" => {
                assert_eq!(params["choiceId"], "one");
                // Only the usage event is replayed live. All completed items
                // must be recovered from the snapshot.
                let mut repeated = usage.clone();
                repeated["jsonrpc"] = json!("2.0");
                println!("{repeated}");
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"probe","turnId":"t","terminal":"completed","viewCursor":"end"}})
                );
                json!({"commandId":params["commandId"],"status":"accepted","approvalId":"approval"})
            }
            "session/setApprovalMode" => {
                assert_eq!(params["sessionId"], "probe");
                if args.iter().any(|a| a == "--disable-write") {
                    assert_eq!(params["mode"], "promptUnmatched");
                }
                json!({"commandId":params["commandId"],"status":"accepted","applyOutcome":"completed",
                    "effectiveMode":{"mode":params["mode"],"source":"approvalReconfigure","lastCommandId":params["commandId"]}})
            }
            "view/page" if resuming => {
                assert_eq!(params["cursor"], "head");
                json!({"events":[earlier,usage,{"method":"session/branchChanged",
                        "params":{"sessionId":"probe","viewCursor":"resumed"}}],"nextCursor":null})
            }
            "view/page" => {
                if params["cursor"] == "head" {
                    json!({"events":[{"method":"item/completed","params":{
                        "sessionId":"probe","viewCursor":"agent","item":{"turnId":"t",
                        "kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent",
                        "revision":2,"text":"Muse fixture answer","status":"completed"}
                    }}],"nextCursor":"agent"})
                } else {
                    assert_eq!(params["cursor"], "agent");
                    json!({"events":[
                        {"method":"session/statusChanged","params":{"sessionId":"probe","viewCursor":"end","status":"idle"}},
                        {"method":"turn/completed","params":{"sessionId":"probe","turnId":"t","terminal":"completed","viewCursor":"end"}}
                    ],"nextCursor":null})
                }
            }
            "turn/start" => {
                assert_eq!(params["sessionId"], "probe");
                let turn = &params["commandId"];
                assert_eq!(
                    uuid::Uuid::parse_str(turn.as_str().unwrap())?.get_version_num(),
                    7
                );
                let prompt = params["input"][0]["text"].as_str().unwrap();
                let schema = fixture_schema_title(prompt);
                if schema.as_deref() == Some("ImplementationResult") {
                    assert_eq!(args, ["serve", "--disable-sandbox"]);
                } else if schema.as_deref() == Some("ReviewResultV3") {
                    assert_eq!(args, ["serve", "--disable-sandbox", "--disable-write"]);
                } else {
                    assert_eq!(
                        args,
                        [
                            "serve",
                            "--disable-sandbox",
                            "--disable-write",
                            "--disable-shell"
                        ]
                    );
                }
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":msg["id"],"result":{"status":"accepted","turnId":"t","commandId":turn,"startedNewTurn":true,"disposition":"started"}})
                );
                if env::var_os("FORGRA_FIXTURE_DROP_MUSE").is_some() {
                    eprintln!("fixture host disconnected api_key=supersecret");
                    return Ok(());
                }
                if prompt.contains("MSP permission") {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/tokenUsage","params":earlier["params"]})
                    );
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"item/started","params":{
                        "sessionId":"probe","item":{"turnId":"t","kind":"toolCall",
                        "tool":"read","itemId":"tool","revision":1,"status":"inProgress"}}})
                    );
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":"ask","method":"approval/request","params":request})
                    );
                    continue;
                }
                if prompt.contains("MSP gap") {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"view/gap","params":{"sessionId":"probe","after":"head","next":"end"}})
                    );
                    continue;
                }
                terminal = Some(if prompt.contains("MSP test") {
                    "Muse fixture answer".to_owned()
                } else {
                    response(&root, schema.as_deref(), prompt.contains("<forgra_plan>"))?
                });
                Value::Null
            }
            "session/setModel" => {
                assert_eq!(params["sessionId"], "probe");
                if let Some(model) = params["modelId"].as_str() {
                    selected_model = model.to_owned();
                }
                json!({"commandId":params["commandId"],"status":"accepted"})
            }
            "session/setReasoningEffort" => {
                assert_eq!(params["sessionId"], "probe");
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/reasoningEffortChanged","params":{"sessionId":"probe","reasoningEffort":params["reasoningEffort"],"viewCursor":"effort"}})
                );
                json!({"commandId":params["commandId"],"status":"accepted"})
            }
            "model/list" => {
                assert_eq!(params["sessionId"], "probe");
                json!({"source":"providerCatalog","providerId":"meta","profileId":null,"models":[{"modelId":"muse-ember-1.1","providerId":"meta","profileId":null,"variants":["low","medium","high","xhigh","max"]}]})
            }
            _ => unreachable!(),
        };
        if !result.is_null() {
            println!(
                "{}",
                json!({"jsonrpc":"2.0","id":msg["id"],"result":result})
            );
        }
        if let Some(text) = terminal.take() {
            let item = json!({"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"probe","item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"response","revision":2,"text":text,"status":"completed"}}});
            println!("{item}");
            println!("{item}");
            println!(
                "{}",
                json!({"jsonrpc":"2.0","method":"session/statusChanged","params":{"sessionId":"probe","viewCursor":"end","status":"idle"}})
            );
            println!(
                "{}",
                json!({"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"probe","turnId":"t","terminal":"completed","viewCursor":"end"}})
            );
        }
    }
    if !execution {
        // Wait for client EOF before writing more than either pipe can buffer.
        let trailer = json!({"jsonrpc":"2.0","method":"session/closed","params":{}});
        for _ in 0..4096 {
            eprintln!("sensitive-fixture-stderr");
            println!("{trailer}");
        }
        match env::var("FORGRA_FIXTURE_MUSE_SHUTDOWN").as_deref() {
            Ok("fail") => anyhow::bail!("sensitive-fixture-exit"),
            Ok("stall") => std::thread::park(),
            _ => {}
        }
    }
    Ok(())
}

fn schema_title(prompt: &str) -> Option<String> {
    let (_, schema) = prompt.rsplit_once("\n\nRespond with JSON matching this schema:\n")?;
    let value: Value = serde_json::from_str(schema).ok()?;
    value["title"].as_str().map(str::to_owned)
}

fn is_plan_difficulty_prompt(prompt: &str) -> bool {
    prompt.contains("Include only `difficulty` and `reason`.")
        && prompt.contains("Do not include extra keys or schema metadata")
}

fn is_plan_labeling_prompt(prompt: &str) -> bool {
    prompt.contains("Include only `labels`, an array of zero or more label names")
        && prompt.contains("Do not include extra keys or schema metadata")
}

fn fixture_schema_title(prompt: &str) -> Option<String> {
    schema_title(prompt)
        .or_else(|| {
            (prompt.contains("Include only integer fields `difficulty`")
                && prompt.contains("`material_risks`"))
            .then(|| {
                if prompt.contains("`no_split_reason`") {
                    "SubtaskDifficulty".to_owned()
                } else {
                    "NumericDifficulty".to_owned()
                }
            })
        })
        .or_else(|| is_plan_difficulty_prompt(prompt).then(|| "PlanDifficulty".to_owned()))
        .or_else(|| is_plan_labeling_prompt(prompt).then(|| "PlanLabeling".to_owned()))
}

fn response(root: &Path, schema: Option<&str>, plan: bool) -> Result<String> {
    if schema == Some("ImplementationResult") {
        fs::write(root.join(IMPLEMENTATION_FILE), IMPLEMENTATION_CONTENT)?;
    }
    Ok(if schema.is_some() {
        fake_json_value_for_schema(schema).to_string()
    } else if plan {
        "<forgra_plan>Gemini ACP response</forgra_plan>".into()
    } else {
        "Gemini ACP response".into()
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PermissionScenario {
    Inspect,
    PartialEdit,
    ResolveConflict,
    CommitMessage,
}

impl PermissionScenario {
    fn from_prompt(prompt: &str, schema: Option<&str>, resumed: bool) -> Result<Option<Self>> {
        Ok(match schema {
            Some("ImplementationResult") if env::var_os("FORGRA_FAKE_ACP_PARTIAL").is_some() => {
                if env::var("FORGRA_FAKE_ACP_PARTIAL").as_deref() != Ok("no-edit") {
                    if resumed {
                        anyhow::ensure!(
                            fs::read_to_string(IMPLEMENTATION_FILE)? == IMPLEMENTATION_CONTENT,
                            "partial edit was lost"
                        );
                    } else {
                        fs::write(IMPLEMENTATION_FILE, IMPLEMENTATION_CONTENT)?;
                    }
                }
                Some(Self::PartialEdit)
            }
            Some("ConflictResolutionResult") => Some(Self::ResolveConflict),
            Some("CommitMessage") if env::var_os("FORGRA_FAKE_ACP_GIT_PERMISSION").is_some() => {
                Some(Self::CommitMessage)
            }
            _ if prompt.contains("FORGRA_ACP_PERMISSION") => Some(Self::Inspect),
            _ => None,
        })
    }

    fn request(self, session: &str, update: impl Fn(Value)) {
        let path = env::var("FORGRA_FAKE_ACP_READ_PATH").unwrap_or_else(|_| "README.md".into());
        let mut edit = json!({"sessionUpdate":"tool_call","toolCallId":"write","kind":"edit",
            "title":"Edit","status":"in_progress"});
        let read = if session == "fixture-opencode" {
            edit["rawInput"] = json!({"filePath":"result.txt"});
            json!({"filePath":path})
        } else {
            json!({"path":path})
        };
        update(
            json!({"sessionUpdate":"tool_call","toolCallId":"read","kind":"read",
            "rawInput":read,"title":"Inspect","status":"in_progress"}),
        );
        update(edit);
        update(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"write","status":"completed",
            "content":[{"type":"diff","path":"result.txt","oldText":"old","newText":"new"}]}),
        );
        if self == Self::Inspect {
            update(
                json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial answer\n"}}),
            );
        }
        println!(
            "{}",
            json!({
                "jsonrpc":"2.0","id":"permission-1","method":"session/request_permission",
                "params":{"sessionId":session,"toolCall":{"toolCallId":"read"},
                    "options":[
                        {"optionId":"this-one","kind":"allow_once","name":"Allow once"},
                        {"optionId":"deny","kind":"reject_once","name":"Deny"}
                    ]}
            })
        );
    }

    fn answer(self, message: &Value) -> Result<String> {
        let accepted = message.pointer("/result/outcome/optionId") == Some(&json!("this-one"));
        Ok(match self {
            Self::Inspect => "finished".to_owned(),
            Self::ResolveConflict => {
                anyhow::ensure!(accepted, "resolver permission declined");
                fs::write(IMPLEMENTATION_FILE, "resolved fixture change\n")?;
                anyhow::ensure!(
                    std::process::Command::new("git")
                        .args(["add", "--", IMPLEMENTATION_FILE])
                        .status()?
                        .success(),
                    "staging fixture resolution"
                );
                json!({"resolved":true,"remaining_paths":[],"summary":"resolved fixture change","blocker":null}).to_string()
            }
            Self::PartialEdit => {
                fake_json_value_for_schema(Some("ImplementationResult")).to_string()
            }
            Self::CommitMessage => {
                anyhow::ensure!(accepted, "commit message permission declined");
                fake_json_value_for_schema(Some("CommitMessage")).to_string()
            }
        })
    }
}

fn run_fake_acp(record_path: &Path) -> Result<()> {
    let model = json!({"id":"model","category":"model","type":"select","currentValue":"Gemini 3.5 Flash","options":[{"name":"Gemini 3.5 Flash","value":"Gemini 3.5 Flash"}]});
    let thinking = json!({"id":"thought_level","category":"thought_level","type":"select","currentValue":"High","options":[{"name":"High","value":"High"},{"name":"Low","value":"Low"}]});
    let settings = json!({"sessionId":"fixture-acp","modes":{"availableModes":[{"id":"plan"},{"id":"default"},{"id":"auto"}],"currentModeId":"default"},"configOptions":[model,thinking]});
    let mut pending = Value::Null;
    let mut resumed = false;
    let mut plan_mode = false;
    let mut permission = None;
    let update = |u: Value| {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-acp","update":u}})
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
                if message["method"] == "session/load" {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"REPLAY"}}),
                    );
                }
                settings.clone()
            }
            Some("session/set_config_option") => settings.clone(),
            Some("session/set_mode") => {
                let mode = &message["params"]["modeId"];
                plan_mode = mode == "plan";
                let mut selected = settings.clone();
                selected["modes"]["currentModeId"] = mode.clone();
                selected
            }
            Some("session/prompt") => {
                let prompt = message
                    .pointer("/params/prompt/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut record = fs::OpenOptions::new().append(true).open(record_path)?;
                super::record_invocation(
                    &mut record,
                    "agy",
                    &env::current_dir()?.display().to_string(),
                    r#""acp-prompt""#,
                    Some(prompt),
                );
                if prompt.contains("FORGRA_ACP_PERMISSION") {
                    let total = if resumed { 0.32 } else { 0.20 };
                    let cost = json!({"sessionUpdate":"usage_update","size":1000,"used":400,"cost":{"currency":"USD","amount":total}});
                    update(cost.clone());
                    update(cost);
                }
                let schema = fixture_schema_title(prompt);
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
                            "params":{"sessionId":"fixture-acp", "message":"Which file should the plan cover?",
                                "requestedSchema":{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}}
                        })
                    );
                    pending = id.clone();
                    continue;
                }
                permission = PermissionScenario::from_prompt(prompt, schema.as_deref(), resumed)?;
                if let Some(scenario) = permission {
                    scenario.request("fixture-acp", update);
                    pending = id.clone();
                    continue;
                }
                let output = response(
                    Path::new("."),
                    schema.as_deref(),
                    plan_mode && prompt.contains("<forgra_plan>"),
                )?;
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":output}}),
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
                let text = permission
                    .context("missing permission scenario")?
                    .answer(&message)?;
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

fn opencode_default_state() -> Value {
    json!({
        "model": "opencode/deepseek-v4.1-flash-free",
        "effort": "default",
        "mode": "build",
        "cost": 0.0
    })
}

fn opencode_settings(state: &Value) -> Value {
    let model = state["model"]
        .as_str()
        .unwrap_or("opencode/deepseek-v4.1-flash-free");
    let effort = state["effort"].as_str().unwrap_or("default");
    let mode = state["mode"].as_str().unwrap_or("build");
    let model_options = vec![
        json!({"value":"opencode/deepseek-v4.1-flash-free","name":"DeepSeek V4.1 Flash Free"}),
        json!({"value":"opencode/fixture-model","name":"Fixture Model"}),
        json!({"value":"acme/other-model","name":"Other Model"}),
    ];
    let effort_options = vec![
        json!({"value":"default","name":"Default"}),
        json!({"value":"low","name":"Low"}),
        json!({"value":"medium","name":"Medium"}),
        json!({"value":"high","name":"High"}),
    ];
    let mode_options = vec![
        json!({"value":"build","name":"Build"}),
        json!({"value":"plan","name":"Plan"}),
        json!({"value":"forgra-readonly","name":"Forgra Read-only"}),
    ];
    json!({
        "sessionId": "fixture-opencode",
        "configOptions": [
            {"id":"model","category":"model","type":"select","currentValue":model,"options":model_options},
            {"id":"effort","category":"thought_level","type":"select","currentValue":effort,"options":effort_options},
            {"id":"mode","category":"mode","type":"select","currentValue":mode,"options":mode_options}
        ]
    })
}

fn opencode_response_text(prompt: &str, schema: Option<&str>) -> Result<String> {
    if schema.is_some() {
        return response(Path::new("."), schema, false);
    }
    if prompt.contains("<proposed_plan>") {
        return Ok("intro <proposed_plan>\n# OpenCode plan\n</proposed_plan>".into());
    }
    if prompt.contains("<forgra_plan>") {
        return Ok("<forgra_plan>OpenCode ACP response</forgra_plan>".into());
    }
    Ok("OpenCode ACP response".into())
}

fn run_fake_opencode_acp(record_path: &Path) -> Result<()> {
    let state_path = record_path.with_extension("opencode-session.json");
    let load_state = || -> Value {
        fs::read_to_string(&state_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(opencode_default_state)
    };
    let save_state = |state: &Value| {
        let _ = fs::write(&state_path, state.to_string());
    };
    let mut state = opencode_default_state();
    let mut resumed = false;
    enum WaitingFor {
        Steering(String, Option<String>),
        PlanAnswer,
        Permission(PermissionScenario),
    }
    let mut pending = None;
    let update = |u: Value| {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-opencode","update":u}})
        );
    };
    let finish = |state: &mut Value, text: String, trailing: &mut Option<Value>| {
        let total = state["cost"].as_f64().unwrap_or(0.0) + 0.20;
        state["cost"] = json!(total);
        save_state(state);
        update(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
        );
        *trailing = Some(json!({
            "sessionUpdate":"usage_update",
            "used":420,
            "size":1000,
            "usage":{
                "inputTokens":10,
                "outputTokens":4,
                "cachedReadTokens":2,
                "cachedWriteTokens":1,
                "model":state["model"]
            },
            "cost":{"currency":"USD","amount":total}
        }));
        json!({"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4}})
    };
    let mut background_pending = false;
    let lines = std::io::stdin().lock().lines();
    for line in lines {
        let message: Value = serde_json::from_str(&line?)?;
        let mut id = message["id"].clone();
        let method = message["method"].as_str();
        let mut trailing_usage = None;
        let result = match method {
            Some("initialize") => json!({
                "protocolVersion":1,
                "agentCapabilities":{
                    "loadSession":true,
                    "sessionCapabilities":{"resume":{}},
                    "promptCapabilities":{"image":true}
                },
                "_meta":{"steering":{"supported":true}}
            }),
            Some("session/new") => {
                state = opencode_default_state();
                save_state(&state);
                resumed = false;
                opencode_settings(&state)
            }
            Some("session/resume" | "session/load") => {
                state = load_state();
                resumed = true;
                if method == Some("session/load") {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"REPLAY"}}),
                    );
                }
                opencode_settings(&state)
            }
            Some("session/set_config_option") => {
                let config_id = message["params"]["configId"].as_str().unwrap_or("");
                let value = message["params"]["value"].clone();
                match config_id {
                    "model" => state["model"] = value,
                    "effort" | "thought_level" => state["effort"] = value,
                    "mode" => state["mode"] = value,
                    _ => {}
                }
                save_state(&state);
                opencode_settings(&state)
            }
            Some("session/set_mode") => {
                state["mode"] = message["params"]["modeId"].clone();
                save_state(&state);
                opencode_settings(&state)
            }
            Some("session/delete") => json!({}),
            Some("session/prompt") => {
                let prompt = message
                    .pointer("/params/prompt/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut record = fs::OpenOptions::new().append(true).open(record_path)?;
                super::record_invocation(
                    &mut record,
                    "opencode",
                    &env::current_dir()?.display().to_string(),
                    r#""acp-prompt""#,
                    Some(prompt),
                );
                let schema = fixture_schema_title(prompt);
                if background_pending {
                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"bg-tool-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"done"}}]}),
                    );
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","promptId":"bg-prompt-1","messageId":"bgm1","content":{"type":"text","text":"background reply\n"}}),
                    );
                    update(
                        json!({"sessionUpdate":"usage_update","promptId":"bg-prompt-1","usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15,"model":state["model"]},"cost":{"currency":"USD","amount":0.25}}),
                    );
                    background_pending = false;
                }
                if prompt.contains("FORGRA_BACKGROUND_TOOL") {
                    update(
                        json!({"sessionUpdate":"tool_call","toolCallId":"bg-tool-1","title":"sleep 30","kind":"execute","status":"in_progress"}),
                    );
                    background_pending = true;
                    let output = "OpenCode chat reply\n".to_owned();
                    finish(&mut state, output, &mut trailing_usage);
                } else if prompt.contains("FORGRA_OPENCODE_WAIT_STEER") {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working\n"}}),
                    );
                    pending = Some((id, WaitingFor::Steering(prompt.to_owned(), schema)));
                    continue;
                }
                if (prompt.contains("FORGRA_OPENCODE_PLAN_QUESTION")
                    || prompt.contains("FORGRA_ACP_PLANNING_QUESTION"))
                    && schema.is_none()
                {
                    println!(
                        "{}",
                        json!({
                            "jsonrpc":"2.0", "id":"plan-question", "method":"elicitation/create",
                            "params":{"sessionId":"fixture-opencode", "message":"Which file should the plan cover?",
                                "requestedSchema":{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}}
                        })
                    );
                    std::io::stdout().flush()?;
                    pending = Some((id, WaitingFor::PlanAnswer));
                    continue;
                }
                let permission =
                    PermissionScenario::from_prompt(prompt, schema.as_deref(), resumed)?;
                if prompt.contains("FORGRA_OPENCODE_COMPACT") || prompt.trim() == "/compact" {
                    update(json!({
                        "sessionUpdate":"compaction_update",
                        "status":"completed",
                        "compactionId":"opencode-compact-1"
                    }));
                }
                if let Some(scenario) = permission {
                    scenario.request("fixture-opencode", update);
                    std::io::stdout().flush()?;
                    pending = Some((id, WaitingFor::Permission(scenario)));
                    continue;
                }
                let output = opencode_response_text(prompt, schema.as_deref())?;
                finish(&mut state, output, &mut trailing_usage)
            }
            Some("_session/steering") => {
                if background_pending {
                    if env::var("FORGRA_FAKE_OPENCODE_STEER_OUTCOME")
                        .is_ok_and(|value| value == "promptRequired")
                    {
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"steering unavailable"}})
                        );
                        std::io::stdout().flush()?;
                        continue;
                    }

                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"bg-tool-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"done"}}]}),
                    );
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","promptId":"bg-prompt-1","messageId":"bgm1","content":{"type":"text","text":"background reply\n"}}),
                    );
                    update(
                        json!({"sessionUpdate":"usage_update","promptId":"bg-prompt-1","usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15,"model":state["model"]},"cost":{"currency":"USD","amount":0.25}}),
                    );
                    background_pending = false;
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":"injected"}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                }
                let Some((prompt_id, WaitingFor::Steering(pending_prompt, pending_schema))) =
                    &pending
                else {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"no active turn to steer"}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                };
                let steering_prompt = message
                    .pointer("/params/prompt/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let outcome = env::var("FORGRA_FAKE_OPENCODE_STEER_OUTCOME")
                    .unwrap_or_else(|_| "injected".to_owned());
                if outcome == "decline" {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"no active turn to steer"}})
                    );
                } else {
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
                    );
                }
                std::io::stdout().flush()?;
                if outcome == "injected" {
                    let mut record = fs::OpenOptions::new().append(true).open(record_path)?;
                    super::record_invocation(
                        &mut record,
                        "opencode",
                        &env::current_dir()?.display().to_string(),
                        r#""acp-steer""#,
                        Some(steering_prompt),
                    );
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("steered: {steering_prompt}\n")}}),
                    );
                }
                let output = opencode_response_text(pending_prompt, pending_schema.as_deref())?;
                id = prompt_id.clone();
                pending = None;
                finish(&mut state, output, &mut trailing_usage)
            }
            Some("session/cancel") => {
                if background_pending {
                    update(
                        json!({"sessionUpdate":"tool_call_update","toolCallId":"bg-tool-1","status":"cancelled"}),
                    );
                    update(
                        json!({"sessionUpdate":"usage_update","promptId":"bg-prompt-1","usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15,"model":state["model"]},"cost":{"currency":"USD","amount":0.25}}),
                    );
                    background_pending = false;
                    println!("{}", json!({"jsonrpc":"2.0","id":id,"result":{}}));
                    std::io::stdout().flush()?;
                    continue;
                }
                let Some((prompt_id, _)) = pending.take() else {
                    continue;
                };
                id = prompt_id;
                json!({"stopReason":"cancelled"})
            }
            None if id == "permission-1" => {
                let Some((prompt_id, WaitingFor::Permission(scenario))) = pending.take() else {
                    bail!("missing permission scenario");
                };
                id = prompt_id;
                finish(&mut state, scenario.answer(&message)?, &mut trailing_usage)
            }
            None if id == "plan-question" => {
                let Some((prompt_id, WaitingFor::PlanAnswer)) = pending.take() else {
                    bail!("missing planning question");
                };
                id = prompt_id;
                let file = message
                    .pointer("/result/content/file")
                    .or_else(|| message.pointer("/result/file"))
                    .and_then(Value::as_str)
                    .unwrap_or("README.md");
                finish(
                    &mut state,
                    format!("<forgra_plan>Plan for {file}</forgra_plan>"),
                    &mut trailing_usage,
                )
            }
            _ => continue,
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush()?;
        if let Some(update_value) = trailing_usage.take()
            && env::var_os("FORGRA_FAKE_OPENCODE_NO_USAGE").is_none()
        {
            let delay = env::var("FORGRA_FAKE_OPENCODE_USAGE_DELAY_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            if delay > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            update(update_value);
            std::io::stdout().flush()?;
        }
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
                "params":{"sessionId":"fixture-acp", "toolCall":{"toolCallId":id,"kind":"execute",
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

fn fake_json_value_for_schema(schema_title: Option<&str>) -> Value {
    match schema_title {
        Some("SubtaskDifficulty") => {
            let mut value = fake_json_value_for_schema(Some("NumericDifficulty"));
            value["subtasks"] = json!([]);
            value["no_split_reason"] = json!("One local edit.");
            value
        }
        Some("NumericDifficulty") => {
            json!({"difficulty":2,"architectural_interactions":1,"implementation_complexity":0,"defect_risk":0,"verification_difficulty":0,"material_risks":[],"reason":"The plan describes a local edit. Its output can be checked directly."})
        }
        Some("PlanDifficulty") => json!({
            "difficulty": "low",
            "reason": "The plan describes a local edit. Its output can be checked directly."
        }),
        Some("PlanLabeling") => json!({"labels": []}),
        Some("ImplementationResult") => json!({
            "summary": "fake fixture implementation completed",
            "validation_summary": "fake fixture implementation did not run external tests",
            "changed_files": [IMPLEMENTATION_FILE],
            "file_line_stats": null,
            "patch_artifact": null
        }),
        Some("ReviewResultV3") => json!({"blockers": []}),
        Some("CommitMessage" | "QueueCommitMessage") => json!({
            "subject": "Implement fixture change",
            "body": "Generated by fake harness."
        }),
        _ => json!({
            "summary": "fake fixture response",
            "steps": ["record prompt", "make deterministic fixture change"],
            "risks": [],
            "required_tests": ["git status --short"]
        }),
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_implementation_schema_mutates() {
        let temp = crate::temp_dir::TestTempDir::new().unwrap();
        let root = temp.path();
        let file = root.join(IMPLEMENTATION_FILE);
        for prompt in [
            "ImplementationResult implement commit review",
            r#"{"title":"ImplementationResult"}"#,
        ] {
            assert_eq!(
                response(root, schema_title(prompt).as_deref(), false).unwrap(),
                "Gemini ACP response"
            );
            assert!(!file.exists());
        }
        for title in [
            "ReviewResultV3",
            "CommitMessage",
            "QueueCommitMessage",
            "ImplementationResult",
        ] {
            let prompt = format!(
                "task\n\nRespond with JSON matching this schema:\n{}",
                json!({"title":title})
            );
            let schema = schema_title(&prompt);
            let value: Value =
                serde_json::from_str(&response(root, schema.as_deref(), false).unwrap()).unwrap();
            match title {
                "ImplementationResult" => {
                    assert_eq!(value["changed_files"], json!([IMPLEMENTATION_FILE]));
                    assert_eq!(fs::read_to_string(&file).unwrap(), IMPLEMENTATION_CONTENT);
                }
                "ReviewResultV3" => assert_eq!(value, json!({"blockers":[]})),
                _ => {
                    assert_eq!(value["subject"], "Implement fixture change");
                    assert!(value["body"].is_string());
                }
            }
            assert_eq!(file.exists(), title == "ImplementationResult");
        }
    }

    #[test]
    fn clean_difficulty_contract_is_recognized_without_weakening_schema_mutations() {
        let temp = crate::temp_dir::TestTempDir::new().unwrap();
        let root = temp.path();
        let prompt = r#"Assess the difficulty of the saved plan.

## Output Contract
Return exactly one JSON object with no Markdown fences or surrounding prose. Include only `difficulty` and `reason`. `difficulty` is one of `high`, `medium`, or `low`; `reason` is a non-empty string containing two or three complete sentences grounded in specific details of this plan. Do not include extra keys or schema metadata such as `title`, `type`, `properties`, or `additionalProperties`."#;
        assert!(schema_title(prompt).is_none());
        for extended in [false, true] {
            let mut text =
                "Include only integer fields `difficulty` and `material_risks`".to_owned();
            if extended {
                text.push_str(" `no_split_reason`")
            }
            let title = fixture_schema_title(&text);
            let value = fake_json_value_for_schema(title.as_deref());
            assert_eq!(value.get("subtasks").is_some(), extended);
        }
        assert!(is_plan_difficulty_prompt(prompt));
        assert_eq!(
            fixture_schema_title(prompt).as_deref(),
            Some("PlanDifficulty")
        );
        let value = fake_json_value_for_schema(fixture_schema_title(prompt).as_deref());
        assert_eq!(value["difficulty"], "low");
        assert!(value["reason"].as_str().is_some());

        let labeling_prompt = "Select labels.\n\n## Output Contract\nReturn exactly one JSON object with no Markdown fences or surrounding prose. Include only `labels`, an array of zero or more label names from the configured list. Do not include extra keys or schema metadata such as `title`, `type`, `properties`.";
        assert!(is_plan_labeling_prompt(labeling_prompt));
        assert_eq!(
            fixture_schema_title(labeling_prompt).as_deref(),
            Some("PlanLabeling")
        );
        assert_eq!(
            fake_json_value_for_schema(Some("PlanLabeling")),
            json!({"labels": []})
        );

        for plain in [
            "ImplementationResult implement commit review",
            "Assess difficulty without the contract",
        ] {
            assert!(fixture_schema_title(plain).is_none());
            assert_eq!(
                response(root, fixture_schema_title(plain).as_deref(), false).unwrap(),
                "Gemini ACP response"
            );
        }
        assert!(!root.join(IMPLEMENTATION_FILE).exists());
    }

    #[test]
    fn identity_accepts_version_and_rejects_exec() {
        let path = Path::new(".");
        run("identity", "codex", &["--version".into()], path).unwrap();
        assert!(run("identity", "codex", &["exec".into()], path).is_err());
    }

    #[test]
    fn records_launch_and_prompt() {
        let mut record =
            tempfile::NamedTempFile::new_in(crate::temp_dir::test_temp_root()).unwrap();
        super::super::record_invocation(
            record.as_file_mut(),
            "agy",
            "work",
            r#""acp","--flag""#,
            Some("prompt\ntext"),
        );
        let value: Value = serde_json::from_slice(&fs::read(record.path()).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"harness":"agy","cwd":"work","args":["acp","--flag"],"stdin":"prompt\ntext"})
        );
    }
}

fn run_fake_copilot(record: &Path, args: &[String]) -> Result<()> {
    assert_eq!(args[1], "--stdio");
    if args.iter().any(|a| a == "--available-tools") {
        assert_eq!(env::var("COPILOT_ALLOW_PROCESS_SPAWN")?, "false");
        assert_eq!(env::var("COPILOT_PLUGIN_DIR_ONLY")?, "true");
        assert!(args.iter().any(|a| a == "--disable-builtin-mcps"));
        assert!(!args.iter().any(|a| a == "--allow-all"));
    }
    let scenario = env::var("FORGRA_FAKE_COPILOT").unwrap_or_default();
    let session = "fixture-copilot";
    let mode = "https://agentclientprotocol.com/protocol/session-modes#agent";
    let full = if args.iter().any(|a| a == "--allow-all") || scenario == "unsafe" {
        "on"
    } else {
        "off"
    };
    let mut model = json!("auto");
    let mut effort = json!("medium");
    let mut count = 0;
    let mut waiting = None;
    let update = |data: Value| {
        println!(
            "{}",
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":data}})
        )
    };
    for line in std::io::stdin().lock().lines() {
        let m: Value = serde_json::from_str(&line?)?;
        let mut id = m["id"].clone();
        let p = &m["params"];
        let result = match m["method"].as_str() {
            Some("initialize") => {
                assert_eq!(p["clientCapabilities"]["elicitation"]["form"], json!({}));
                json!({"protocolVersion":1,"agentInfo":{"name":"Copilot","version":if scenario=="old"{"1.0.128"}else{"1.0.129"}},"_meta":{"steering":{"supported":true},"github.com/copilot":{"approveReadOnlyShellCommands":false}},"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"close":{}},"promptCapabilities":{"image":true,"embeddedContext":true}}})
            }
            Some(method @ ("session/new" | "session/load" | "session/set_config_option")) => {
                if method == "session/load" {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"REPLAY"}}),
                    );
                    update(json!({"sessionUpdate":"usage_update","usage":{"inputTokens":800}}));
                }
                if method == "session/new" {
                    update(
                        json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"usage"}]}),
                    );
                }
                if p["configId"] == "model" && scenario != "ignored" {
                    model = p["value"].clone();
                }
                if p["configId"] == "reasoning_effort" {
                    effort = p["value"].clone();
                }
                let mut options = json!([
                    {"id":"mode","category":"mode","currentValue":mode,"options":[{"value":mode,"name":"Agent"}]},
                    {"id":"model","category":"model","currentValue":model,"options":[{"value":"auto","name":"Auto"},{"value":"custom/Exact.ID","name":"Custom"}]},
                    {"id":"allow_all","category":"permissions","currentValue":full}]);
                if model != "auto" {
                    options.as_array_mut().unwrap().push(json!({"id":"reasoning_effort","category":"thought_level","currentValue":effort,"options":[{"name":"Low","value":"low"},{"name":"High","value":"high"}]}));
                }
                if scenario == "missing" {
                    options.as_array_mut().unwrap().remove(2);
                }
                if method == "session/new" && scenario == "conflicting-mode" {
                    update(json!({"sessionUpdate":"current_mode_update","currentModeId":"auto"}));
                }
                if method == "session/load" && scenario == "unsafe-load" {
                    options[2]["currentValue"] = json!("on");
                }
                if method == "session/set_config_option" && scenario == "conflicting-policy" {
                    let mut changed = options.clone();
                    changed[2]["currentValue"] = json!("on");
                    update(json!({"sessionUpdate":"config_option_update","configOptions":changed}));
                    update(json!({"sessionUpdate":"config_option_update","configOptions":options}));
                }
                if method == "session/set_config_option" && scenario == "conflicting-model" {
                    let mut changed = options.clone();
                    changed[1]["currentValue"] = json!("auto");
                    update(json!({"sessionUpdate":"config_option_update","configOptions":changed}));
                }
                if scenario == "duplicate" {
                    options
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":"allow_all","currentValue":"on"}));
                }
                if scenario == "disabled" && model != "auto" {
                    options[1]["options"][1]["_meta"] = json!({"copilotEnablement":"disabled"});
                }
                json!({"sessionId":session,"configOptions":options})
            }
            Some("session/prompt") => {
                let prompt = p["prompt"][0]["text"].as_str().unwrap();
                super::record_invocation(
                    &mut fs::OpenOptions::new().append(true).open(record)?,
                    "copilot",
                    &env::current_dir()?.display().to_string(),
                    r#""acp-prompt""#,
                    Some(prompt),
                );
                if scenario == "interrupt" {
                    return Ok(());
                }
                if prompt.contains("FORGRA_COPILOT_PLAN_QUESTION")
                    && fixture_schema_title(prompt).is_none()
                {
                    waiting = Some(id);
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"elicitation/create","id":"interview","params":{"sessionId":session,"mode":"form","message":"Which file should the plan cover?","requestedSchema":{"type":"object","properties":{"file":{"type":"string"}},"required":["file"]}}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                }
                if scenario == "deny" {
                    waiting = Some(id);
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","method":"session/request_permission","id":"write","params":{"sessionId":session,"toolCall":{"toolCallId":"t","kind":"edit","title":"Write"},"options":[{"kind":"allow_once","name":"Allow","optionId":"allow"},{"kind":"reject_once","name":"Deny","optionId":"deny"}]}})
                    );
                    std::io::stdout().flush()?;
                    continue;
                }
                let schema = fixture_schema_title(prompt);
                let text = if prompt == "/usage" {
                    "Session Usage\n\nRequests: 0 Premium (0s)\nTokens: input 10, output 4, cached 0".into()
                } else {
                    opencode_response_text(prompt, schema.as_deref())?
                        .replace("OpenCode", "Copilot")
                };
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
                );
                update(json!({"sessionUpdate":"usage_update","used":420,"size":1000}));
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"github.com/copilot/sessionEvent","params":{"sessionId":session,"type":"session.usage_checkpoint","data":{"totalNanoAiu":250000000,"totalPremiumRequests":1}}})
                );
                count += 1;
                json!({"stopReason":"end_turn","usage":{"inputTokens":10*count,"outputTokens":4*count,"cachedReadTokens":2*count,"cachedWriteTokens":count}})
            }
            None if id == "interview" => {
                id = waiting.take().unwrap();
                assert_eq!(m["result"]["action"], "accept");
                assert_eq!(m["result"]["content"]["file"], "README.md");
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"<forgra_plan>Plan for README.md</forgra_plan>"}}),
                );
                json!({"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":4}})
            }
            None if id == "write" => {
                assert_eq!(m["result"]["outcome"]["optionId"], "deny");
                id = waiting.take().unwrap();
                update(
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Denied"}}),
                );
                json!({"stopReason":"end_turn"})
            }
            Some("session/close") => json!({}),
            Some("_session/steering") => json!({"outcome":"promptRequired"}),
            Some("session/cancel") => break,
            _ => bail!("Unexpected Copilot message"),
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush()?;
    }
    Ok(())
}
