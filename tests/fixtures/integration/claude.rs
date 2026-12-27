//! Stream-json CLI fixture. Only the agent is fake. ACP and the MCP bridge
//! run inside the production Forgra executable.
use super::*;
use std::process::{Command, Stdio};

fn permission(config: &Path, question: bool) -> Result<Value> {
    let config: Value = serde_json::from_slice(&fs::read(config)?)?;
    let server = &config["mcpServers"]["acp-adapter-permission"];
    let mut helper = Command::new(server["command"].as_str().unwrap())
        .args(
            server["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = helper.stdin.take().unwrap();
    let arguments = if question {
        json!({"tool_name":"AskUserQuestion","tool_use_id":"probe-form","input":{"questions":[{"question":"Which file should the plan cover?","header":"File","multiSelect":false,"options":[{"label":"README.md"},{"label":"guide.md"}]}]}})
    } else {
        json!({"tool_name":"Read","tool_use_id":"probe-read","input":{"file_path":"README.md"}})
    };
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"approve","arguments":arguments
        }})
    )?;
    drop(input);
    let result = helper.wait_with_output()?;
    anyhow::ensure!(result.status.success(), "Permission helper failed");
    let reply: Value = serde_json::from_slice(&result.stdout)?;
    Ok(serde_json::from_str(
        reply["result"]["content"][0]["text"].as_str().unwrap(),
    )?)
}

pub(super) fn run(args: &[String], record: &Path) -> Result<()> {
    if args == ["--version"] {
        println!(
            "{} (Claude Code)",
            env::var("FAKE_CLAUDE_VERSION").unwrap_or_else(|_| "2.1.248".into())
        );
        return Ok(());
    }
    if args == ["--help"] {
        println!(
            "--tools --restricted --strict-mcp-config --permission-mode --permission-prompt-tool"
        );
        return Ok(());
    }
    if args == ["auth", "status", "--json"] {
        println!(
            "{}",
            json!({"loggedIn":env::var_os("FAKE_CLAUDE_SIGNED_OUT").is_none()})
        );
        return Ok(());
    }
    let value = |flag: &str| {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
    };
    let mut mode = value("--permission-mode").unwrap_or("default").to_owned();
    let mut model = "sonnet".to_owned();
    let mut effort = "medium".to_owned();
    let session = value("--session-id")
        .or_else(|| value("--resume"))
        .unwrap_or_default();
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(record.with_extension("stream"))?;
    for line in std::io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        writeln!(log, "{msg}")?;
        if msg["type"] == "control_request" {
            let request = &msg["request"];
            let mut result = json!({});
            match request["subtype"].as_str().unwrap_or_default() {
                "initialize" => {
                    result = json!({"models":[{"value":"sonnet","displayName":"Sonnet","supportedEffortLevels":["medium","high"]},{"value":"opus","displayName":"Opus","supportedEffortLevels":["medium","high"]}]})
                }
                "get_settings" => {
                    result = json!({"applied":{"model":model,"effort":effort},"effective":{"permissions":{"defaultMode":mode}}})
                }
                "set_permission_mode" => {
                    if request["mode"] == "auto" && env::var_os("FAKE_CLAUDE_NO_AUTO").is_some() {
                        println!(
                            "{}",
                            json!({"type":"control_response","response":{"subtype":"error","request_id":msg["request_id"],"error":"auto not available"}})
                        );
                        continue;
                    }
                    mode = request["mode"].as_str().unwrap().into();
                }
                "set_model" => model = request["model"].as_str().unwrap().into(),
                "apply_flag_settings" => {
                    effort = request["settings"]["effortLevel"].as_str().unwrap().into()
                }
                _ => {}
            }
            println!(
                "{}",
                json!({"type":"control_response","response":{"subtype":"success","request_id":msg["request_id"],"response":result}})
            );
        } else if msg["type"] == "user" {
            let prompt = msg["message"]["content"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item["text"].as_str())
                        .collect::<String>()
                })
                .unwrap_or_else(|| {
                    msg["message"]["content"]
                        .as_str()
                        .unwrap_or_default()
                        .into()
                });
            if prompt.contains("FORGRA_CLAUDE_INTERRUPT") {
                fs::write(record.with_extension("waiting"), "")?;
                continue;
            }
            let schema = fixture_schema_title(&prompt);
            println!(
                "{}",
                json!({"type":"system","subtype":"init","permissionMode":mode,"model":model,"session_id":session,"slash_commands":["compact","help"]})
            );
            let ask_form = prompt.contains("FORGRA_CLAUDE_FORM")
                && prompt.contains("<forgra_plan>")
                && schema.is_none();
            let ask_read = prompt.contains("FORGRA_CLAUDE_READ")
                || (schema.as_deref() == Some("ImplementationResult")
                    && env::var_os("FAKE_CLAUDE_PERMISSION").is_some());
            let transcript = env::var_os("CLAUDE_CONFIG_DIR")
                .map(|home| -> Result<_> {
                    let dir = Path::new(&home)
                        .join("projects")
                        .join(acp_adapter::claude::transcript::escape(&env::current_dir()?));
                    fs::create_dir_all(&dir)?;
                    Ok(dir.join(format!("{session}.jsonl")))
                })
                .transpose()?;
            if ask_form || ask_read {
                if let Some(path) = &transcript {
                    fs::write(path, format!("{msg}\n"))?;
                }
                let decision = permission(Path::new(value("--mcp-config").unwrap()), ask_form)?;
                writeln!(log, "{decision}")?;
                anyhow::ensure!(decision["behavior"] == "allow", "answer unavailable");
            }
            let text = opencode_response_text(&prompt, schema.as_deref())?
                .replace("OpenCode ACP", "Claude Code");
            let answer = json!({"type":"assistant","session_id":session,"message":{"id":"msg-fixture","role":"assistant","model":model,"content":[{"type":"text","text":text}],"usage":{"input_tokens":80,"output_tokens":5}}});
            if let Some(path) = transcript {
                fs::write(path, format!("{msg}\n{answer}\n"))?;
            }
            println!("{answer}");
            println!(
                "{}",
                json!({"type":"result","subtype":"success","result":text,"session_id":session,"total_cost_usd":0.34,"modelUsage":{"sonnet":{"contextWindow":200000}}})
            );
        }
    }
    Ok(())
}
