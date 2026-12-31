use super::deps::*;
use crate::codex_app_server::codex_permission_approval_result;
use crate::harness_adapters::codex_approval_command_display;
use crate::harness_adapters::types::{
    HarnessLiveAnswer, HarnessQuestionBatch, HarnessQuestionKind, HarnessUserQuestion,
};
use crate::user_questions::{NONE_OF_THE_ABOVE_LABEL, USER_QUESTION_NOTES_DESCRIPTION};
use serde_json::json;

/// Scoped to the current thread and turn, after the stale-notification check.
/// Codex repeats the same item at start, completion and in the turn summary.
#[derive(Default)]
pub(crate) struct CodexAsyncQuestions {
    seen: std::collections::BTreeSet<String>,
    questions: VecDeque<HarnessUserQuestion>,
}

impl CodexAsyncQuestions {
    pub(crate) fn observe(
        &mut self,
        method: &str,
        params: &Value,
        mut on_item: impl FnMut(&Value),
    ) -> Result<()> {
        match method {
            "item/started" | "item/completed" => {
                if let Some(item) = crate::codex_semantic::codex_notification_item(params) {
                    self.observe_item(item, &mut on_item)?;
                }
            }
            "turn/completed" => {
                for item in params["turn"]["items"].as_array().into_iter().flatten() {
                    self.observe_item(item, &mut on_item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn observe_item(&mut self, item: &Value, on_item: &mut impl FnMut(&Value)) -> Result<()> {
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
                    recommended: false,
                });
            }
            options.push(UserQuestionOption {
                label: NONE_OF_THE_ABOVE_LABEL.to_owned(),
                description: USER_QUESTION_NOTES_DESCRIPTION.to_owned(),
                recommended: false,
            });
            self.questions.push_back(HarnessUserQuestion {
                explain: Some(crate::user_questions::ExplainIdentity::codex(
                    question,
                    questions.len() > 1,
                )),
                question: title.to_owned(),
                options,
                kind: HarnessQuestionKind::CodexAppServerUserInput,
                restored_indices: Vec::new(),
            });
        }
        on_item(item);
        Ok(())
    }

    pub(crate) fn pending(&self) -> bool {
        !self.questions.is_empty()
    }

    pub(crate) fn into_batch(mut self) -> Option<HarnessQuestionBatch> {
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

pub(crate) fn codex_harness_user_questions(
    params: &Value,
    request: &crate::harness_adapters::HarnessRequest,
) -> Result<crate::harness_adapters::HarnessQuestionBatch> {
    let questions = codex_user_input_questions(params)?;
    let mut batch = questions.iter().map(|question| HarnessUserQuestion {
        explain: Some(
            crate::user_questions::ExplainIdentity::codex(question, questions.len() > 1)
                .workflow(request),
        ),
        question: codex_user_question_text(question),
        options: codex_user_question_options(question),
        kind: HarnessQuestionKind::CodexAppServerUserInput,
        restored_indices: Vec::new(),
    });
    Ok(crate::harness_adapters::HarnessQuestionBatch {
        first: batch
            .next()
            .context("Codex app-server user input request contained no questions")?,
        remaining: batch.collect(),
    })
}

pub(crate) fn codex_user_input_questions(params: &Value) -> Result<&[Value]> {
    params
        .get("questions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| anyhow!("Codex app-server user input request missing questions"))
}

pub(crate) fn codex_user_question_id(question: &Value) -> Result<&str> {
    question
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Codex app-server user input question missing id"))
}

pub(crate) fn codex_user_question_text(question: &Value) -> String {
    let header = question.get("header").and_then(Value::as_str).unwrap_or("");
    let body = question
        .get("question")
        .and_then(Value::as_str)
        .unwrap_or("Codex requested input.");
    if header.trim().is_empty() {
        body.to_owned()
    } else {
        format!("{header}\n{body}")
    }
}

pub(crate) fn codex_user_question_options(question: &Value) -> Vec<UserQuestionOption> {
    let mut options = question
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(UserQuestionOption {
                label: option.get("label")?.as_str()?.to_owned(),
                description: option
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                recommended: codex_option_recommended(option),
            })
        })
        .collect::<Vec<_>>();
    if question
        .get("isOther")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        options.push(UserQuestionOption {
            label: NONE_OF_THE_ABOVE_LABEL.to_owned(),
            description: USER_QUESTION_NOTES_DESCRIPTION.to_owned(),
            recommended: false,
        });
    }
    if options.is_empty() {
        options.push(UserQuestionOption {
            label: "Answer".to_owned(),
            description: USER_QUESTION_NOTES_DESCRIPTION.to_owned(),
            recommended: true,
        });
    }
    options
}

fn codex_option_recommended(option: &Value) -> bool {
    ["recommended", "isRecommended", "is_recommended"]
        .iter()
        .any(|key| option.get(*key).and_then(Value::as_bool) == Some(true))
}

pub(crate) fn codex_approval_options(method: &str, params: &Value) -> Vec<UserQuestionOption> {
    let description = match method {
        "item/commandExecution/requestApproval" => format!(
            "Command: {}",
            codex_approval_command_display(params).unwrap_or_else(|| "unavailable".to_owned())
        ),
        _ => {
            let mut description = codex_approval_request_text(params)
                .unwrap_or("Codex requested explicit approval.")
                .to_owned();
            if let Some(command) = codex_approval_command_display(params) {
                description.push_str("\nCommand: ");
                description.push_str(&command);
            }
            description
        }
    };
    vec![
        UserQuestionOption {
            label: "Approve".to_owned(),
            description,
            recommended: true,
        },
        UserQuestionOption {
            label: "Deny".to_owned(),
            description: "Reject this Codex app-server request.".to_owned(),
            recommended: false,
        },
    ]
}

pub(crate) fn codex_approval_question(method: &str, params: &Value) -> String {
    let reason = codex_approval_request_text(params).unwrap_or("Codex requested approval.");
    match method {
        "item/commandExecution/requestApproval" => {
            format!("Approve Codex command execution?\n{reason}")
        }
        "item/fileChange/requestApproval" => {
            format!("Approve Codex file changes?\n{reason}")
        }
        "item/permissions/requestApproval" => {
            format!("Approve Codex permission request?\n{reason}")
        }
        "mcpServer/elicitation/request" => {
            format!("Approve Codex MCP elicitation request?\n{reason}")
        }
        _ => format!("Approve Codex app-server request '{method}'?\n{reason}"),
    }
}

fn codex_approval_request_text(params: &Value) -> Option<&str> {
    params
        .get("reason")
        .and_then(Value::as_str)
        .or_else(|| codex_elicitation_message(params))
}

fn codex_elicitation_message(params: &Value) -> Option<&str> {
    params
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| {
            params
                .get("request")
                .and_then(|request| request.get("message"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            params
                .get("elicitation")
                .and_then(|request| request.get("message"))
                .and_then(Value::as_str)
        })
}

pub(crate) fn codex_answer_text(
    answer: &HarnessLiveAnswer,
    options: &[UserQuestionOption],
) -> String {
    if let Some(notes) = answer.notes.as_deref().map(str::trim)
        && !notes.is_empty()
    {
        return notes.to_owned();
    }
    if let Some(text) = answer.answer.get("answer").and_then(Value::as_str) {
        return text.to_owned();
    }
    options
        .get(answer.selected_index)
        .map(|option| option.label.clone())
        .unwrap_or_else(|| answer.answer.to_string())
}

pub(crate) fn codex_approval_answer_approved(
    answer: &HarnessLiveAnswer,
    options: &[UserQuestionOption],
) -> bool {
    codex_approval_answer_selected_option(answer, options)
        .and_then(codex_approval_option_decision)
        .unwrap_or(false)
}

pub(crate) fn codex_approval_answer_text(
    answer: &HarnessLiveAnswer,
    options: &[UserQuestionOption],
) -> String {
    let mut text = codex_approval_answer_selected_option(answer, options)
        .map(|option| option.label.trim())
        .filter(|label| !label.is_empty())
        .unwrap_or("Deny")
        .to_owned();
    if let Some(notes) = codex_answer_notes(answer) {
        text.push_str("\nNotes: ");
        text.push_str(notes);
    }
    text
}

fn codex_approval_answer_selected_option<'a>(
    answer: &HarnessLiveAnswer,
    options: &'a [UserQuestionOption],
) -> Option<&'a UserQuestionOption> {
    if let Some(option) = options.get(answer.selected_index) {
        return Some(option);
    }
    answer
        .answer
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| options.get(index))
}

fn codex_approval_option_decision(option: &UserQuestionOption) -> Option<bool> {
    let label = option.label.trim();
    if label.eq_ignore_ascii_case("approve") {
        Some(true)
    } else if matches!(
        label.to_ascii_lowercase().as_str(),
        "deny" | "decline" | "reject"
    ) {
        Some(false)
    } else {
        None
    }
}

fn codex_answer_notes(answer: &HarnessLiveAnswer) -> Option<&str> {
    answer
        .notes
        .as_deref()
        .or_else(|| answer.answer.get("notes").and_then(Value::as_str))
        .map(str::trim)
        .filter(|notes| !notes.is_empty())
}

pub(crate) fn codex_approval_response_payload(
    method: &str,
    approved: bool,
    params: &Value,
) -> Option<Value> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Some(json!({ "decision": if approved { "accept" } else { "decline" } }))
        }
        "item/permissions/requestApproval" => Some(if approved {
            codex_permission_approval_result(params)
        } else if params["permissions"].get("fileSystem").is_some()
            || params["permissions"].get("network").is_some()
        {
            json!({"permissions":{},"scope":"turn"})
        } else {
            json!({ "decision": "denied" })
        }),
        _ => None,
    }
}

pub(crate) fn codex_elicitation_response_payload(accepted: bool) -> Value {
    if accepted {
        json!({ "action": "accept", "content": {} })
    } else {
        json!({ "action": "decline" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval_options() -> Vec<UserQuestionOption> {
        vec![
            UserQuestionOption {
                label: "Approve".to_owned(),
                description: "allow".to_owned(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "reject".to_owned(),
                recommended: false,
            },
        ]
    }

    #[test]
    fn approval_answer_deny_selection_ignores_approving_note() {
        let options = approval_options();
        let answer = HarnessLiveAnswer {
            selected_index: 1,
            selected_indices: Vec::new(),
            answer: json!({ "index": 2, "answer": "Approve" }),
            notes: Some("approve".to_owned()),
        };

        assert!(!codex_approval_answer_approved(&answer, &options));
        assert_eq!(
            codex_approval_answer_text(&answer, &options),
            "Deny\nNotes: approve"
        );
    }

    #[test]
    fn approval_answer_approve_selection_keeps_notes_as_detail() {
        let options = approval_options();
        let answer = HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: Vec::new(),
            answer: json!({ "index": 1, "answer": "Deny" }),
            notes: Some("run it".to_owned()),
        };

        assert!(codex_approval_answer_approved(&answer, &options));
        assert_eq!(
            codex_approval_answer_text(&answer, &options),
            "Approve\nNotes: run it"
        );
    }

    #[test]
    fn approval_answer_invalid_structured_selection_denies() {
        let options = approval_options();
        let answer = HarnessLiveAnswer {
            selected_index: 99,
            selected_indices: Vec::new(),
            answer: json!({ "answer": "Approve" }),
            notes: Some("approve".to_owned()),
        };

        assert!(!codex_approval_answer_approved(&answer, &options));
        assert_eq!(
            codex_approval_answer_text(&answer, &options),
            "Deny\nNotes: approve"
        );
    }

    #[test]
    fn approval_answer_falls_back_to_payload_index() {
        let options = approval_options();
        let answer = HarnessLiveAnswer {
            selected_index: 99,
            selected_indices: Vec::new(),
            answer: json!({ "index": 1, "answer": "Deny" }),
            notes: None,
        };

        assert!(codex_approval_answer_approved(&answer, &options));
        assert_eq!(codex_approval_answer_text(&answer, &options), "Approve");
    }

    #[test]
    fn elicitation_question_surfaces_mcp_message() {
        let params = json!({ "message": "Allow MCP tool to continue?" });

        assert_eq!(
            codex_approval_question("mcpServer/elicitation/request", &params),
            "Approve Codex MCP elicitation request?\nAllow MCP tool to continue?"
        );
        assert_eq!(
            codex_approval_options("mcpServer/elicitation/request", &params)[0].description,
            "Allow MCP tool to continue?"
        );
    }

    #[test]
    fn command_approval_options_show_normalized_command_without_reason() {
        let params = json!({
            "reason": "Run the requested verification.",
            "command": "powershell.exe -NoProfile -Command \"git status --short\"",
        });

        let options = codex_approval_options("item/commandExecution/requestApproval", &params);
        assert_eq!(options[0].description, "Command: git status --short");
        assert!(
            !options[0]
                .description
                .contains("Run the requested verification.")
        );
    }

    #[test]
    fn command_approval_options_use_unavailable_for_missing_or_blank_commands() {
        for params in [
            json!({ "reason": "No command supplied." }),
            json!({ "reason": "Blank command supplied.", "command": "  \t" }),
        ] {
            assert_eq!(
                codex_approval_options("item/commandExecution/requestApproval", &params)[0]
                    .description,
                "Command: unavailable"
            );
        }
    }

    #[test]
    fn non_command_approval_options_preserve_reason_descriptions() {
        let params = json!({
            "reason": "Keep this reason.",
            "command": "powershell.exe -Command \"git status\"",
        });

        for method in [
            "item/fileChange/requestApproval",
            "item/permissions/requestApproval",
            "unknownApproval",
        ] {
            assert_eq!(
                codex_approval_options(method, &params)[0].description,
                "Keep this reason.\nCommand: git status"
            );
        }
    }

    #[test]
    fn approval_options_preserve_deny_description() {
        let options = codex_approval_options(
            "item/commandExecution/requestApproval",
            &json!({ "command": "git status" }),
        );

        assert_eq!(
            options[1].description,
            "Reject this Codex app-server request."
        );
    }
}
