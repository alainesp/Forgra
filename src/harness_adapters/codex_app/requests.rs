use std::io::{self, IsTerminal, Write as _};

use super::super::deps::*;
use super::super::*;
use super::messages::append_stderr;
use super::params::codex_workspace_root;
use crate::codex_process_pool::CodexPooledClient;
use crate::harness_output::BoundedTextTail;
use serde_json::json;

/// Selection for an eligible question when `Use recommended` is enabled.
/// Codex questions always carry an identity; secret ones never auto-answer.
fn codex_auto_selection(
    request: &HarnessRequest,
    question: &HarnessUserQuestion,
) -> Option<crate::user_questions::AutoAnswerSelection> {
    if !request
        .execution
        .control
        .question_auto_answer
        .auto_answers_recommended()
        || question
            .explain
            .as_ref()
            .is_none_or(|explain| explain.secret)
    {
        return None;
    }
    crate::user_questions::resolve_recommended_auto_answer(question, false, None)
}

/// Records the auto-answer and returns the Codex reply text.
fn codex_auto_answer(
    request: &HarnessRequest,
    question: HarnessUserQuestion,
    selection: &crate::user_questions::AutoAnswerSelection,
) -> Result<String> {
    let live = selection.to_live_answer(None);
    let text = codex_live_answer_text(&live, &question.options);
    AutoAnswerRecorder::new(request).record(question, live)?;
    Ok(text)
}

pub(super) fn codex_batch_all_auto_answerable(
    request: &HarnessRequest,
    batch: &HarnessQuestionBatch,
) -> bool {
    std::iter::once(&batch.first)
        .chain(&batch.remaining)
        .all(|question| codex_auto_selection(request, question).is_some())
}

fn codex_request_question(
    request: &HarnessRequest,
    question: &Value,
    batch: bool,
) -> HarnessUserQuestion {
    HarnessUserQuestion {
        explain: Some(
            crate::user_questions::ExplainIdentity::codex(question, batch).workflow(request),
        ),
        question: codex_user_question_text(question),
        options: codex_user_question_options(question),
        kind: HarnessQuestionKind::CodexAppServerUserInput,
        restored_indices: Vec::new(),
    }
}

pub(super) async fn answer_async_questions(
    request: &HarnessRequest,
    original_prompt: &str,
    batch: HarnessQuestionBatch,
) -> Result<String> {
    let questions = std::iter::once(batch.first)
        .chain(batch.remaining)
        .map(|question| {
            let selection = codex_auto_selection(request, &question);
            (question, selection)
        })
        .collect::<Vec<_>>();
    let mut pending = questions
        .iter()
        .filter(|(_, selection)| selection.is_none())
        .map(|(question, _)| question.clone());
    if let Some((sender, _)) = request.execution.live_question_channels()
        && let Some(first) = pending.next()
    {
        // The task runner persists every question that still needs the user,
        // then presents one dialog per answer.
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                batch: HarnessQuestionBatch {
                    first,
                    remaining: pending.collect(),
                },
            })
            .map_err(|_| {
                anyhow!("live harness event channel closed while sending Codex questions")
            })?;
    }
    let mut answers = Vec::new();
    for (question, selection) in questions {
        let prompt = question.question.clone();
        let answer = if let Some(selection) = selection {
            codex_auto_answer(request, question, &selection)?
        } else {
            let live = wait_for_adapter_live_answer(request)
                .await?
                .context("missing live answer channel for Codex async questions")?;
            codex_live_answer_text(&live, &question.options)
        };
        answers.push(json!({"question": prompt, "answer": answer}));
    }
    crate::prompt_catalog::PromptCatalog::load_for_target(&request.cwd)?.render(
        "callsite.task.question_answers",
        request.execution.workspace.prompt_snapshot.as_deref(),
        &crate::prompt_catalog::PromptValues::new()
            .with("prompt", original_prompt)
            .with("question_answers", serde_json::to_string_pretty(&answers)?),
    )
}

pub(super) fn record_denial(request: &HarnessRequest, approval: Option<&mut approval::Resolution>) {
    if let Some(approval) = approval {
        approval.review_blocked = true;
        request.execution.output.record_approval(approval);
    }
}

pub(super) async fn handle_codex_server_request(
    client: &mut CodexPooledClient,
    request: &HarnessRequest,
    approval: Option<&mut approval::Resolution>,
    stderr: &mut BoundedTextTail,
    id: &Value,
    method: &str,
    params: &Value,
) -> Result<CodexServerRequestOutcome> {
    match method {
        "item/tool/requestUserInput" => {
            if request.execution.control.live_answer_receiver.is_none() {
                let batch = codex_harness_user_questions(params, request)?;
                if !codex_batch_all_auto_answerable(request, &batch) {
                    return Ok(CodexServerRequestOutcome::UserQuestion(batch));
                }
                // Headless runs reply only when every question auto-answers.
                let mut answers = serde_json::Map::new();
                let raw_questions = codex_user_input_questions(params)?;
                for (raw, question) in raw_questions
                    .iter()
                    .zip(std::iter::once(batch.first).chain(batch.remaining))
                {
                    let selection = codex_auto_selection(request, &question)
                        .context("Codex question is no longer auto-answerable")?;
                    let text = codex_auto_answer(request, question, &selection)?;
                    answers.insert(
                        codex_user_question_id(raw)?.to_owned(),
                        json!({ "answers": [text] }),
                    );
                }
                client
                    .respond_result(id, json!({ "answers": answers }))
                    .await?;
                return Ok(CodexServerRequestOutcome::Responded);
            }
            let answers = answer_codex_user_input_questions(request, params).await?;
            client
                .respond_result(id, json!({ "answers": answers }))
                .await?;
            Ok(CodexServerRequestOutcome::Responded)
        }
        "item/commandExecution/requestApproval"
        | "item/fileChange/requestApproval"
        | "item/permissions/requestApproval"
        | "mcpServer/elicitation/request" => {
            if request.step_id == PLAN_DIFFICULTY_INVOCATION {
                client.respond_unsupported(id, method).await?;
                bail!("unexpected request during Plan classification");
            }
            if request.step_id == PLAN_LABELING_INVOCATION {
                client.respond_unsupported(id, method).await?;
                bail!("unexpected request during Plan labeling");
            }
            let approved = resolve_codex_approval_with_resolution(
                request,
                approval.as_deref(),
                stderr,
                method,
                params,
            )
            .await?;
            // The decision still applies if the provider disconnects during the reply.
            if !approved {
                record_denial(request, approval);
            }
            let response = if method == "mcpServer/elicitation/request" {
                codex_elicitation_response_payload(approved)
            } else {
                codex_approval_response_payload(method, approved, params).ok_or_else(|| {
                    anyhow!("unsupported Codex approval request method '{method}'")
                })?
            };
            client.respond_result(id, response).await?;
            Ok(CodexServerRequestOutcome::Responded)
        }
        _ => {
            client.respond_unsupported(id, method).await?;
            Ok(CodexServerRequestOutcome::Responded)
        }
    }
}

pub(super) enum CodexServerRequestOutcome {
    Responded,
    UserQuestion(HarnessQuestionBatch),
}

async fn answer_codex_user_input_questions(
    request: &HarnessRequest,
    params: &Value,
) -> Result<Value> {
    let questions = codex_user_input_questions(params)?;
    let mut answers = serde_json::Map::new();
    for question in questions {
        let question_id = codex_user_question_id(question)?;
        let input = codex_request_question(request, question, questions.len() > 1);
        let answer = if let Some(selection) = codex_auto_selection(request, &input) {
            codex_auto_answer(request, input, &selection)?
        } else {
            ask_codex_question(
                input.explain,
                request,
                input.question,
                input.options,
                input.kind,
            )
            .await?
        };
        answers.insert(question_id.to_owned(), json!({ "answers": [answer] }));
    }
    Ok(Value::Object(answers))
}

async fn ask_codex_approval(
    request: &HarnessRequest,
    question: String,
    method: &str,
    params: &Value,
) -> Result<bool> {
    let options = codex_approval_options(method, params);
    if let Some((sender, _receiver)) = request.execution.live_question_channels() {
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: question.clone(),
                    options: options.clone(),
                    kind: HarnessQuestionKind::CodexAppServerApproval,
                    restored_indices: Vec::new(),
                }.into(),
            })
            .map_err(|_| {
                anyhow!(
                    "live harness event channel closed while sending Codex app-server approval request"
                )
            })?;
    }

    if let Some(answer) = wait_for_adapter_live_answer(request).await? {
        return Ok(codex_approval_answer_approved(&answer, &options));
    }

    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return Ok(prompt_for_cli_answer(&question, &options)?.eq_ignore_ascii_case("approve"));
    }

    Err(crate::harness_adapters::approval::ApprovalStop).context(
        "Codex app-server requested approval, but Forgra is not connected to an interactive TTY",
    )
}

#[cfg(test)]
async fn resolve_codex_approval(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    method: &str,
    params: &Value,
) -> Result<bool> {
    resolve_codex_approval_with_resolution(request, None, stderr, method, params).await
}

async fn resolve_codex_approval_with_resolution(
    request: &HarnessRequest,
    active_approval: Option<&approval::Resolution>,
    stderr: &mut BoundedTextTail,
    method: &str,
    params: &Value,
) -> Result<bool> {
    // No escalation beyond the read-only sandbox for Task Why / Queue Fix diagnostics.
    if request.execution.workspace.diagnostic {
        return Ok(false);
    }
    let approval = active_approval
        .cloned()
        .unwrap_or_else(|| crate::harness_adapters::approval::Resolution::workflow(request));
    let policy = approval.effective;
    let workspace = codex_workspace_root(request);
    let decision = if policy.is_local_auto()
        && method == "item/commandExecution/requestApproval"
        && request.cwd != workspace
    {
        codex_approval::mapped_command_decision(params, workspace, &request.cwd)
    } else {
        codex_approval_decision(policy, method, params, workspace)
    };
    // A read-only sandbox must not approve writes even when the local
    // evaluator classifies them as contained. Undecided requests still
    // ask the user through the normal prompt path below.
    let decision = if decision.approved() == Some(true) && approval.denies_write(method, params) {
        codex_approval::CodexApprovalDecision::Reject {
            reason: "read-only sandbox blocks write approval".to_owned(),
        }
    } else {
        decision
    };
    append_stderr(
        request,
        stderr,
        &format!(
            "Codex approval {}: {}\n",
            decision.action(),
            decision.reason()
        ),
    )
    .await?;
    if let Some(approved) = decision.approved() {
        return Ok(approved);
    }
    if request.execution.workspace.explanation {
        return Ok(false);
    }
    ask_codex_approval(
        request,
        codex_approval_question(method, params),
        method,
        params,
    )
    .await
}

async fn ask_codex_question(
    explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    request: &HarnessRequest,
    question: String,
    options: Vec<UserQuestionOption>,
    kind: HarnessQuestionKind,
) -> Result<String> {
    if let Some((sender, _receiver)) = request.execution.live_question_channels() {
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                batch: HarnessUserQuestion {
                    explain,
                    question: question.clone(),
                    options: options.clone(),
                    kind,
                    restored_indices: Vec::new(),
                }.into(),
            })
            .map_err(|_| {
                anyhow!(
                    "live harness event channel closed while sending Codex app-server user input request"
                )
            })?;
    }

    if let Some(answer) = wait_for_adapter_live_answer(request).await? {
        return Ok(codex_live_answer_text(&answer, &options));
    }

    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return prompt_for_cli_answer(&question, &options);
    }

    bail!(
        "Codex app-server requested user input, but Forgra is not connected to an interactive TTY"
    )
}

async fn wait_for_adapter_live_answer(
    request: &HarnessRequest,
) -> Result<Option<HarnessLiveAnswer>> {
    let Some(receiver) = &request.execution.control.live_answer_receiver else {
        return Ok(None);
    };
    loop {
        if request.execution.control.cancellation_token.is_cancelled() {
            bail!("aborted by user");
        }
        let result = {
            let guard = receiver.lock().expect("live answer receiver lock");
            guard.try_recv()
        };
        match result {
            Ok(answer) => return Ok(Some(answer)),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                bail!("live harness answer receiver closed");
            }
        }
    }
}

fn prompt_for_cli_answer(question: &str, options: &[UserQuestionOption]) -> Result<String> {
    println!("\nCodex app-server requested input:\n{question}");
    for (index, option) in options.iter().enumerate() {
        println!("  {}. {} - {}", index + 1, option.label, option.description);
    }
    print!("Select an option");
    if options.is_empty() {
        print!(" or type an answer");
    }
    print!(": ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let trimmed = line.trim();
    if let Ok(index) = trimmed.parse::<usize>()
        && let Some(option) = options.get(index.saturating_sub(1))
    {
        return Ok(option.label.clone());
    }
    if !trimmed.is_empty() {
        return Ok(trimmed.to_owned());
    }
    bail!("empty answer for Codex app-server user input")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn auto_request(cwd: Utf8PathBuf) -> HarnessRequest {
        HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowAsk),
            step_id: "ask".into(),
            skill: None,
            skill_source: None,
            prompt: String::new(),
            image_attachments: vec![],
            cwd,
            output_schema: Value::Null,
            output_format: StepArtifactFormat::Markdown,
            timeout: Duration::ZERO,
            mode: StepMode::ReadOnly,
            permission: PermissionPosture::ReadOnly,
            options: HarnessOptions {
                approval_policy: Some(ApprovalPolicy::Auto),
                codex_sandbox: Some(CodexSandboxMode::ReadOnly),
                ..Default::default()
            },
            execution: HarnessExecution::default(),
        }
    }

    #[tokio::test]
    async fn read_only_auto_denies_contained_writes_at_resolution() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let mut request = auto_request(root);
        for (method, params) in [
            (
                "item/fileChange/requestApproval",
                json!({"path":"file.txt"}),
            ),
            (
                "item/permissions/requestApproval",
                json!({"permissions":{"writeAccess":["file.txt"]}}),
            ),
        ] {
            for diagnostic in [true, false] {
                request.execution.workspace.diagnostic = diagnostic;
                let mut stderr = BoundedTextTail::default();
                // Diagnostics deny at entry; ordinary read-only Auto
                // denies contained writes when the sandbox would veto
                // an evaluator approval. Undecided requests still prompt.
                assert!(
                    !resolve_codex_approval(&request, &mut stderr, method, &params)
                        .await
                        .unwrap()
                );
            }
        }
    }

    #[tokio::test]
    async fn explanation_codex_approval_honors_disposable_workspace_without_prompting() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut req = auto_request(root.clone());
        req.harness_role = Some(HarnessRole::Explain);
        req.mode = StepMode::Mutating;
        req.permission = PermissionPosture::WorkspaceWrite;
        req.options.codex_sandbox = Some(CodexSandboxMode::WorkspaceWrite);
        req.execution.workspace.explanation = true;
        req.execution.workspace.verified_implementation = true;
        req.execution.workspace.workspace_writable_root = Some(root.clone());
        req.execution.workspace.extra_writable_roots = vec![root.join("images")];

        // Full Access approves without interactive prompt.
        let mut full = req.clone();
        full.options.approval_policy = Some(ApprovalPolicy::FullAccess);
        assert!(
            resolve_codex_approval(
                &full,
                &mut BoundedTextTail::default(),
                "item/fileChange/requestApproval",
                &json!({"path": "images/diagram.png"}),
            )
            .await
            .unwrap()
        );

        // LocalAuto fallback approves contained writes and declines outside writes without prompting.
        let mut local_resolution = approval::Resolution::workflow(&req);
        local_resolution.fallback("test fallback");
        assert!(
            resolve_codex_approval_with_resolution(
                &req,
                Some(&local_resolution),
                &mut BoundedTextTail::default(),
                "item/fileChange/requestApproval",
                &json!({"path": "images/diagram.png"}),
            )
            .await
            .unwrap()
        );
        assert!(
            !resolve_codex_approval_with_resolution(
                &req,
                Some(&local_resolution),
                &mut BoundedTextTail::default(),
                "item/fileChange/requestApproval",
                &json!({"path": "../outside.png"}),
            )
            .await
            .unwrap()
        );

        // ProviderAuto escalated request declines cleanly without interactive prompt.
        assert!(
            !resolve_codex_approval(
                &req,
                &mut BoundedTextTail::default(),
                "item/commandExecution/requestApproval",
                &json!({"cwd": root, "command": "curl https://example.com"}),
            )
            .await
            .unwrap()
        );
    }

    #[tokio::test]
    async fn mapped_command_checks_cwd_and_operands() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let cwd = root.join("package");
        std::fs::create_dir(&cwd).unwrap();
        let check = |dir: &Utf8Path, command: &str| {
            codex_approval::mapped_command_decision(
                &json!({"cwd":dir,"command":command}),
                &root,
                &cwd,
            )
            .approved()
        };
        let mut request = auto_request(cwd.clone());
        request.execution.workspace.workspace_writable_root = Some(root.clone());
        let approved = resolve_codex_approval(
            &request,
            &mut BoundedTextTail::default(),
            "item/commandExecution/requestApproval",
            &json!({"cwd":cwd,"command":"git diff --stat"}),
        )
        .await
        .unwrap();
        assert!(approved);
        assert_eq!(check(&root, "git diff --stat"), Some(true));
        assert_eq!(check(&root.join("other"), "git diff --stat"), None);
        assert_ne!(check(&cwd, "git diff -- .env"), Some(true));
    }

    #[test]
    fn approval_response_uses_current_command_and_file_shapes() {
        let params = json!({});

        assert_eq!(
            codex_approval_response_payload("item/commandExecution/requestApproval", true, &params)
                .unwrap(),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            codex_approval_response_payload(
                "item/commandExecution/requestApproval",
                false,
                &params
            )
            .unwrap(),
            json!({ "decision": "decline" })
        );
        assert_eq!(
            codex_approval_response_payload("item/fileChange/requestApproval", true, &params)
                .unwrap(),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            codex_approval_response_payload("item/fileChange/requestApproval", false, &params)
                .unwrap(),
            json!({ "decision": "decline" })
        );
    }

    #[test]
    fn approval_response_uses_permissions_shape() {
        let params = json!({
            "permissions": {
                "networkAccess": true,
                "writeAccess": "workspace"
            },
            "scope": "session",
            "strictAutoReview": false
        });

        assert_eq!(
            codex_approval_response_payload("item/permissions/requestApproval", true, &params)
                .unwrap(),
            json!({
                "permissions": {
                    "networkAccess": true,
                    "writeAccess": "workspace"
                },
                "scope": "session",
                "strictAutoReview": false
            })
        );
        assert_eq!(
            codex_approval_response_payload("item/permissions/requestApproval", false, &params)
                .unwrap(),
            json!({ "decision": "denied" })
        );
    }

    #[test]
    fn elicitation_response_uses_mcp_action_shape() {
        assert_eq!(
            codex_elicitation_response_payload(true),
            json!({ "action": "accept", "content": {} })
        );
        assert_eq!(
            codex_elicitation_response_payload(false),
            json!({ "action": "decline" })
        );
    }
}
