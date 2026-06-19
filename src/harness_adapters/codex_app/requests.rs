use std::io::{self, IsTerminal, Write as _};

use super::super::deps::*;
use super::super::*;
use super::messages::append_stderr;
use super::params::codex_workspace_root;
use crate::codex_process_pool::CodexPooledClient;
use crate::harness_output::BoundedTextTail;
use serde_json::json;

pub(super) async fn handle_codex_server_request(
    client: &mut CodexPooledClient,
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    id: &Value,
    method: &str,
    params: &Value,
) -> Result<CodexServerRequestOutcome> {
    match method {
        "item/tool/requestUserInput" => {
            if request.execution.control.live_answer_receiver.is_none() {
                return Ok(CodexServerRequestOutcome::UserQuestion(
                    codex_harness_user_question(params)?,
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
        | "item/permissions/requestApproval" => {
            let approved = resolve_codex_approval(request, stderr, method, params).await?;
            let response = codex_approval_response_payload(method, approved, params)
                .ok_or_else(|| anyhow!("unsupported Codex approval request method '{method}'"))?;
            client.respond_result(id, response).await?;
            Ok(CodexServerRequestOutcome::Responded)
        }
        "mcpServer/elicitation/request" => {
            let accepted = resolve_codex_approval(request, stderr, method, params).await?;
            client
                .respond_result(id, codex_elicitation_response_payload(accepted))
                .await?;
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
    UserQuestion(HarnessUserQuestion),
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
                user_question: HarnessUserQuestion {
                    question: question.clone(),
                    options: options.clone(),
                    kind: HarnessQuestionKind::CodexAppServerApproval,
                },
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

    bail!("Codex app-server requested approval, but Forgra is not connected to an interactive TTY")
}

async fn resolve_codex_approval(
    request: &HarnessRequest,
    stderr: &mut BoundedTextTail,
    method: &str,
    params: &Value,
) -> Result<bool> {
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
    request: &HarnessRequest,
    question: String,
    options: Vec<UserQuestionOption>,
    kind: HarnessQuestionKind,
) -> Result<String> {
    if let Some((sender, _receiver)) = request.execution.live_question_channels() {
        sender
            .send(HarnessStreamEvent::UserQuestion {
                step_id: request.step_id.clone(),
                user_question: HarnessUserQuestion {
                    question: question.clone(),
                    options: options.clone(),
                    kind,
                },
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
