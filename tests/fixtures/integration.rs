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
        ("integration", "agy", Some("acp")) => run_fake_acp(record),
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

fn schema_title(prompt: &str) -> Option<String> {
    let (_, schema) = prompt.rsplit_once("\n\nRespond with JSON matching this schema:\n")?;
    let value: Value = serde_json::from_str(schema).ok()?;
    value["title"].as_str().map(str::to_owned)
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

fn run_fake_acp(record_path: &Path) -> Result<()> {
    let model = json!({"id":"model","category":"model","type":"select","currentValue":"Gemini 3.5 Flash","options":[{"name":"Gemini 3.5 Flash","value":"Gemini 3.5 Flash"}]});
    let thinking = json!({"id":"thought_level","category":"thought_level","type":"select","currentValue":"High","options":[{"name":"High","value":"High"},{"name":"Low","value":"Low"}]});
    let settings = json!({"sessionId":"fixture-acp","modes":{"availableModes":[{"id":"plan"},{"id":"default"},{"id":"auto"}],"currentModeId":"default"},"configOptions":[model,thinking]});
    let mut pending = Value::Null;
    let mut resumed = false;
    let mut plan_mode = false;
    let mut partial_edit = false;
    let mut resolving_conflict = false;
    let mut commit_message_permission = false;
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
                let schema = schema_title(prompt);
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
                partial_edit = schema.as_deref() == Some("ImplementationResult")
                    && env::var_os("FORGRA_FAKE_ACP_PARTIAL").is_some();
                resolving_conflict = schema.as_deref() == Some("ConflictResolutionResult");
                commit_message_permission = schema.as_deref() == Some("CommitMessage")
                    && env::var_os("FORGRA_FAKE_ACP_GIT_PERMISSION").is_some();
                if partial_edit && env::var("FORGRA_FAKE_ACP_PARTIAL").as_deref() != Ok("no-edit") {
                    if resumed {
                        anyhow::ensure!(
                            fs::read_to_string(IMPLEMENTATION_FILE)? == IMPLEMENTATION_CONTENT,
                            "partial edit was lost"
                        );
                    } else {
                        fs::write(IMPLEMENTATION_FILE, IMPLEMENTATION_CONTENT)?;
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
                    if !partial_edit && !resolving_conflict && !commit_message_permission {
                        update(
                            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial answer\n"}}),
                        );
                    }
                    println!(
                        "{}",
                        json!({"jsonrpc":"2.0","id":"permission-1","method":"session/request_permission","params":{"sessionId":"fixture-acp","toolCall":{"toolCallId":"read"},"options":[{"optionId":"this-one","kind":"allow_once","name":"Allow once"},{"optionId":"deny","kind":"reject_once","name":"Deny"}]}})
                    );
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
                let text = if resolving_conflict {
                    anyhow::ensure!(
                        message.pointer("/result/outcome/optionId") == Some(&json!("this-one")),
                        "resolver permission declined"
                    );
                    fs::write(IMPLEMENTATION_FILE, "resolved fixture change\n")?;
                    anyhow::ensure!(
                        std::process::Command::new("git")
                            .args(["add", "--", IMPLEMENTATION_FILE])
                            .status()?
                            .success(),
                        "staging fixture resolution"
                    );
                    json!({"resolved":true,"remaining_paths":[],"summary":"resolved fixture change","blocker":null}).to_string()
                } else if partial_edit {
                    fake_json_value_for_schema(Some("ImplementationResult")).to_string()
                } else if commit_message_permission {
                    anyhow::ensure!(
                        message.pointer("/result/outcome/optionId") == Some(&json!("this-one")),
                        "commit message permission declined"
                    );
                    fake_json_value_for_schema(Some("CommitMessage")).to_string()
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
        Some("PlanDifficulty") => json!({
            "difficulty": "low",
            "reason": "The plan describes a local edit. Its output can be checked directly."
        }),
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
mod tests {
    use super::*;
    #[test]
    fn only_explicit_implementation_schema_mutates() {
        let temp = tempfile::tempdir().unwrap();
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
    fn identity_accepts_version_and_rejects_exec() {
        let path = Path::new(".");
        run("identity", "codex", &["--version".into()], path).unwrap();
        assert!(run("identity", "codex", &["exec".into()], path).is_err());
    }

    #[test]
    fn records_launch_and_prompt() {
        let mut record = tempfile::NamedTempFile::new().unwrap();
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
