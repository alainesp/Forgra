use super::{
    recovery::{Pending, State, index},
    run::{Chat, Rpc, string},
    *,
};
use crate::{
    harness_adapters::{
        EffectiveApproval, HarnessLiveAnswer, HarnessQuestionKind, HarnessRequest,
        HarnessStreamEvent, HarnessUserQuestion,
    },
    hashing::sha256_hex,
    log_redaction::redact_secrets,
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
    state.pending = Some(pending);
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

fn muse_question_is_sensitive(q: &Value) -> bool {
    let flagged = [
        "isSecret",
        "is_secret",
        "secret",
        "sensitive",
        "isSensitive",
    ]
    .iter()
    .any(|key| {
        q.get(*key)
            .is_some_and(|flag| flag.as_bool() != Some(false))
    });
    if flagged {
        return true;
    }
    let text = format!(
        "{} {}",
        q["question"].as_str().unwrap_or_default(),
        q["id"].as_str().unwrap_or_default()
    )
    .to_ascii_lowercase();
    [
        "password",
        "secret",
        "token",
        "credential",
        "api key",
        "private key",
    ]
    .iter()
    .any(|keyword| text.contains(keyword))
}

fn muse_selection_bounds(q: &Value) -> Option<(usize, usize)> {
    if q["selection"]["mode"] != "multiple" {
        return None;
    }
    let options = q["options"].as_array().map(Vec::len).unwrap_or_default();
    let min = q["selection"]["minSelections"]
        .as_u64()
        .map_or(1, |v| v as usize);
    let max = q["selection"]["maxSelections"]
        .as_u64()
        .map_or(options, |v| v as usize);
    Some((min, max))
}

/// Recommended selection for one `userInput/request` question, or `None`
/// when it is sensitive, ambiguous or would fail Muse answer validation.
/// The question's transcript identity stays secret for manual answers;
/// sensitivity is judged from the raw request instead.
pub(super) fn muse_auto_selection(
    pending: &Pending,
    raw: &Value,
) -> Option<crate::user_questions::AutoAnswerSelection> {
    crate::user_questions::resolve_recommended_auto_answer(
        &pending.question,
        muse_question_is_sensitive(raw),
        muse_selection_bounds(raw),
    )
    .filter(|selection| input_answer(raw, &selection.payload).is_ok())
}

fn record_muse_auto_answer(
    req: &HarnessRequest,
    chat: &mut Option<&mut dyn Chat>,
    question: HarnessUserQuestion,
    answer: HarnessLiveAnswer,
) -> Result<()> {
    match chat.as_mut() {
        Some(host) => host.auto_answered(&question, &answer),
        None => crate::harness_adapters::AutoAnswerRecorder::new(req).record(question, answer),
    }
}

pub(crate) fn question_at(p: &Value, approval: bool, position: usize) -> Result<Pending> {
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
                let recommended = ["recommended", "isRecommended", "is_recommended"]
                    .iter()
                    .any(|key| o.get(*key).and_then(Value::as_bool) == Some(true));
                options.push(UserQuestionOption {
                    label: redact_secrets(label),
                    description: redact_secrets(o["description"].as_str().unwrap_or_default()),
                    recommended,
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
async fn live_request(
    rpc: &mut Rpc<'_>,
    state: &State,
    p: &Value,
    approval: bool,
) -> Result<Value> {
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

pub(super) async fn dialog(
    rpc: &mut Rpc<'_>,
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
    let auto_allowed = !approval
        && state.pending.is_none()
        && req
            .execution
            .control
            .question_auto_answer
            .auto_answers_recommended();
    // Headless multi-question requests proceed only when every question
    // auto-answers.
    let can_auto_all = auto_allowed
        && (0..count).all(|position| {
            question_at(p, false, position).is_ok_and(|pending| {
                muse_auto_selection(&pending, &p["questions"][position]).is_some()
            })
        });
    ensure!(
        count > 0
            && (count == 1
                || chat.is_some()
                || req.execution.live_question_channels().is_some()
                || can_auto_all),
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
            automatic_approval_decision(req, p, state)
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
            json!({"index":i+1})
        } else if auto_allowed
            && let Some(selection) = muse_auto_selection(&pending, &p["questions"][position])
        {
            record_muse_auto_answer(
                req,
                chat,
                pending.question.clone(),
                selection.to_live_answer(None),
            )?;
            let mut pending = pending;
            crate::acp::tag_question_request(&mut pending.question.question);
            state.pending = Some(pending);
            selection.payload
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

pub(crate) fn input_answer(q: &Value, answer: &Value) -> Result<Value> {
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

fn automatic_approval_decision(req: &HarnessRequest, p: &Value, state: &State) -> Option<bool> {
    if let Some(decision) = review_decision(p, state) {
        return Some(decision);
    }
    // Question Explain never prompts interactively: decline escalated
    // approvals cleanly so the model can finish with its JSON response.
    req.execution.workspace.explanation.then_some(false)
}

// Classify the raw command and every parsed stage. A summary or an unknown
// extension can never establish that a command is safe for Review.
fn review_decision(p: &Value, state: &State) -> Option<bool> {
    use crate::harness_adapters::codex_approval_decision;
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
        return Some(true);
    }
    if subject["kind"] != "shell" {
        return None;
    }
    let command = raw["command"].as_str()?;
    let decision = codex_approval_decision(
        EffectiveApproval::LocalAuto,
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
    if !matches!(
        p["toolName"].as_str(),
        Some("shell" | "bash" | "powershell")
    ) || !subject_fields(&["kind", "command", "stages", "workspaceRoot"])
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

pub(super) async fn resume_pending(rpc: &mut Rpc<'_>, state: &State, start: &Value) -> Result<()> {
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
    if let Some(i) = rpc.buffered_position(method, key, &full[key]) {
        let event = rpc
            .take_buffered_at(i)
            .context("Missing Muse presentation")?;
        ensure!(
            question(&event["params"], approval)?.identity == saved.identity,
            "Changed Muse presentation"
        );
        rpc.push_front_event(event);
    } else {
        rpc.push_front_event(json!({"method":method,"params":full}));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_question_recommended_sensitivity_and_selection_bounds() {
        let req = json!({"questions":[
            {
                "id":"pick",
                "question":"Which?",
                "selection":{"mode":"single"},
                "options":[
                    {"label":"Alpha","recommended":true},
                    {"label":"Beta","isRecommended":false}
                ]
            },
            {
                "id":"token-choice",
                "question":"Enter API token",
                "selection":{"mode":"multiple","minSelections":2,"maxSelections":3},
                "options":[{"label":"One"},{"label":"Two"},{"label":"Three"}]
            }
        ]});
        let pending = question_at(&req, false, 0).unwrap();
        assert!(pending.question.options[0].recommended);
        assert!(!pending.question.options[1].recommended);
        let selection = muse_auto_selection(&pending, &req["questions"][0]).unwrap();
        assert_eq!(selection.selected_index, 0);
        // The dialog submits the raw selection payload through `input_answer`.
        assert_eq!(
            input_answer(&req["questions"][0], &selection.payload).unwrap(),
            json!({"questionId":"pick","selectedLabel":"Alpha"})
        );
        assert!(muse_question_is_sensitive(&req["questions"][1]));
        assert_eq!(muse_selection_bounds(&req["questions"][1]), Some((2, 3)));
        assert_eq!(muse_selection_bounds(&req["questions"][0]), None);

        let multi = json!({"questions":[{
            "id":"pick-many",
            "question":"Which tools?",
            "selection":{"mode":"multiple","minSelections":1,"maxSelections":2},
            "options":[
                {"label":"One","recommended":true},
                {"label":"Two","is_recommended":true},
                {"label":"Three","recommended":true}
            ]
        }]});
        let raw = &multi["questions"][0];
        let pending = question_at(&multi, false, 0).unwrap();
        // Three recommended choices exceed maxSelections, so the user decides.
        assert!(muse_auto_selection(&pending, raw).is_none());
        let mut within = multi.clone();
        within["questions"][0]["selection"]["maxSelections"] = json!(3);
        let raw = &within["questions"][0];
        let pending = question_at(&within, false, 0).unwrap();
        let selection = muse_auto_selection(&pending, raw).unwrap();
        assert_eq!(selection.selected_indices, vec![0, 1, 2]);
        assert_eq!(
            input_answer(raw, &selection.payload).unwrap()["selectedLabels"],
            json!(["One", "Two", "Three"])
        );
    }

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
    fn muse_explanation_denies_escalated_approvals_without_prompting() {
        let req = HarnessRequest {
            harness: crate::workflows::types::HarnessKind::Muse,
            harness_role: Some(crate::workflows::types::HarnessRole::Explain),
            step_id: "tui_question_explain".into(),
            skill: None,
            skill_source: None,
            prompt: "explain".into(),
            image_attachments: Vec::new(),
            cwd: camino::Utf8PathBuf::from("."),
            output_schema: json!({}),
            output_format: crate::workflows::types::StepArtifactFormat::Json,
            timeout: Duration::from_secs(30),
            mode: crate::workflows::types::StepMode::Mutating,
            permission: crate::workflows::types::PermissionPosture::WorkspaceWrite,
            options: Default::default(),
            execution: Default::default(),
        };
        let mut expl_req = req.clone();
        expl_req.execution.workspace.explanation = true;
        expl_req.execution.workspace.verified_implementation = true;
        let policy = super::super::policy::Policy::resolve(&expl_req, false).unwrap();
        let state = State {
            version: 1,
            owner: camino::Utf8PathBuf::new(),
            workspace: camino::Utf8PathBuf::from("."),
            cwd: camino::Utf8PathBuf::from("."),
            target: None,
            invocation: "tui_question_explain".into(),
            policy,
            session: "s1".into(),
            cursor: String::new(),
            command: None,
            turn: Some("t1".into()),
            complete: false,
            attempt: 1,
            prompt_sha256: None,
            result: None,
            model: None,
            effort: None,
            forked_from: None,
            turn_cursor: None,
            activity: Default::default(),
            pending: None,
            clarification: false,
            head: None,
            index: None,
            edits: None,
        };
        let approval_params = json!({
            "toolName": "shell",
            "subject": {"kind": "shell"},
            "rawArgs": r#"{"command":"curl https://example.com"}"#
        });

        // Ordinary writable requests wait for interactive confirmation.
        assert_eq!(
            automatic_approval_decision(&req, &approval_params, &state),
            None
        );
        // Question Explain declines escalated approvals cleanly without prompting.
        assert_eq!(
            automatic_approval_decision(&expl_req, &approval_params, &state),
            Some(false)
        );
    }
}
