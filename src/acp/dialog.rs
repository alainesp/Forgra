mod opencode;
use super::Provider;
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
    pub(crate) opencode: bool,
    pub(crate) draft: Option<Utf8PathBuf>,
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

struct LocalOnly;

impl jsonschema::Retrieve for LocalOnly {
    fn retrieve(
        &self,
        _: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("ACP forms cannot retrieve external schemas".into())
    }
}

struct FormSchema {
    validator: jsonschema::Validator,
    registry: jsonschema::Registry,
    base: jsonschema::Uri<String>,
}

impl FormSchema {
    fn compile(schema: &Value) -> Result<Self> {
        ensure!(schema.is_object(), "Expected an ACP object schema");
        let validator = jsonschema::options()
            .with_retriever(LocalOnly)
            .build(schema)?;
        // The validator checks answers. Use the same draft and local-only
        // resolution for the root type and the presentation of field choices.
        let resource = validator.draft().create_resource(schema.clone());
        let base = jsonschema::Uri::parse(resource.id().unwrap_or("json-schema:///").to_owned())?;
        let registry = jsonschema::Registry::options()
            .retriever(LocalOnly)
            .build([(base.as_str(), resource)])?;
        let form = Self {
            validator,
            registry,
            base,
        };
        for definition in form.definitions(schema) {
            ensure!(
                definition != false
                    && definition.get("type").is_none_or(|t| {
                        t == "object"
                            || t.as_array()
                                .is_some_and(|types| types.iter().any(|t| t == "object"))
                    }),
                "Expected an ACP object schema"
            );
        }
        Ok(form)
    }

    fn definitions<'a>(&'a self, field: &'a Value) -> impl Iterator<Item = &'a Value> {
        let mut resolver = self.registry.resolver(self.base.clone());
        let mut seen = std::collections::BTreeSet::new();
        std::iter::successors(Some(field), move |value| {
            let resolved = resolver.lookup(value["$ref"].as_str()?).ok()?;
            resolver = resolved.resolver().clone();
            let target = resolved.contents();
            seen.insert(std::ptr::from_ref(target)).then_some(target)
        })
    }
}

impl AcpDialog {
    #[cfg(test)]
    pub(crate) fn new(
        msg: &Value,
        opts: &HarnessOptions,
        read_only: bool,
        cwd: &Utf8Path,
    ) -> Result<Option<Self>> {
        Self::new_for(Provider::Antigravity, msg, opts, read_only, cwd)
    }

    pub(crate) fn new_for(
        provider: Provider,
        msg: &Value,
        opts: &HarnessOptions,
        read_only: bool,
        cwd: &Utf8Path,
    ) -> Result<Option<Self>> {
        let mut p = msg["params"].clone();
        let label = provider.display_name();
        let (question, automatic) = match msg["method"].as_str() {
            Some("session/request_permission") => {
                if provider == Provider::OpenCode
                    && read_only
                    && p["toolCall"]["kind"] == "execute"
                    && let Some(choices) = p.get_mut("options").and_then(Value::as_array_mut)
                {
                    // A persistent grant would let later commands skip review.
                    choices.retain(|v| {
                        matches!(v["kind"].as_str(), Some("allow_once" | "reject_once"))
                    });
                }
                let choices = p["options"].as_array().map_or(&[][..], Vec::as_slice);
                let tool = &p["toolCall"];
                let mut ids = std::collections::BTreeSet::new();
                let options = choices
                    .iter()
                    .map(|v| {
                        let id = v["optionId"].as_str()?;
                        let label = v["name"].as_str()?;
                        (!id.trim().is_empty() && !label.trim().is_empty() && ids.insert(id))
                            .then(|| option(label, id))
                    })
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default();
                let action =
                    crate::log_redaction::redact_secrets(&serde_json::to_string_pretty(tool)?);
                let child = tool["_meta"]
                    .get("opencode/child-session")
                    .filter(|_| provider == Provider::OpenCode)
                    .map(|c| {
                        format!(
                            " child {}",
                            crate::log_redaction::redact_secrets(
                                c["title"]
                                    .as_str()
                                    .or_else(|| c["id"].as_str())
                                    .unwrap_or("unknown")
                            )
                        )
                    })
                    .unwrap_or_default();
                let question = HarnessUserQuestion {
                    explain: None,
                    question: format!("{label}{child} requests permission\n{action}"),
                    kind: HarnessQuestionKind::AcpPermission,
                    options,
                };
                let automatic = if question.options.is_empty() {
                    Some(cancelled())
                } else {
                    permission_response(
                        provider,
                        opts.codex_approval_policy(),
                        choices,
                        tool,
                        read_only,
                        cwd,
                    )
                };
                (question, automatic)
            }
            Some("elicitation/create" | "session/elicitation" | "session/request_input")
                if p["mode"] != "url" =>
            {
                let schema = &p["requestedSchema"];
                FormSchema::compile(schema)?;
                let default_message = format!("{label} needs input");
                let title = if provider == Provider::OpenCode {
                    p["message"]
                        .as_str()
                        .and_then(opencode::normalize_title)
                        .unwrap_or_else(|| default_message.clone())
                } else {
                    p["message"]
                        .as_str()
                        .unwrap_or(default_message.as_str())
                        .to_owned()
                };
                let question = format!(
                    "{title}\nSupply the form as JSON in the answer notes.\n{}",
                    serde_json::to_string_pretty(schema)?
                );
                (
                    HarnessUserQuestion {
                        explain: None,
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
            opencode: provider == Provider::OpenCode,
            draft: None,
            id: msg["id"].clone(),
            params: p,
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
            if self.question.options.is_empty() {
                return Ok(DialogAnswer::Reply(cancelled()));
            }
            let answer = ask(self.question.clone()).await?;
            return Ok(DialogAnswer::Reply(
                self.reply_permission(answer.selected_index)?,
            ));
        }
        let schema = &self.params["requestedSchema"];
        let form = FormSchema::compile(schema)?;
        let validator = &form.validator;
        if self.opencode
            && let Some(fields) = opencode::fields(schema, &form)
        {
            return opencode::interact(self, &form, fields, ask).await;
        }
        if !self.opencode
            && let Some(questions) = ask_question_fields(schema, &form)
        {
            return answer_ask_questions(validator, questions, ask).await;
        }
        let Some(properties) = schema["properties"].as_object().filter(|p| !p.is_empty()) else {
            let mut question = self.question.clone();
            loop {
                let answer = ask(question.clone()).await?;
                let selection = encode_dialog_selection(json!({
                    "index":answer.selected_index + 1, "notes":answer.notes
                }));
                match form_reply(validator, selection) {
                    Ok(reply) => return Ok(DialogAnswer::Reply(reply)),
                    Err(error) => {
                        question.question = format!(
                            "{}\nForm validation failed: {error}",
                            self.question.question
                        );
                    }
                }
            }
        };
        let message = self.params["message"].as_str().unwrap_or("ACP form");
        let opencode_message = self.params["message"].as_str().unwrap_or_default();
        let field_count = properties.len();
        let mut review_error = None::<String>;
        loop {
            let mut values = json!({});
            for (field_index, (id, field)) in properties.iter().enumerate() {
                let required = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|name| name == id);
                // Use a referenced field's presentation hints. Validation below
                // always uses the complete schema, including any sibling constraints.
                let definition = form.definitions(field).last().unwrap_or(field);
                let choices = form_choices(definition, &form);
                let alternatives = definition.get("oneOf").or_else(|| definition.get("anyOf"));
                let typed = choices.is_empty()
                    || alternatives
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.len() > choices.len());
                let mut options = Vec::new();
                if typed {
                    options.push(option("Enter value", "Use the answer notes"));
                }
                let first_choice = options.len();
                options.extend(choices.iter().map(|(label, _)| option(label, "")));
                let skip = if !required {
                    let n = options.len();
                    options.push(option("Skip", "Leave the optional field empty"));
                    Some(n)
                } else {
                    None
                };
                let cancel = options.len();
                options.push(option("Cancel form", "Dismiss this request"));
                let hint = |key: &str| field[key].as_str().or_else(|| definition[key].as_str());
                let heading = hint("title").unwrap_or(id);
                let description = hint("description").unwrap_or("");
                let field_type = hint("type");
                let opencode_prompt = |validation: Option<String>| {
                    let mut extra = Vec::new();
                    if typed {
                        extra.push(format!(
                            "Enter a JSON {} ({}).",
                            field_type.unwrap_or("value"),
                            if required { "required" } else { "optional" }
                        ));
                    }
                    extra.extend(validation);
                    opencode::compose_question(
                        hint("title"),
                        hint("description"),
                        id,
                        opencode_message,
                        (field_count > 1).then_some((field_index + 1, field_count)),
                        extra,
                    )
                };
                let review_failure = review_error
                    .take()
                    .map(|error| format!("Form validation failed: {error}"));
                let mut prompt = if self.opencode {
                    opencode_prompt(review_failure)
                } else {
                    let mut prompt = format!(
                        "{message}\n{heading} ({id}, {}{})\n{description}",
                        field_type.unwrap_or("choice"),
                        if required { ", required" } else { "" }
                    );
                    if let Some(error) = review_failure {
                        prompt = format!("{prompt}\n{error}");
                    }
                    prompt
                };
                loop {
                    let answer = ask(HarnessUserQuestion {
                        explain: None,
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
                    let value = if n < first_choice {
                        let text = answer.notes.as_deref().unwrap_or_default();
                        if field_type == Some("string") {
                            Some(json!(text))
                        } else {
                            Some(serde_json::from_str(text).unwrap_or_else(|_| json!(text)))
                        }
                    } else {
                        choices.get(n - first_choice).map(|(_, v)| v.clone())
                    };
                    // Keep the root schema in scope for local references. Leave
                    // missing fields and cross-field constraints to final review.
                    if let Some(v) = value
                        && !validator
                            .iter_errors(&json!({(id): &v}))
                            .any(|error| error.schema_path.as_str().starts_with("/properties/"))
                    {
                        values[id] = v;
                        break;
                    }
                    prompt = if self.opencode {
                        opencode_prompt(Some(format!("Enter a value matching {field}.")))
                    } else {
                        format!("{heading} ({id})\nEnter a value matching {}.", field)
                    };
                }
            }
            let review = HarnessUserQuestion {
                explain: None,
                kind: HarnessQuestionKind::AcpForm,
                question: format!("{message}\n{}", serde_json::to_string_pretty(&values)?),
                options: vec![
                    option("Submit", "Send these values"),
                    option("Edit", "Review the fields again"),
                    option("Decline", "Decline this request"),
                ],
            };
            match ask(review).await?.selected_index {
                0 => match accept_form(validator, values) {
                    Ok(reply) => return Ok(DialogAnswer::Reply(reply)),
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

    pub(super) fn permission_denied(&self, reply: &Value) -> bool {
        if self.question.kind != HarnessQuestionKind::AcpPermission {
            return false;
        }
        let outcome = &reply["outcome"];
        outcome["outcome"] == "cancelled"
            || self.params["options"].as_array().is_some_and(|options| {
                options.iter().any(|option| {
                    option["optionId"] == outcome["optionId"]
                        && matches!(
                            option["kind"].as_str(),
                            Some("reject_once" | "reject_always")
                        )
                })
            })
    }

    pub fn reply_permission(&self, selected_index: usize) -> Result<Value> {
        ensure!(
            self.question.kind == HarnessQuestionKind::AcpPermission,
            "ACP dialog is not a permission request"
        );
        if self.question.options.is_empty() {
            return Ok(cancelled());
        }
        let id = self.params["options"]
            .get(selected_index)
            .and_then(|v| v["optionId"].as_str())
            .context("unavailable ACP permission selection")?;
        Ok(selected(id))
    }
}

struct AskQuestionField<'a> {
    sensitive: bool,
    id: String,
    other_id: String,
    prompt: &'a str,
    choices: Vec<(String, Value)>,
}

fn sensitive_schema<'a>(field: &'a Value, form: &'a FormSchema) -> bool {
    let mut pending = vec![field];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(value)) {
            continue;
        }
        match value {
            Value::Array(items) => pending.extend(items),
            Value::Object(fields) => {
                for (key, value) in fields {
                    match key.as_str() {
                        "format" if value == "password" => return true,
                        "writeOnly" | "isSecret" | "is_secret" | "secret" | "sensitive"
                        | "isSensitive" | "is_sensitive"
                            if value != false =>
                        {
                            return true;
                        }
                        "$dynamicRef" | "$recursiveRef" => return true,
                        _ => pending.push(value),
                    }
                }
                if fields.contains_key("$ref") {
                    let mut targets = form.definitions(value).skip(1).peekable();
                    if targets.peek().is_none() {
                        return true;
                    }
                    pending.extend(targets);
                }
            }
            _ => {}
        }
    }
    false
}

// Antigravity represents each single-select question as two alternative properties.
// Either may be omitted so a custom answer can stand on its own.
fn ask_question_fields<'a>(
    schema: &'a Value,
    form: &FormSchema,
) -> Option<Vec<AskQuestionField<'a>>> {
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
        || max < pair_count as u64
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
            let choices = form_choices(field, form);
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
            // Without Skip, each pair needs a known valid answer. A single
            // suggestion may fall short of the batch minimum checked above.
            if !choices.iter().any(|(_, value)| {
                form.validator
                    .iter_errors(&json!({(id.as_str()): value}))
                    .all(|error| {
                        matches!(
                            error.kind,
                            jsonschema::error::ValidationErrorKind::MinProperties { .. }
                        )
                    })
            }) {
                return None;
            }
            Some(AskQuestionField {
                sensitive: sensitive_schema(field, form),
                id,
                other_id,
                prompt,
                choices,
            })
        })
        .collect()
}

async fn answer_ask_questions<F, Fut>(
    validator: &jsonschema::Validator,
    fields: Vec<AskQuestionField<'_>>,
    mut ask: F,
) -> Result<DialogAnswer>
where
    F: FnMut(HarnessUserQuestion) -> Fut,
    Fut: Future<Output = Result<HarnessLiveAnswer>>,
{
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
            let property = error.instance_path.as_str().strip_prefix('/');
            let field = fields
                .iter()
                .find(|field| property.is_some_and(|id| id == field.id || id == field.other_id))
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
        options.push(option("Other", "Write your own answer"));
        let mut question = HarnessUserQuestion {
            explain: (!field.sensitive)
                .then(|| crate::user_questions::ExplainIdentity::new(fields.len() > 1)),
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
            if answer.selected_index != other_index {
                bail!("Unavailable ACP question selection");
            }
            let notes = answer.notes.as_deref().unwrap_or_default().trim();
            if notes.is_empty() {
                continue;
            }
            values.insert(field.other_id.clone(), json!(notes));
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
    form_reply(&FormSchema::compile(schema)?.validator, answer)
}

fn accept_form(validator: &jsonschema::Validator, answer: Value) -> Result<Value> {
    ensure!(answer.is_object(), "Enter the form as a JSON object");
    if let Err(error) = validator.validate(&answer) {
        bail!("{error} at {}", error.instance_path);
    }
    Ok(json!({"action":"accept","content":answer}))
}

fn form_reply(validator: &jsonschema::Validator, answer: Value) -> Result<Value> {
    if let Some(answer) = dialog_selection(&answer) {
        return match answer["index"].as_u64() {
            Some(1) => {
                let value: Value = serde_json::from_str(
                    answer["notes"]
                        .as_str()
                        .context("Enter the form as JSON in the answer notes")?,
                )
                .context("Enter the form as a JSON object")?;
                accept_form(validator, value)
            }
            Some(2) => Ok(json!({"action":"decline"})),
            Some(3) => Ok(json!({"action":"cancel"})),
            _ => bail!("Unknown form action"),
        };
    }
    // Older queue clients use a bare decline/cancel when the schema rejects it as content.
    if matches!(answer["action"].as_str(), Some("decline" | "cancel"))
        && answer.as_object().is_some_and(|o| o.len() == 1)
        && !validator.is_valid(&answer)
    {
        return Ok(answer);
    }
    accept_form(validator, answer)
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
    provider: Provider,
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
    if provider == Provider::OpenCode && read_only {
        match tool["kind"].as_str() {
            Some("edit" | "delete" | "move") => return Some(decline()),
            Some("execute") => {
                // Full Access cannot grant arbitrary commands in a read-only turn.
                return match opencode::read_only_shell_decision(tool, cwd) {
                    Some(false) => Some(decline()),
                    Some(true) if policy != ApprovalPolicy::AskUser => {
                        Some(select("allow_once").unwrap_or_else(decline))
                    }
                    _ => None,
                };
            }
            _ if tool["name"] == "shell" => return Some(decline()),
            _ => {}
        }
    }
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
    if matches!(
        policy,
        ApprovalPolicy::AskUser | ApprovalPolicy::ProviderAuto
    ) {
        return None;
    }
    if auto_permission_decision(tool, cwd)? {
        select("allow_once")
    } else {
        Some(decline())
    }
}

// All supplied spellings must identify the same action before Auto can decide.
fn action_input<'a>(
    raw: &'a Value,
    keys: &[&str],
    same: impl Fn(&str, &str) -> bool,
) -> Option<&'a str> {
    let mut values = keys.iter().filter_map(|key| raw.get(*key));
    let first = values.next()?.as_str().filter(|s| !s.trim().is_empty())?;
    values
        .all(|v| v.as_str().is_some_and(|s| same(first, s)))
        .then_some(first)
}

// Use the provider's action inputs. Display titles and summaries do not authorize an action.
fn auto_permission_decision(tool: &Value, cwd: &Utf8Path) -> Option<bool> {
    let raw = &tool["rawInput"];
    let same_path = |a: &str, b: &str| same_path_in_cwd(cwd, a, b);
    match tool["kind"].as_str() {
        Some("execute") => {
            let command = action_input(raw, &["CommandLine", "command"], |a, b| a == b)?;
            let dir = if raw.get("Cwd").is_some() || raw.get("cwd").is_some() {
                action_input(raw, &["Cwd", "cwd"], same_path)?
            } else {
                "."
            };
            let decision = codex_approval_decision(
                ApprovalPolicy::Auto,
                "item/commandExecution/requestApproval",
                &json!({"command":command}),
                cwd,
            )
            .approved();
            if decision == Some(true) && !same_path(dir, ".") {
                None
            } else {
                decision
            }
        }
        Some("edit") => {
            let path = action_input(
                raw,
                &["Path", "TargetFile", "AbsolutePath", "path", "filePath"],
                same_path,
            )?;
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

fn form_choices(field: &Value, form: &FormSchema) -> Vec<(String, Value)> {
    if let Some(options) = field["oneOf"]
        .as_array()
        .or_else(|| field["anyOf"].as_array())
    {
        return options
            .iter()
            .filter_map(|alternative| {
                let hint = |key: &str| form.definitions(alternative).find_map(|v| v.get(key));
                Some((hint("title")?.as_str()?.into(), hint("const")?.clone()))
            })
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
