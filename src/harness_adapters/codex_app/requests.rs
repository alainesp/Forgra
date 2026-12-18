use std::io::{self, IsTerminal, Write as _};

use super::super::deps::*;
use super::super::*;
use super::messages::append_stderr;
use super::params::codex_workspace_root;
use crate::codex_process_pool::CodexPooledClient;
use crate::harness_output::BoundedTextTail;
use crate::user_questions::{NONE_OF_THE_ABOVE_LABEL, USER_QUESTION_NOTES_DESCRIPTION};
use serde_json::json;

/// Scoped to the current thread and turn, after the stale-notification check.
/// Codex repeats the same item at start, completion and in the turn summary.
#[derive(Default)]
pub(super) struct AsyncQuestions {
    seen: std::collections::BTreeSet<String>,
    questions: VecDeque<HarnessUserQuestion>,
}

impl AsyncQuestions {
    pub(super) fn observe(
        &mut self,
        request: &HarnessRequest,
        method: &str,
        params: &Value,
    ) -> Result<()> {
        match method {
            "item/started" | "item/completed" => {
                if let Some(item) = crate::codex_semantic::codex_notification_item(params) {
                    self.observe_item(request, item)?;
                }
            }
            "turn/completed" => {
                for item in params["turn"]["items"].as_array().into_iter().flatten() {
                    self.observe_item(request, item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn observe_item(&mut self, request: &HarnessRequest, item: &Value) -> Result<()> {
        let Some(questions) = crate::codex_semantic::codex_async_questions(item) else {
            // Ordinary asynchronous assistant messages do not request input.
            return Ok(());
        };
        let id = item["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("Codex async question missing item id")?;
        if !self.seen.insert(id.to_owned()) {
            return Ok(());
        }
        for question in questions {
            let title = question["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .context("Codex async question missing title")?;
            let mut options = Vec::new();
            for option in question["options"].as_array().into_iter().flatten() {
                let label = option
                    .as_str()
                    .context("invalid Codex async question option")?;
                options.push(UserQuestionOption {
                    label: label.to_owned(),
                    description: String::new(),
                    recommended: options.is_empty(),
                });
            }
            options.push(UserQuestionOption {
                label: NONE_OF_THE_ABOVE_LABEL.to_owned(),
                description: USER_QUESTION_NOTES_DESCRIPTION.to_owned(),
                recommended: false,
            });
            self.questions.push_back(HarnessUserQuestion {
                explain: Some(
                    crate::user_questions::ExplainIdentity::codex(question, questions.len() > 1)
                        .workflow(request),
                ),
                question: title.to_owned(),
                options,
                kind: HarnessQuestionKind::CodexAppServerUserInput,
            });
        }
        super::messages::emit_semantic_transcript_event(
            request,
            crate::codex_semantic::codex_request_transcript_event("request_user_input_async", item),
        );
        Ok(())
    }

    pub(super) fn pending(&self) -> bool {
        !self.questions.is_empty()
    }

    pub(super) fn into_batch(mut self) -> Option<HarnessQuestionBatch> {
        if self.questions.len() > 1 {
            for question in &mut self.questions {
                if let Some(e) = &mut question.explain {
                    e.batch = true;
                }
            }
        }
        Some(HarnessQuestionBatch {
            first: self.questions.pop_front()?,
            remaining: self.questions,
        })
    }
}

pub(super) async fn answer_async_questions(
    request: &HarnessRequest,
    original_prompt: &str,
    batch: HarnessQuestionBatch,
) -> Result<String> {
    if let Some((sender, _)) = request.execution.live_question_channels() {
        // The task runner persists the entire batch, then presents one dialog
        // per answer. No later question depends on another event arriving.
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                batch: batch.clone(),
            })
            .map_err(|_| {
                anyhow!("live harness event channel closed while sending Codex questions")
            })?;
    }
    let mut answers = Vec::new();
    for question in std::iter::once(batch.first).chain(batch.remaining) {
        let live = wait_for_adapter_live_answer(request)
            .await?
            .context("missing live answer channel for Codex async questions")?;
        let answer = codex_live_answer_text(&live, &question.options);
        answers.push(json!({"question": question.question, "answer": answer}));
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
                return Ok(CodexServerRequestOutcome::UserQuestion(
                    codex_harness_user_questions(params, request)?,
                ));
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
            let approved = !approval
                .as_ref()
                .is_some_and(|a| a.denies_write(method, params))
                && resolve_codex_approval(request, stderr, method, params).await?;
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
        let prompt = codex_user_question_text(question);
        let options = codex_user_question_options(question);
        let answer = ask_codex_question(
            crate::user_questions::ExplainIdentity::codex(question, questions.len() > 1)
                .workflow(request),
            request,
            prompt,
            options,
            HarnessQuestionKind::CodexAppServerUserInput,
        )
        .await?;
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

async fn resolve_codex_approval(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    method: &str,
    params: &Value,
) -> Result<bool> {
    // No escalation beyond the read-only sandbox, even for contained writes.
    if request.execution.workspace.diagnostic || request.execution.workspace.explanation {
        return Ok(false);
    }
    let policy = request
        .options
        .approval_policy
        .unwrap_or(ApprovalPolicy::AskUser);
    let decision = codex_approval_decision(policy, method, params, codex_workspace_root(request));
    if policy != ApprovalPolicy::AskUser {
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
    }
    if let Some(approved) = decision.approved() {
        return Ok(approved);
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
    explain: Box<crate::user_questions::ExplainIdentity>,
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
                    explain: Some(explain),
                    question: question.clone(),
                    options: options.clone(),
                    kind,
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

    #[tokio::test]
    async fn why_denies_contained_writes_without_changing_ordinary_auto() {
        let temp = tempfile::tempdir().unwrap();
        let mut request = HarnessRequest {
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::WorkflowAsk),
            step_id: "ask".into(),
            skill: None,
            skill_source: None,
            prompt: String::new(),
            image_attachments: vec![],
            cwd: Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap(),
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
        };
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
                assert_eq!(
                    resolve_codex_approval(&request, &mut stderr, method, &params)
                        .await
                        .unwrap(),
                    !diagnostic
                );
            }
        }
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
