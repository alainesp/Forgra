use super::*;
use crate::harness_adapters::{
    ApprovalPolicy, HarnessLiveAnswer, HarnessQuestionKind, codex_approval_decision,
};
use crate::workflows::types::UserQuestionOption;

pub(crate) enum DialogAnswer {
    Reply(Value),
    Pause(HarnessUserQuestion),
}

#[derive(Clone)]
pub(crate) struct AcpDialog {
    pub id: Value,
    pub params: Value,
    pub question: HarnessUserQuestion,
    pub automatic: Option<Value>,
}

fn option(label: &str, description: &str) -> UserQuestionOption {
    UserQuestionOption {
        label: label.into(),
        description: description.into(),
        recommended: false,
    }
}

fn selected(id: &str) -> Value {
    json!({"outcome":{"outcome":"selected","optionId":id}})
}
fn cancelled() -> Value {
    json!({"outcome":{"outcome":"cancelled"}})
}

impl AcpDialog {
    pub(crate) fn new(
        msg: &Value,
        opts: &HarnessOptions,
        read_only: bool,
        cwd: &Utf8Path,
    ) -> Result<Option<Self>> {
        let p = &msg["params"];
        let (question, automatic) = match msg["method"].as_str() {
            Some("session/request_permission") => {
                let choices = p["options"]
                    .as_array()
                    .context("ACP permission options missing")?;
                let tool = &p["toolCall"];
                let options = choices
                    .iter()
                    .map(|v| {
                        Ok(option(
                            v["name"]
                                .as_str()
                                .context("permission option name missing")?,
                            v["optionId"]
                                .as_str()
                                .context("permission option ID missing")?,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let action =
                    crate::log_redaction::redact_secrets(&serde_json::to_string_pretty(tool)?);
                let question = HarnessUserQuestion {
                    question: format!("Antigravity requests permission\n{action}"),
                    kind: HarnessQuestionKind::AcpPermission,
                    options,
                };
                let automatic = permission_response(
                    opts.codex_approval_policy(),
                    choices,
                    tool,
                    read_only,
                    cwd,
                );
                (question, automatic)
            }
            Some("elicitation/create" | "session/elicitation" | "session/request_input")
                if p["requestedSchema"].is_object() && p["mode"] != "url" =>
            {
                let schema = &p["requestedSchema"];
                let question = format!(
                    "{}\nSupply the form as JSON in the answer notes.\n{}",
                    p["message"].as_str().unwrap_or("Antigravity needs input"),
                    serde_json::to_string_pretty(schema)?
                );
                (
                    HarnessUserQuestion {
                        question,
                        kind: HarnessQuestionKind::AcpForm,
                        options: vec![
                            option("Submit form", "Enter a JSON object in the notes"),
                            option("Decline", "Decline the form"),
                            option("Cancel", "Dismiss the request"),
                        ],
                    },
                    None,
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            id: msg["id"].clone(),
            params: p.clone(),
            question,
            automatic,
        }))
    }

    pub async fn interact<F, Fut>(&self, mut ask: F) -> Result<DialogAnswer>
    where
        F: FnMut(HarnessUserQuestion) -> Fut,
        Fut: Future<Output = Result<HarnessLiveAnswer>>,
    {
        if self.question.kind == HarnessQuestionKind::AcpPermission {
            let answer = ask(self.question.clone()).await?;
            return Ok(DialogAnswer::Reply(
                self.reply_permission(answer.selected_index)?,
            ));
        }
        let schema = &self.params["requestedSchema"];
        if let Some(questions) = ask_question_fields(schema) {
            return answer_ask_questions(schema, questions, ask).await;
        }
        let properties = schema["properties"]
            .as_object()
            .context("Missing ACP form properties")?;
        let message = self.params["message"]
            .as_str()
            .unwrap_or("Antigravity form");
        let mut review_error = None::<String>;
        loop {
            let mut values = json!({});
            for (id, field) in properties {
                let required = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|name| name == id);
                let choices = form_choices(field);
                let mut options = choices
                    .iter()
                    .map(|(label, _)| option(label, ""))
                    .collect::<Vec<_>>();
                let entry = if choices.is_empty() {
                    options.push(option("Enter value", "Use the answer notes"));
                    Some(0)
                } else {
                    None
                };
                let skip = if !required {
                    let n = options.len();
                    options.push(option("Skip", "Leave the optional field empty"));
                    Some(n)
                } else {
                    None
                };
                let cancel = options.len();
                options.push(option("Cancel form", "Dismiss this request"));
                let heading = field["title"].as_str().unwrap_or(id);
                let description = field["description"].as_str().unwrap_or("");
                let mut prompt = format!(
                    "{message}\n{heading} ({id}, {}{})\n{description}",
                    field["type"].as_str().unwrap_or("choice"),
                    if required { ", required" } else { "" }
                );
                if let Some(error) = review_error.take() {
                    prompt = format!("{prompt}\nForm validation failed: {error}");
                }
                loop {
                    let answer = ask(HarnessUserQuestion {
                        kind: HarnessQuestionKind::AcpForm,
                        question: prompt.clone(),
                        options: options.clone(),
                    })
                    .await?;
                    let n = answer.selected_index;
                    if n == cancel {
                        return Ok(DialogAnswer::Reply(json!({"action":"cancel"})));
                    }
                    if skip == Some(n) {
                        break;
                    }
                    let value = if entry == Some(n) {
                        let text = answer.notes.as_deref().unwrap_or_default();
                        if field["type"] == "string" {
                            Some(json!(text))
                        } else {
                            serde_json::from_str(text).ok()
                        }
                    } else {
                        choices.get(n).map(|(_, v)| v.clone())
                    };
                    if let Some(v) = value
                        && crate::artifacts::validate_json(&v, field).is_ok()
                    {
                        values[id] = v;
                        break;
                    }
                    prompt = format!("{heading} ({id})\nEnter a value matching {}.", field);
                }
            }
            let review = HarnessUserQuestion {
                kind: HarnessQuestionKind::AcpForm,
                question: format!("{message}\n{}", serde_json::to_string_pretty(&values)?),
                options: vec![
                    option("Submit", "Send these values"),
                    option("Edit", "Review the fields again"),
                    option("Decline", "Decline this request"),
                ],
            };
            match ask(review).await?.selected_index {
                0 => match crate::artifacts::validate_json(&values, schema) {
                    Ok(()) => {
                        return Ok(DialogAnswer::Reply(
                            json!({"action":"accept","content":values}),
                        ));
                    }
                    Err(error) => {
                        review_error = Some(error.to_string());
                        continue;
                    }
                },
                1 => continue,
                _ => return Ok(DialogAnswer::Reply(json!({"action":"decline"}))),
            }
        }
    }

    pub fn reply_permission(&self, selected_index: usize) -> Result<Value> {
        ensure!(
            self.question.kind == HarnessQuestionKind::AcpPermission,
            "ACP dialog is not a permission request"
        );
        let id = self.params["options"]
            .get(selected_index)
            .and_then(|v| v["optionId"].as_str())
            .context("unavailable ACP permission selection")?;
        Ok(selected(id))
    }
}

struct AskQuestionField<'a> {
    id: String,
    other_id: String,
    prompt: &'a str,
    choices: Vec<(String, Value)>,
}

// Antigravity represents each single-select question as two alternative properties.
// Either may be omitted so a custom answer can stand on its own.
fn ask_question_fields(schema: &Value) -> Option<Vec<AskQuestionField<'_>>> {
    let properties = schema["properties"].as_object()?;
    let pair_count = properties.len() / 2;
    let min = schema.get("minProperties").map_or(Some(0), Value::as_u64)?;
    let max = schema
        .get("maxProperties")
        .map_or(Some(u64::MAX), Value::as_u64)?;
    if schema["type"] != "object"
        || pair_count == 0
        || !properties.len().is_multiple_of(2)
        || min > pair_count as u64
        || min > max
        || schema.get("required").is_some_and(|v| v != &json!([]))
        // Other object constraints can couple fields or require both halves of a pair.
        || !schema.as_object()?.keys().all(|key| matches!(key.as_str(),
            "type" | "properties" | "required" | "additionalProperties" |
            "minProperties" | "maxProperties" | "title" | "description" | "$schema" | "$id" |
            "$defs" | "definitions" | "$comment"
        ))
    {
        return None;
    }
    // The map can be sorted lexically (q10 before q2). The provider numbers
    // questions in presentation order.
    (1..=pair_count)
        .map(|number| {
            let id = format!("q{number}");
            let other_id = format!("{id}_other");
            let field = properties.get(&id)?;
            let other = properties.get(&other_id)?;
            let prompt = field["title"].as_str()?.trim();
            if prompt.is_empty()
                || other["type"] != "string"
                || other.get("title").is_some_and(|title| title != "Other")
                || !other.as_object()?.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "type"
                            | "title"
                            | "description"
                            | "default"
                            | "minLength"
                            | "maxLength"
                            | "pattern"
                    )
                })
            {
                return None;
            }
            let advertised = match (field.get("enum"), field.get("oneOf")) {
                (Some(values), None) | (None, Some(values)) => values.as_array()?,
                _ => return None,
            };
            let choices = form_choices(field);
            if choices.is_empty()
                || choices.len() != advertised.len()
                || field.get("enumNames").is_some_and(|names| {
                    names.as_array().is_none_or(|names| {
                        names.len() != choices.len() || names.iter().any(|name| !name.is_string())
                    })
                })
                || choices.iter().any(|(label, value)| {
                    label.trim().is_empty() || value.is_array() || value.is_object()
                })
            {
                return None;
            }
            Some(AskQuestionField {
                id,
                other_id,
                prompt,
                choices,
            })
        })
        .collect()
}

async fn answer_ask_questions<F, Fut>(
    schema: &Value,
    fields: Vec<AskQuestionField<'_>>,
    mut ask: F,
) -> Result<DialogAnswer>
where
    F: FnMut(HarnessUserQuestion) -> Fut,
    Fut: Future<Output = Result<HarnessLiveAnswer>>,
{
    let validator = jsonschema::validator_for(schema)?;
    let mut content = json!({});
    let mut remaining = fields.iter();
    loop {
        let (field, validation_error) = if let Some(field) = remaining.next() {
            (field, None)
        } else {
            let Err(error) = validator.validate(&content) else {
                return Ok(DialogAnswer::Reply(
                    json!({"action":"accept","content":content}),
                ));
            };
            use jsonschema::error::ValidationErrorKind;
            let property = error.instance_path.as_str().strip_prefix('/');
            let field = fields
                .iter()
                .find(|field| {
                    let answered =
                        content.get(&field.id).is_some() || content.get(&field.other_id).is_some();
                    match error.kind {
                        ValidationErrorKind::MinProperties { .. } => !answered,
                        ValidationErrorKind::MaxProperties { .. } => answered,
                        _ => property.is_some_and(|id| id == field.id || id == field.other_id),
                    }
                })
                .with_context(|| format!("Invalid Antigravity question form: {error}"))?;
            (field, Some(error.to_string()))
        };
        let values = content.as_object_mut().expect("form content is an object");
        values.remove(&field.id);
        values.remove(&field.other_id);
        let mut options: Vec<_> = field
            .choices
            .iter()
            .map(|(label, _)| option(label, ""))
            .collect();
        let other_index = options.len();
        options.extend([
            option("Other", "Write your own answer"),
            option("Skip", "Leave this question unanswered"),
            option("Cancel form", "Dismiss this request"),
            option("Decline", "Decline this request"),
        ]);
        let mut question = HarnessUserQuestion {
            kind: HarnessQuestionKind::AcpQuestion { other_index },
            question: field.prompt.to_owned(),
            options,
        };
        if let Some(error) = validation_error {
            question
                .question
                .push_str(&format!("\nForm validation failed: {error}"));
        }
        loop {
            let answer = ask(question.clone()).await?;
            if let Some((_, value)) = field.choices.get(answer.selected_index) {
                values.insert(field.id.clone(), value.clone());
                break;
            }
            match answer.selected_index - other_index {
                0 => {
                    let notes = answer.notes.as_deref().unwrap_or_default().trim();
                    if notes.is_empty() {
                        continue;
                    }
                    values.insert(field.other_id.clone(), json!(notes));
                }
                1 => {}
                2 => return Ok(DialogAnswer::Reply(json!({"action":"cancel"}))),
                3 => return Ok(DialogAnswer::Reply(json!({"action":"decline"}))),
                _ => bail!("Unavailable ACP question selection"),
            }
            break;
        }
    }
}

// ACP form content is an object. A tagged tuple keeps UI actions outside its field namespace.
pub(crate) fn encode_dialog_selection(selection: Value) -> Value {
    json!(["forgra/acp-selection", selection])
}

pub(crate) fn dialog_selection(answer: &Value) -> Option<&Value> {
    match answer.as_array()?.as_slice() {
        [tag, selection] if tag == "forgra/acp-selection" && selection.is_object() => {
            Some(selection)
        }
        _ => None,
    }
}

pub(crate) fn validate_form_answer(schema: &Value, answer: Value) -> Result<Value> {
    if let Some(answer) = dialog_selection(&answer) {
        return match answer["index"].as_u64() {
            Some(1) => {
                let value: Value = serde_json::from_str(
                    answer["notes"]
                        .as_str()
                        .context("Enter the form as JSON in the answer notes")?,
                )
                .context("Enter the form as a JSON object")?;
                crate::artifacts::validate_json(&value, schema)?;
                Ok(json!({"action":"accept","content":value}))
            }
            Some(2) => Ok(json!({"action":"decline"})),
            Some(3) => Ok(json!({"action":"cancel"})),
            _ => bail!("Unknown form action"),
        };
    }
    if let Err(error) = crate::artifacts::validate_json(&answer, schema) {
        // Older queue clients use a bare decline/cancel when the schema rejects it as content.
        if matches!(answer["action"].as_str(), Some("decline" | "cancel"))
            && answer.as_object().is_some_and(|o| o.len() == 1)
        {
            return Ok(answer);
        }
        return Err(error);
    }
    Ok(json!({"action":"accept","content":answer}))
}

#[cfg(test)]
#[test]
fn form_fields_can_be_named_answer_and_index() {
    let schema = json!({"type":"object","required":["answer","index"]});
    let fields = json!({"answer":"yes","index":2});
    assert_eq!(
        validate_form_answer(&schema, fields.clone()).unwrap(),
        json!({"action":"accept","content":fields})
    );
    assert_eq!(
        validate_form_answer(&schema, encode_dialog_selection(json!({"index":2}))).unwrap(),
        json!({"action":"decline"})
    );
}

fn same_path_in_cwd(cwd: &Utf8Path, left: &str, right: &str) -> bool {
    let left = Utf8Path::new(left);
    let right = Utf8Path::new(right);
    let has_parent = |path: &Utf8Path| {
        path.components()
            .any(|component| matches!(component, camino::Utf8Component::ParentDir))
    };
    if has_parent(left) || has_parent(right) {
        return false;
    }
    cwd.join(left).components().eq(cwd.join(right).components())
}

fn permission_response(
    policy: ApprovalPolicy,
    choices: &[Value],
    tool: &Value,
    read_only: bool,
    cwd: &Utf8Path,
) -> Option<Value> {
    let select = |kind: &str| {
        choices
            .iter()
            .find(|v| v["kind"] == kind)
            .and_then(|v| v["optionId"].as_str())
            .map(selected)
    };
    let decline = || select("reject_once").unwrap_or_else(cancelled);
    if policy == ApprovalPolicy::FullAccess {
        return Some(
            select("allow_once")
                .or_else(|| select("allow_always"))
                .unwrap_or_else(decline),
        );
    }
    if read_only && matches!(tool["kind"].as_str(), Some("edit" | "delete" | "move")) {
        return Some(decline());
    }
    if policy == ApprovalPolicy::AskUser {
        return None;
    }
    if auto_permission_decision(tool, cwd)? {
        select("allow_once")
    } else {
        Some(decline())
    }
}

// Use the provider's action inputs. Display titles and summaries do not authorize an action.
fn auto_permission_decision(tool: &Value, cwd: &Utf8Path) -> Option<bool> {
    let raw = &tool["rawInput"];
    match tool["kind"].as_str() {
        Some("execute") => {
            let command = raw
                .get("CommandLine")
                .or_else(|| raw.get("command"))?
                .as_str()?;
            let dir = raw
                .get("Cwd")
                .or_else(|| raw.get("cwd"))
                .and_then(Value::as_str);
            let decision = codex_approval_decision(
                ApprovalPolicy::Auto,
                "item/commandExecution/requestApproval",
                &json!({"command":command}),
                cwd,
            )
            .approved();
            if decision == Some(true) && dir.is_some_and(|d| !same_path_in_cwd(cwd, d, ".")) {
                None
            } else {
                decision
            }
        }
        Some("edit") => {
            let path = raw
                .get("Path")
                .or_else(|| raw.get("TargetFile"))
                .or_else(|| raw.get("AbsolutePath"))
                .or_else(|| raw.get("path"))?
                .as_str()?;
            if tool["locations"].as_array().into_iter().flatten().any(|l| {
                l["path"]
                    .as_str()
                    .is_none_or(|loc| !same_path_in_cwd(cwd, loc, path))
            }) {
                return None;
            }
            codex_approval_decision(
                ApprovalPolicy::Auto,
                "item/fileChange/requestApproval",
                &json!({"path":path}),
                cwd,
            )
            .approved()
        }
        _ => None,
    }
}

fn form_choices(field: &Value) -> Vec<(String, Value)> {
    if let Some(options) = field["oneOf"].as_array() {
        return options
            .iter()
            .filter_map(|v| Some((v["title"].as_str()?.into(), v.get("const")?.clone())))
            .collect();
    }
    if let Some(options) = field["enum"].as_array() {
        return options
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    field["enumNames"]
                        .get(i)
                        .and_then(Value::as_str)
                        .or(v.as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string()),
                    v.clone(),
                )
            })
            .collect();
    }
    if field["type"] == "boolean" {
        return vec![
            ("Yes".into(), Value::Bool(true)),
            ("No".into(), Value::Bool(false)),
        ];
    }
    Vec::new()
}
