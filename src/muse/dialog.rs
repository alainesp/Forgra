use super::{
    recovery::{Pending, State, index},
    run::{Chat, Rpc, string},
    *,
};
use crate::{
    harness_adapters::{
        HarnessLiveAnswer, HarnessQuestionKind, HarnessRequest, HarnessStreamEvent,
        HarnessUserQuestion,
    },
    log_redaction::redact_secrets,
    trust_store::sha256_hex,
    workflows::types::UserQuestionOption,
};
use anyhow::bail;

pub(super) async fn ask(
    req: &HarnessRequest,
    chat: &mut Option<&mut dyn Chat>,
    state: &mut State,
    mut pending: Pending,
) -> Result<Option<Value>> {
    if let Some(previous) = &state.pending
        && previous.identity == pending.identity
    {
        ensure!(
            previous.submitted.is_none(),
            "Muse decision delivery uncertain"
        );
        if let Some(answer) = &previous.answer {
            ensure!(
                previous.choices == pending.choices
                    && previous.question.kind == pending.question.kind,
                "Muse decision options changed"
            );
            previous.validate(answer)?;
            return Ok(Some(answer.clone()));
        }
    }
    let token = crate::acp::tag_question_request(&mut pending.question.question);
    let question = pending.question.clone();
    let first = state.pending.is_none();
    state.pending = Some(pending);
    if first
        && (!state.owner.as_str().is_empty()
            || question.kind == HarnessQuestionKind::MusePermission)
    {
        state.snapshot()?;
    }
    state.save()?;
    let answer = if let Some(host) = chat.as_mut() {
        host.question(question).await?.answer
    } else if req.execution.live_question_channels().is_some() {
        workflow_question(req, question, &token).await?.answer
    } else {
        ensure!(
            !state.owner.as_str().is_empty(),
            "Muse requires interaction. Retry in the TUI."
        );
        return Ok(None);
    };
    state.pending.as_ref().unwrap().validate(&answer)?;
    Ok(Some(answer))
}

pub(super) async fn workflow_question(
    req: &HarnessRequest,
    question: HarnessUserQuestion,
    token: &str,
) -> Result<HarnessLiveAnswer> {
    let (sender, receiver) = req
        .execution
        .live_question_channels()
        .context("Missing Muse question owner")?;
    sender
        .send(HarnessStreamEvent::UserQuestion {
            step_id: req.step_id.clone(),
            batch: question.into(),
        })
        .context("Muse question owner closed")?;
    loop {
        match receiver
            .lock()
            .map_err(|_| anyhow::anyhow!("Muse answer channel poisoned"))?
            .try_recv()
        {
            Ok(answer) if answer.answer["acpRequest"] == token => return Ok(answer),
            Ok(_) | Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(_) => bail!("Muse question closed"),
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn question(p: &Value, approval: bool) -> Result<Pending> {
    question_at(p, approval, 0)
}
fn question_at(p: &Value, approval: bool, position: usize) -> Result<Pending> {
    let mut options = vec![];
    let mut choices = vec![];
    let (question, kind) = if approval {
        string(p, "approvalId")?;
        ensure!(
            p["currentRequirementId"]["approvalId"] == p["approvalId"]
                && p["currentRequirementId"]["sourceIndex"].is_u64(),
            "Muse approval missing requirement"
        );
        for c in p["availableChoices"]
            .as_array()
            .context("Missing Muse choices")?
        {
            if c["scope"] == "once"
                && matches!(
                    c["decision"].as_str(),
                    Some("approved" | "denied" | "abort")
                )
            {
                let id = string(c, "choiceId")?;
                ensure!(
                    !choices.iter().any(|choice| choice == id),
                    "Ambiguous Muse approval choice"
                );
                choices.push(id.into());
                options.push(UserQuestionOption {
                    label: format!(
                        "{} — {}",
                        string(c, "decision")?,
                        redact_secrets(string(c, "label")?)
                    ),
                    description: "Once".into(),
                    recommended: false,
                });
            }
        }
        ensure!(!choices.is_empty(), "No one-time Muse choices");
        (
            format!(
                "Muse permission for {}\n{}\nArguments: {}\nAnswer with museRequest and a one-based index.",
                p["toolName"], p["subject"], p["rawArgs"]
            ),
            HarnessQuestionKind::MusePermission,
        )
    } else {
        let questions = p["questions"]
            .as_array()
            .context("Missing Muse questions")?;
        let q = questions.get(position).context("Missing Muse question")?;
        if let Some(list) = q["options"].as_array() {
            for o in list {
                let label = string(o, "label")?;
                choices.push(sha256_hex(label.as_bytes()));
                options.push(UserQuestionOption {
                    label: redact_secrets(label),
                    description: redact_secrets(o["description"].as_str().unwrap_or_default()),
                    recommended: false,
                });
            }
        }
        let other_index = Some(options.len());
        options.push(UserQuestionOption {
            label: "Other".into(),
            description: "Write an answer".into(),
            recommended: false,
        });
        (
            string(q, "question")?.into(),
            HarnessQuestionKind::MuseInput {
                other_index,
                multi: q["selection"]["mode"] == "multiple",
            },
        )
    };
    let mut identity = p.clone();
    if let Some(obj) = identity.as_object_mut() {
        obj.remove("viewCursor");
        obj.remove("sourceRange");
    }
    Ok(Pending {
        identity: sha256_hex(&serde_json::to_vec(&(identity, position))?),
        choices,
        answer: None,
        submitted: None,
        question: HarnessUserQuestion {
            kind,
            question: redact_secrets(&question),
            options,
            explain: (!approval).then(|| {
                let mut identity = crate::user_questions::ExplainIdentity::new(false);
                identity.secret = true;
                identity
            }),
            restored_indices: vec![],
        },
    })
}

// Updated notifications carry only a partial approval. Resolve them back to
// the full action and check the same snapshot immediately before submission.
async fn live_request(rpc: &mut Rpc, state: &State, p: &Value, approval: bool) -> Result<Value> {
    let (list, key) = if approval {
        ("approvals", "approvalId")
    } else {
        ("userInputs", "userInputId")
    };
    let pending = rpc
        .call("approval/listPending", json!({"sessionId":state.session}))
        .await?;
    let id = string(p, key)?;
    let mut matches = pending[list]
        .as_array()
        .context("Invalid Muse pending list")?
        .iter()
        .filter(|r| {
            r[key] == id && r["sessionId"] == state.session && r["turnId"] == json!(state.turn)
        });
    let request = matches
        .next()
        .context("Muse request expired. Retry interactively.")?;
    ensure!(matches.next().is_none(), "Ambiguous Muse request");
    Ok(request.clone())
}

#[derive(Debug, thiserror::Error)]
#[error("Muse authorization changed. No answer was sent. Check repository grants and retry.")]
pub(super) struct AnswerBlocked;

pub(super) async fn dialog(
    rpc: &mut Rpc,
    req: &HarnessRequest,
    chat: &mut Option<&mut dyn Chat>,
    state: &mut State,
    event: &Value,
) -> Result<Option<HarnessUserQuestion>> {
    let p = &event["params"];
    let approval = event["method"] != "userInput/request";
    ensure!(
        p["sessionId"] == state.session
            && (p["turnId"] == json!(state.turn) || event["method"] == "approval/updated"),
        "Foreign Muse request"
    );
    // Judge progress is not a presentation. It can race a native resolution.
    if event["method"] == "approval/updated" && p["change"]["kind"] != "stageResolved" {
        return Ok(None);
    }
    let full;
    let p = if event["method"] == "approval/updated" {
        full = live_request(rpc, state, p, true).await?;
        ensure!(
            full["currentRequirementId"] == p["currentRequirementId"],
            "Stale Muse stage"
        );
        &full
    } else {
        p
    };
    let count = if approval {
        1
    } else {
        p["questions"]
            .as_array()
            .context("Missing Muse questions")?
            .len()
    };
    ensure!(
        count > 0
            && (count == 1 || chat.is_some() || req.execution.live_question_channels().is_some()),
        "Muse interview needs a live question owner. Retry in the TUI."
    );
    if let Some(id) = event.get("id") {
        rpc.send(json!({"jsonrpc":"2.0","id":id,"result":{}}))
            .await?;
    }
    let mut responses = vec![];
    for position in 0..count {
        let pending = question_at(p, approval, position)?;
        if let Some(saved) = &state.pending
            && (position == 0 && saved.identity != pending.identity || saved.submitted.is_some())
        {
            bail!("Muse request changed or delivery uncertain. Retry for a fresh decision.")
        }
        let automatic = if approval && state.pending.is_none() {
            review_decision(p, state)
        } else {
            None
        };
        let answer = if let Some(approve) = automatic {
            let decision = if approve { "approved" } else { "denied" };
            let choices = p["availableChoices"]
                .as_array()
                .context("Missing Muse choices")?;
            let choice = choices
                .iter()
                .find(|c| c["decision"] == decision && c["scope"] == "once")
                .or_else(|| {
                    choices
                        .iter()
                        .find(|c| !approve && c["decision"] == "abort" && c["scope"] == "once")
                })
                .context("Required one-time Muse choice unavailable")?;
            let i = pending
                .choices
                .iter()
                .position(|id| id == &choice["choiceId"])
                .context("Missing Muse choice")?;
            let mut pending = pending;
            crate::acp::tag_question_request(&mut pending.question.question);
            state.pending = Some(pending);
            state.snapshot()?;
            json!({"index":i+1})
        } else {
            let Some(answer) = ask(req, chat, state, pending).await? else {
                return Ok(state.pending.as_ref().map(|p| p.question.clone()));
            };
            answer
        };
        if approval {
            responses.push(answer)
        } else {
            responses.push(input_answer(&p["questions"][position], &answer)?);
        }
    }
    let live = live_request(rpc, state, p, approval).await?;
    if approval {
        state.verify_snapshot()?;
    }
    if let Some(host) = chat.as_ref() {
        host.verify_permissions().context(AnswerBlocked)?;
    }
    state
        .policy
        .recheck(req, chat.is_some())
        .context(AnswerBlocked)?;
    let current = state.pending.as_mut().context("Missing Muse request")?;
    ensure!(
        question_at(&live, approval, count - 1)?.identity == current.identity,
        "Muse request changed. Retry for a fresh decision."
    );
    let command = Uuid::now_v7();
    let (method, key, mut params) = if approval {
        (
            "approval/decide",
            "approvalId",
            json!({"requirementId":p["currentRequirementId"],"choiceId":current.choices[index(&responses[0])?]}),
        )
    } else {
        (
            "userInput/answer",
            "userInputId",
            json!({"answers":responses}),
        )
    };
    params[key] = json!(string(p, key)?);
    params["sessionId"] = json!(state.session);
    params["commandId"] = json!(command);
    current.submitted = Some(command);
    state.save()?;
    let ack = rpc.call(method, params).await?;
    ensure!(
        ack["status"] == "accepted" && ack["commandId"] == json!(command) && ack[key] == p[key],
        "Muse answer not confirmed"
    );
    state.pending = None;
    state.save()?;
    Ok(None)
}

fn input_answer(q: &Value, answer: &Value) -> Result<Value> {
    let mut item = json!({"questionId":string(q,"id")?});
    let options = q["options"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let notes = answer["notes"]
        .as_str()
        .or(answer.as_str())
        .filter(|s| !s.trim().is_empty());
    ensure!(
        notes.is_none_or(|s| s.chars().count() <= 500),
        "Invalid Muse input length"
    );
    let multi = q["selection"]["mode"] == "multiple";
    let mut indices = if multi {
        answer["indices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| index(&json!({"index":i})))
            .collect::<Result<Vec<_>>>()?
    } else if answer.get("index").is_some() {
        vec![index(answer)?]
    } else {
        vec![]
    };
    if indices == [options.len()] && notes.is_some() {
        indices.clear();
    }
    if indices.is_empty() {
        item["freeText"] = json!(notes.context("Missing Muse answer")?);
    } else {
        let labels = indices
            .iter()
            .map(|&i| string(options.get(i).context("Invalid Muse selection")?, "label"))
            .collect::<Result<Vec<_>>>()?;
        if multi {
            let count = labels.len() as u64;
            ensure!(
                count >= q["selection"]["minSelections"].as_u64().unwrap_or(1)
                    && count
                        <= q["selection"]["maxSelections"]
                            .as_u64()
                            .unwrap_or(options.len() as u64)
                    && labels
                        .iter()
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == labels.len(),
                "Invalid Muse selections"
            );
            item["selectedLabels"] = json!(labels);
        } else {
            item["selectedLabel"] = json!(labels[0]);
        }
        if let Some(note) = notes {
            item["note"] = json!(note);
        }
    }
    Ok(item)
}

// Classify the raw command and every parsed stage. A summary or an unknown
// extension can never establish that a command is safe for Review.
fn review_decision(p: &Value, state: &State) -> Option<bool> {
    use crate::harness_adapters::{ApprovalPolicy, codex_approval_decision};
    if state.policy.write || !state.policy.shell {
        return None;
    }
    let subject = &p["subject"];
    if p["protectedWrite"] == true
        || subject["access"] == "write"
        || matches!(
            p["toolName"].as_str(),
            Some("write" | "edit" | "apply_patch" | "write_file" | "delete_file")
        )
    {
        return Some(false);
    }
    let raw: Value = serde_json::from_str(p["rawArgs"].as_str()?).ok()?;
    let cwd = &state.cwd;
    let extra = p.as_object()?.keys().any(|key| {
        !matches!(
            key.as_str(),
            "approvalId"
                | "availableChoices"
                | "currentRequirementId"
                | "itemId"
                | "judgeEscalated"
                | "protectedWrite"
                | "rawArgs"
                | "reviewerReason"
                | "sessionId"
                | "sourceRange"
                | "subject"
                | "taskId"
                | "toolCallId"
                | "toolName"
                | "turnId"
                | "viewCursor"
        )
    });
    let subject_fields = |allowed: &[&str]| {
        subject
            .as_object()
            .is_some_and(|s| s.keys().all(|key| allowed.contains(&key.as_str())))
    };
    if subject["kind"] == "fileAccess"
        && subject["access"] == "read"
        && raw["path"] == subject["path"]
        && matches!(p["toolName"].as_str(), Some("read" | "read_file"))
        && subject["toolName"] == p["toolName"]
        && !extra
        && p["protectedWrite"] == false
        && raw.as_object()?.len() == 1
        && state.workspace == *cwd
        && subject_fields(&["kind", "toolName", "access", "path"])
    {
        let path = subject["path"].as_str()?;
        let canonical = cwd.join(path).canonicalize_utf8().ok()?;
        let root = cwd.canonicalize_utf8().ok()?;
        if !canonical.starts_with(&root)
            || crate::harness_adapters::sensitive_path_within_workspace(&canonical, &root)
        {
            return Some(false);
        }
        return (state.policy.requested != Some(ApprovalPolicy::AskUser)).then_some(true);
    }
    if subject["kind"] != "shell" {
        return None;
    }
    let command = raw["command"].as_str()?;
    let decision = codex_approval_decision(
        ApprovalPolicy::Auto,
        "item/commandExecution/requestApproval",
        &raw,
        cwd,
    )
    .approved();
    let words = shell_words::split(command).ok()?;
    let writes = |words: &[String]| {
        let name = words
            .first()
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        matches!(
            name.as_str(),
            "touch"
                | "rm"
                | "mv"
                | "cp"
                | "mkdir"
                | "tee"
                | "del"
                | "remove-item"
                | "set-content"
                | "add-content"
                | "out-file"
                | "new-item"
                | "write"
                | "chmod"
                | "rmdir"
        ) || name == "git"
            && words.get(1).is_some_and(|s| {
                matches!(
                    s.as_str(),
                    "add"
                        | "commit"
                        | "checkout"
                        | "reset"
                        | "restore"
                        | "clean"
                        | "apply"
                        | "rm"
                        | "mv"
                        | "switch"
                        | "merge"
                        | "rebase"
                        | "pull"
                        | "push"
                )
            })
    };
    if decision == Some(false)
        || writes(&words)
        || command.contains('>')
        || command
            .to_ascii_lowercase()
            .contains("[system.io.file]::write")
    {
        return Some(false);
    }
    let stages = subject["stages"].as_array()?;
    for stage in stages {
        let argv: Vec<String> = serde_json::from_value(stage["argv"].clone()).ok()?;
        if writes(&argv) {
            return Some(false);
        }
    }
    let powershell = p["toolName"] == "powershell";
    let workspace = camino::Utf8Path::new(subject["workspaceRoot"].as_str()?);
    if state.policy.requested == Some(ApprovalPolicy::AskUser)
        || !matches!(
            p["toolName"].as_str(),
            Some("shell" | "bash" | "powershell")
        )
        || !subject_fields(&["kind", "command", "stages", "workspaceRoot"])
        || p["protectedWrite"] != false
        || subject["command"] != command
        || workspace.canonicalize_utf8().ok()? != state.workspace.canonicalize_utf8().ok()?
        || *cwd != state.workspace
        || raw
            .as_object()?
            .keys()
            .any(|k| !matches!(k.as_str(), "command" | "cwd" | "timeout" | "description"))
        || extra
        || p["currentRequirementId"]["sourceIndex"] != 0
        || words
            .first()?
            .chars()
            .any(|c| !c.is_ascii_alphanumeric() && c != '-')
    {
        return None;
    }
    // Windows PowerShell can supply an empty stage array. Limit that path
    // to exact, argument-free inspection shapes observed on this host.
    if powershell && stages.is_empty() {
        return match command {
            "git status" | "git status --short" | "git diff --stat" | "git ls-files"
            | "Get-Location" => decision,
            _ => None,
        };
    }
    if stages.len() != 1
        || stages[0].as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "argv"
                    | "argvComplete"
                    | "position"
                    | "requirementId"
                    | "resolution"
                    | "suggestedPrefix"
                    | "totalStages"
            )
        })
        || stages[0]["argvComplete"] != true
        || stages[0]["argv"] != json!(words)
        || stages[0]["requirementId"] != p["currentRequirementId"]
        || stages[0]["position"] != 1
        || stages[0]["totalStages"] != 1
        || stages[0]["resolution"]["kind"] != "unresolved"
    {
        return None;
    }
    decision
}

pub(super) async fn resume_pending(rpc: &mut Rpc, state: &State, start: &Value) -> Result<()> {
    let saved = state.pending.as_ref().context("Missing saved request")?;
    ensure!(
        saved.submitted.is_none(),
        "Muse decision delivery uncertain. Inspect before retrying."
    );
    let approval = saved.question.kind == HarnessQuestionKind::MusePermission;
    let (kind, key, method) = if approval {
        ("approval", "approvalId", "approval/request")
    } else {
        ("userInput", "userInputId", "userInput/request")
    };
    let mut found = None;
    for pointer in start["pendingRequests"]
        .as_array()
        .context("Missing Muse pending requests")?
    {
        if pointer["kind"] != kind {
            continue;
        }
        let full = live_request(rpc, state, pointer, approval).await?;
        if question(&full, approval)?.identity == saved.identity {
            ensure!(found.is_none(), "Ambiguous resumed Muse request");
            found = Some(full);
        }
    }
    let full = found.context("Muse request changed or expired. Retry for a fresh decision.")?;
    // A host can also reissue a presentation while listPending is in flight.
    if let Some(i) = rpc
        .events
        .iter()
        .position(|e| e["method"] == method && e["params"][key] == full[key])
    {
        let event = rpc.events.remove(i).unwrap();
        ensure!(
            question(&event["params"], approval)?.identity == saved.identity,
            "Changed Muse presentation"
        );
        rpc.events.push_front(event);
    } else {
        rpc.events
            .push_front(json!({"method":method,"params":full}));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::muse::Recovery;
    #[test]
    fn muse_input_preserves_notes_selections_and_native_labels() {
        let req = json!({"questions":[
            {"id":"first","question":"Which?","selection":{"mode":"single"},"options":[{"label":"api_key=supersecret"},{"label":"blue"}]},
            {"id":"second","question":"Which two?","selection":{"mode":"multiple","minSelections":2,"maxSelections":2},"options":[{"label":"one"},{"label":"two"}]}
        ]});
        let q = question(&req, false).unwrap();
        assert!(!serde_json::to_string(&q).unwrap().contains("supersecret"));
        let next = question_at(&req, false, 1).unwrap();
        assert_ne!(q.identity, next.identity);
        for q in [q.question, next.question] {
            let event = q.explain.unwrap().submission(
                &q.question,
                "private reply",
                0,
                &[],
                Some("private note"),
            );
            assert!(event.body().contains("[REDACTED]"));
            let recorded = crate::artifacts::encode_transcript_event(&event).unwrap();
            assert!(!recorded.contains("private"));
        }
        let first = &req["questions"][0];
        assert_eq!(
            input_answer(first, &json!({"index":1,"notes":"extra"})).unwrap(),
            json!({"questionId":"first","selectedLabel":"api_key=supersecret","note":"extra"})
        );
        assert_eq!(
            input_answer(first, &json!({"index":3,"notes":"other"})).unwrap(),
            json!({"questionId":"first","freeText":"other"})
        );
        let second = &req["questions"][1];
        assert_eq!(
            input_answer(second, &json!({"index":3,"indices":[2,1],"notes":"extra"})).unwrap(),
            json!({"questionId":"second","selectedLabels":["two","one"],"note":"extra"})
        );
        for indices in [json!([1]), json!([1, 1]), json!([1, 3])] {
            assert!(input_answer(second, &json!({"indices":indices})).is_err());
        }
    }

    #[test]
    fn muse_queue_permission_requires_one_time_choice_and_exact_owner() {
        let (_tmp, root) = crate::test_support::temp_git_repo();
        let path = root.join("queue-muse.json");
        let mut request = json!({"approvalId":"a","currentRequirementId":{"approvalId":"a","sourceIndex":0},"toolName":"shell","rawArgs":{"argv":["git","status"]},"subject":{"kind":"command"},"availableChoices":[{"scope":"session","decision":"approvedForSession","choiceId":"all","label":"Always"},{"scope":"once","decision":"approved","choiceId":"one","label":"Once"}]});
        let mut pending = question(&request, true).unwrap();
        assert_eq!(pending.choices, ["one"]);
        request["currentRequirementId"]["sourceIndex"] = json!(1);
        assert_ne!(pending.identity, question(&request, true).unwrap().identity);
        let token = crate::acp::tag_question_request(&mut pending.question.question);
        let text = pending.question.question.clone();
        let mut state = State {
            version: 1,
            owner: path.clone(),
            workspace: root.clone(),
            cwd: root.clone(),
            target: Some(root.clone()),
            invocation: "queue_conflict_resolution".into(),
            policy: crate::muse_trust::Policy {
                write: true,
                shell: true,
                trusted: false,
                unsandboxed: false,
                mode: "onRequest".into(),
                requested: None,
            },
            session: "s".into(),
            cursor: "opaque".into(),
            turn: Some("t".into()),
            command: Some(Uuid::now_v7()),
            complete: false,
            result: None,
            attempt: 0,
            prompt_sha256: None,
            model: None,
            effort: None,
            forked_from: None,
            turn_cursor: None,
            activity: Default::default(),
            pending: Some(pending),
            clarification: false,
            head: None,
            index: None,
            edits: None,
        };
        state.policy.write = false;
        let mut shell = json!({"toolName":"shell","protectedWrite":false,"rawArgs":json!({"command":"git status"}).to_string(),
            "currentRequirementId":{"approvalId":"a","sourceIndex":0},
            "subject":{"kind":"shell","workspaceRoot":root,"command":"git status","stages":[{"argv":["git","status"],"argvComplete":true,"position":1,"totalStages":1,"resolution":{"kind":"unresolved"},"requirementId":{"approvalId":"a","sourceIndex":0}}]}});
        assert_eq!(review_decision(&shell, &state), Some(true));
        for raw in [
            json!({"command":"git status","permissions":["network"]}),
            json!({"command":"git status","cwd":".."}),
            json!({"command":"git status","paths":["../x"]}),
        ] {
            let mut changed = shell.clone();
            changed["rawArgs"] = json!(raw.to_string());
            assert_ne!(review_decision(&changed, &state), Some(true));
        }
        let mut elevated = shell.clone();
        elevated["subject"]["stages"][0]["privileges"] = json!(["network"]);
        assert_eq!(review_decision(&elevated, &state), None);
        shell["subject"]["stages"][0]["argvComplete"] = json!(false);
        assert_eq!(review_decision(&shell, &state), None);
        shell["subject"]["stages"][0]["argvComplete"] = json!(true);
        state.policy.requested = Some(crate::harness_adapters::ApprovalPolicy::AskUser);
        assert_eq!(review_decision(&shell, &state), None);
        shell["rawArgs"] = json!(json!({"command":"touch file"}).to_string());
        assert_eq!(review_decision(&shell, &state), Some(false));
        state.policy.write = true;
        assert_eq!(review_decision(&shell, &state), None);
        state.snapshot().unwrap();
        state.save().unwrap();
        let answer = json!({"museRequest":token,"index":1});
        assert!(Recovery::answer(&path, &text, &answer).is_err());
        state.policy.unsandboxed = true;
        state.save().unwrap();
        assert!(Recovery::answer(&path, &text, &answer).is_err());
        use crate::muse_trust::{Action, Scope, update};
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
        update(&root, Action::Grant, Some(Scope::Workspace)).unwrap();
        assert!(Recovery::answer(&path, &text, &answer).is_err());
        update(&root, Action::Revoke, Some(Scope::Workspace)).unwrap();
        let pending = Recovery::load(&path).unwrap().pending.unwrap();
        assert!(pending.answer.is_none());
        Recovery::validate_queue(&path, &token).unwrap();
        assert!(Recovery::validate_queue(&path, "wrong").is_err());
        assert!(Recovery::validate_queue(&root.join("missing.json"), &token).is_err());
        for bad in [
            json!("yes"),
            json!({"museRequest":"old","index":1}),
            json!({"museRequest":token,"index":2}),
            json!({"museRequest":token,"index":1,"indices":[1]}),
            json!({"museRequest":token,"index":1,"notes":"private text"}),
        ] {
            assert!(Recovery::answer(&path, &text, &bad).is_err());
        }
        Recovery::answer(
            &path,
            &text,
            &json!({"museRequest":token,"index":1,"answer":"sensitive label"}),
        )
        .unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("sensitive label")
        );
        assert_eq!(
            Recovery::load(&path).unwrap().pending.unwrap().answer,
            Some(answer)
        );
        assert!(Recovery::thread(&path).is_err());
        let foreign = root.join("foreign.json");
        std::fs::copy(&path, &foreign).unwrap();
        assert!(Recovery::validate(&foreign).is_err());
        std::fs::write(&foreign, "{").unwrap();
        let error = Recovery::validate_queue(&foreign, &token).unwrap_err();
        assert!(!error.is::<serde_json::Error>());
        assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "{");
        Recovery::retry(&path).unwrap();
        assert!(!path.exists());
    }
}
