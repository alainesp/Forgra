mod opencode;
use super::Provider;
use super::*;
use crate::harness_adapters::{
    EffectiveApproval, HarnessLiveAnswer, HarnessQuestionKind, codex_approval_decision,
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
    option_with_recommended(label, description, false)
}

fn option_with_recommended(
    label: &str,
    description: &str,
    recommended: bool,
) -> UserQuestionOption {
    UserQuestionOption {
        label: label.into(),
        description: description.into(),
        recommended,
    }
}

#[derive(Debug, thiserror::Error)]
#[error("This question needs user input")]
pub(crate) struct AutoAnswerNeedsUserInput;

/// Recommended answers given while a form is filled in. They are reported
/// only after the whole form is accepted, so a validation retry (which then
/// asks the user) never leaves a phantom `Auto (recommended)` exchange.
struct AutoAnswers {
    enabled: bool,
    accepted: Vec<(String, HarnessUserQuestion, HarnessLiveAnswer)>,
}

impl AutoAnswers {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            accepted: Vec::new(),
        }
    }

    /// Uses the recommended choice for an eligible field, otherwise asks.
    async fn answer<F, Fut>(
        &mut self,
        key: &str,
        question: HarnessUserQuestion,
        sensitive: bool,
        ask: &mut F,
    ) -> Result<HarnessLiveAnswer>
    where
        F: FnMut(HarnessUserQuestion) -> Fut,
        Fut: Future<Output = Result<HarnessLiveAnswer>>,
    {
        self.forget(key);
        if self.enabled
            && let Some(selection) =
                crate::user_questions::resolve_recommended_auto_answer(&question, sensitive, None)
        {
            let answer = selection.to_live_answer(None);
            self.accepted
                .push((key.to_owned(), question, answer.clone()));
            return Ok(answer);
        }
        ask(question).await
    }

    /// Drops a field's auto-answer after its value was rejected.
    fn forget(&mut self, key: &str) {
        self.accepted.retain(|(existing, _, _)| existing != key);
    }

    fn finish<A>(self, on_auto: &mut A, reply: DialogAnswer) -> Result<DialogAnswer>
    where
        A: FnMut(HarnessUserQuestion, HarnessLiveAnswer) -> Result<()>,
    {
        if matches!(reply, DialogAnswer::Reply(_)) {
            for (_, question, answer) in self.accepted {
                on_auto(question, answer)?;
            }
        }
        Ok(reply)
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
    fn sensitive_form(&self, form: &FormSchema) -> bool {
        let schema = &self.params["requestedSchema"];
        sensitive_schema(schema, form)
            || schema["properties"].as_object().is_some_and(|properties| {
                properties
                    .keys()
                    .any(|key| crate::log_redaction::is_secret_key_name(key))
            })
            || (self.opencode && opencode::sensitive(&self.params))
    }

    pub(crate) fn queued_form_identity(
        &self,
    ) -> Result<Box<crate::user_questions::ExplainIdentity>> {
        let schema = &self.params["requestedSchema"];
        let form = FormSchema::compile(schema)?;
        let mut id = crate::user_questions::ExplainIdentity::new(true);
        id.secret = self.sensitive_form(&form);
        if !self.opencode
            && let Some(fields) = ask_question_fields(schema, &form)
        {
            for field in fields {
                id.fields.push(crate::user_questions::TranscriptField {
                    id: uuid::Uuid::new_v4(),
                    key: field.id,
                    companion: Some(field.other_id),
                    prompt: field.prompt.to_owned(),
                    choices: field
                        .choices
                        .into_iter()
                        .map(|(label, value, _)| (label, value))
                        .collect(),
                });
            }
        } else if let Some(properties) = schema["properties"].as_object() {
            let companion = |key: &str| {
                self.opencode
                    .then(|| opencode_custom_companion(key, properties, &form))
                    .flatten()
            };
            for (key, field) in properties {
                if key.strip_suffix("_custom").and_then(companion).is_some() {
                    continue;
                }
                let definition = form.definitions(field).last().unwrap_or(field);
                let hint = |name: &str| form.definitions(field).find_map(|v| v[name].as_str());
                let prompt = hint("description")
                    .filter(|s| !s.is_empty())
                    .or_else(|| hint("title"))
                    .unwrap_or(key);
                id.fields.push(crate::user_questions::TranscriptField {
                    id: uuid::Uuid::new_v4(),
                    key: key.clone(),
                    prompt: prompt.to_owned(),
                    companion: companion(key).cloned(),
                    choices: form_field_presentation(field, definition, &form)
                        .choices
                        .into_iter()
                        .map(|(label, value, _)| (label, value))
                        .collect(),
                });
            }
        }
        if id.fields.is_empty() {
            id.secret = true;
        }
        Ok(id)
    }

    #[cfg(test)]
    pub(crate) fn new(
        msg: &Value,
        opts: &HarnessOptions,
        read_only: bool,
        cwd: &Utf8Path,
    ) -> Result<Option<Self>> {
        Self::new_for(
            Provider::Antigravity,
            msg,
            EffectiveApproval::from_policy(opts.codex_approval_policy()),
            read_only,
            cwd,
        )
    }

    pub(crate) fn new_for(
        provider: Provider,
        msg: &Value,
        effective: EffectiveApproval,
        read_only: bool,
        cwd: &Utf8Path,
    ) -> Result<Option<Self>> {
        let mut p = msg["params"].clone();
        let label = provider.display_name();
        let (question, automatic) = match msg["method"].as_str() {
            Some("session/request_permission") => {
                if let Some(choices) = p.get_mut("options").and_then(Value::as_array_mut) {
                    // A persistent grant would let later commands skip review.
                    choices.retain(|v| {
                        matches!(v["kind"].as_str(), Some("allow_once" | "reject_once"))
                    });
                }
                if provider == Provider::Copilot {
                    super::copilot::normalize_permission(&mut p["toolCall"]);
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
                    restored_indices: Vec::new(),
                };
                let automatic = if question.options.is_empty() {
                    Some(cancelled())
                } else {
                    permission_response(provider, effective, choices, tool, read_only, cwd)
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
                        kind: HarnessQuestionKind::AcpFormQuestion {
                            other_index: Some(0),
                            multi: false,
                        },
                        options: vec![option("Other", "Write the form as a JSON object")],
                        restored_indices: Vec::new(),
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

    #[cfg(test)]
    pub async fn interact<F, Fut>(&self, ask: F) -> Result<DialogAnswer>
    where
        F: FnMut(HarnessUserQuestion) -> Fut,
        Fut: Future<Output = Result<HarnessLiveAnswer>>,
    {
        self.interact_with_policy(false, ask, |_, _| Ok(())).await
    }

    pub(crate) async fn interact_with_policy<F, Fut, A>(
        &self,
        auto_answer: bool,
        mut ask: F,
        mut on_auto: A,
    ) -> Result<DialogAnswer>
    where
        F: FnMut(HarnessUserQuestion) -> Fut,
        Fut: Future<Output = Result<HarnessLiveAnswer>>,
        A: FnMut(HarnessUserQuestion, HarnessLiveAnswer) -> Result<()>,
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
        let auto_answer = auto_answer && self.question.kind != HarnessQuestionKind::AcpForm;
        let schema = &self.params["requestedSchema"];
        let form = FormSchema::compile(schema)?;
        let validator = &form.validator;
        if self.opencode
            && let Some(fields) = opencode::fields(schema, &form)
        {
            return opencode::interact(self, &form, fields, auto_answer, ask, on_auto).await;
        }
        if !self.opencode
            && let Some(questions) = ask_question_fields(schema, &form)
        {
            return answer_ask_questions(validator, questions, auto_answer, ask, on_auto).await;
        }
        // Generic forms also carry the sensitivity signal used by chat transcripts.
        // Check the entire schema, including custom answer fields and references.
        let sensitive = self.sensitive_form(&form);
        let identity = |batch| {
            let mut id = crate::user_questions::ExplainIdentity::new(batch);
            id.secret = sensitive;
            id
        };
        let Some(properties) = schema["properties"].as_object().filter(|p| !p.is_empty()) else {
            let base_question = self.question.clone();
            let mut question = self.question.clone();
            question.explain = Some(identity(false));
            loop {
                let answer = ask(question.clone()).await?;
                let selection = encode_dialog_selection(json!({
                    "index":answer.selected_index + 1, "notes":answer.notes
                }));
                match form_reply(validator, selection) {
                    Ok(reply) => return Ok(DialogAnswer::Reply(reply)),
                    Err(error) => {
                        question.explain = Some({
                            let mut id = identity(false);
                            id.retry = true;
                            id
                        });
                        question.question = format!(
                            "{}\nForm validation failed: {error}",
                            base_question.question
                        );
                    }
                }
            }
        };
        let message = self.params["message"].as_str().unwrap_or("ACP form");
        let opencode_message = self.params["message"].as_str().unwrap_or_default();
        let entries = properties
            .iter()
            .filter(|(id, _)| {
                !self.opencode
                    || id.strip_suffix("_custom").is_none_or(|parent| {
                        opencode_custom_companion(parent, properties, &form).is_none()
                    })
            })
            .collect::<Vec<_>>();
        let field_count = entries.len();
        let mut values = json!({});
        let mut index = 0;
        let mut error = String::new();
        let mut navigation = FormNavigation::default();
        let mut auto = AutoAnswers::new(auto_answer);
        loop {
            if index == field_count {
                match navigation.validate(
                    &form.validator,
                    &values,
                    entries.iter().map(|(id, _)| id.as_str()),
                    sensitive,
                ) {
                    Ok(answer) => return auto.finish(&mut on_auto, answer),
                    Err((field, message)) => {
                        index = field;
                        error = message;
                        continue;
                    }
                }
            }
            let field_index = index;
            let (id, field) = entries[field_index];
            // Use a referenced field's presentation hints. Validation below
            // always uses the complete schema, including any sibling constraints.
            let definition = form.definitions(field).last().unwrap_or(field);
            let companion = self
                .opencode
                .then(|| opencode_custom_companion(id, properties, &form))
                .flatten()
                .map(|key| key.as_str());
            let mut presentation = form_field_presentation(field, definition, &form);
            if companion.is_some() {
                presentation.custom = true;
            }
            let choices = presentation.choices;
            let mut options = choices
                .iter()
                .map(|(label, _, recommended)| option_with_recommended(label, "", *recommended))
                .collect::<Vec<_>>();
            let other_index = presentation.custom.then(|| {
                let index = options.len();
                options.push(option("Other", "Write a custom answer"));
                index
            });
            let keep = navigation.add_keep(&mut options);
            let hint = |key: &str| field[key].as_str().or_else(|| definition[key].as_str());
            let heading = hint("title").unwrap_or(id);
            let description = hint("description").unwrap_or("");
            let field_type = hint("type");
            let prompt = |error: Option<&str>| {
                if self.opencode {
                    let mut extra = Vec::new();
                    if presentation.custom {
                        extra.push(format!(
                            "Enter a JSON {} (required).",
                            field_type.unwrap_or("value"),
                        ));
                    }
                    if let Some(error) = error {
                        extra.push(error.to_owned());
                    }
                    opencode::compose_question(
                        hint("title"),
                        hint("description"),
                        id,
                        opencode_message,
                        (field_count > 1).then_some((field_index + 1, field_count)),
                        extra,
                    )
                } else {
                    let mut prompt = format!(
                        "{message}\n{heading} ({id}, {}, required)\n{description}",
                        field_type.unwrap_or("choice"),
                    );
                    if let Some(error) = error {
                        prompt.push('\n');
                        prompt.push_str(error);
                    }
                    prompt
                }
            };
            let field_error = if error.is_empty() {
                None
            } else {
                Some(error.as_str())
            };
            let mut retry = field_error.is_some() && navigation.targeted;
            let mut current_prompt = prompt(field_error);
            loop {
                let question = HarnessUserQuestion {
                    explain: Some({
                        let mut identity = identity(field_count > 1);
                        identity.keep_index = keep;
                        identity.retry = retry;
                        identity.decision = Some(
                            hint("description")
                                .filter(|s| !s.is_empty())
                                .or_else(|| hint("title"))
                                .unwrap_or(id)
                                .to_owned(),
                        );
                        identity
                    }),
                    restored_indices: Vec::new(),
                    kind: HarnessQuestionKind::AcpFormQuestion {
                        other_index,
                        multi: presentation.multi,
                    },
                    question: current_prompt.clone(),
                    options: options.clone(),
                };
                let answer = auto.answer(id, question, sensitive, &mut ask).await?;
                if navigation.keep(keep, &answer) {
                    error.clear();
                    break;
                }
                let mut candidate = values.clone();
                if let Some(companion) = companion {
                    candidate.as_object_mut().unwrap().remove(companion);
                }
                let accepted = if presentation.multi {
                    let mut indices = answer.selected_indices.clone();
                    if indices.is_empty()
                        && answer.selected_index != other_index.unwrap_or(usize::MAX)
                        && answer.selected_index < choices.len()
                    {
                        indices.push(answer.selected_index);
                    }
                    let notes = answer.notes.as_deref().unwrap_or_default().trim();
                    let mut selected = Vec::with_capacity(indices.len());
                    let mut valid = true;
                    for index in indices {
                        let Some((_, value, _)) = choices.get(index) else {
                            valid = false;
                            break;
                        };
                        selected.push(value.clone());
                    }
                    if !valid
                        || (selected.is_empty() && notes.is_empty())
                        || (!notes.is_empty() && !presentation.custom)
                    {
                        false
                    } else if let Some(companion) = companion {
                        let object = candidate.as_object_mut().unwrap();
                        object.insert(id.clone(), json!(selected));
                        if !notes.is_empty() {
                            object.insert(companion.to_owned(), json!(notes));
                        }
                        true
                    } else if !notes.is_empty() {
                        match parse_form_custom_value(notes, presentation.string_custom) {
                            Ok(custom) => {
                                selected.push(custom);
                                candidate
                                    .as_object_mut()
                                    .unwrap()
                                    .insert(id.clone(), json!(selected));
                                true
                            }
                            Err(_) => false,
                        }
                    } else {
                        candidate
                            .as_object_mut()
                            .unwrap()
                            .insert(id.clone(), json!(selected));
                        true
                    }
                } else {
                    let n = answer.selected_index;
                    if n < choices.len() && other_index != Some(n) {
                        candidate
                            .as_object_mut()
                            .unwrap()
                            .insert(id.clone(), choices[n].1.clone());
                        true
                    } else if presentation.custom && other_index == Some(n) {
                        let notes = answer.notes.as_deref().unwrap_or_default().trim();
                        if notes.is_empty() {
                            false
                        } else if let Some(companion) = companion {
                            let required = schema["required"].as_array().is_some_and(|required| {
                                required
                                    .iter()
                                    .any(|value| value.as_str() == Some(id.as_str()))
                            });
                            let object = candidate.as_object_mut().unwrap();
                            object.remove(id);
                            if required && let Some((_, first, _)) = choices.first() {
                                object.insert(id.clone(), first.clone());
                            }
                            object.insert(companion.to_owned(), json!(notes));
                            true
                        } else {
                            match parse_form_custom_value(notes, presentation.string_custom) {
                                Ok(value) => {
                                    candidate.as_object_mut().unwrap().insert(id.clone(), value);
                                    true
                                }
                                Err(_) => false,
                            }
                        }
                    } else {
                        false
                    }
                };
                if !accepted {
                    auto.forget(id);
                    retry = true;
                    current_prompt = prompt(Some(&format!("Enter a value matching {field}.")));
                    continue;
                }
                // Keep the root schema in scope for local references. Leave
                // cross-field constraints to the whole-form validation below.
                if validator
                    .iter_errors(&candidate)
                    .any(|error| error.schema_path.as_str().starts_with("/properties/"))
                {
                    auto.forget(id);
                    retry = true;
                    current_prompt = prompt(Some(&format!("Enter a value matching {field}.")));
                    continue;
                }
                values = candidate;
                error.clear();
                break;
            }
            index = navigation.next(index, field_count);
        }
    }

    pub(crate) async fn auto_answer_only<A>(&self, on_auto: A) -> Result<Option<DialogAnswer>>
    where
        A: FnMut(HarnessUserQuestion, HarnessLiveAnswer) -> Result<()>,
    {
        match self
            .interact_with_policy(
                true,
                |_| async { Err(AutoAnswerNeedsUserInput.into()) },
                on_auto,
            )
            .await
        {
            Ok(answer) => Ok(Some(answer)),
            Err(error) if error.is::<AutoAnswerNeedsUserInput>() => Ok(None),
            Err(error) => Err(error),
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
    choices: Vec<(String, Value, bool)>,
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
                || choices.iter().any(|(label, value, _)| {
                    label.trim().is_empty() || value.is_array() || value.is_object()
                })
            {
                return None;
            }
            // Without Skip, each pair needs a known valid answer. A single
            // suggestion may fall short of the batch minimum checked above.
            if !choices.iter().any(|(_, value, _)| {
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

async fn answer_ask_questions<F, Fut, A>(
    validator: &jsonschema::Validator,
    fields: Vec<AskQuestionField<'_>>,
    auto_answer: bool,
    mut ask: F,
    mut on_auto: A,
) -> Result<DialogAnswer>
where
    F: FnMut(HarnessUserQuestion) -> Fut,
    Fut: Future<Output = Result<HarnessLiveAnswer>>,
    A: FnMut(HarnessUserQuestion, HarnessLiveAnswer) -> Result<()>,
{
    let mut content = json!({});
    let mut remaining = fields.iter();
    let mut auto = AutoAnswers::new(auto_answer);
    loop {
        let (field, validation_error) = if let Some(field) = remaining.next() {
            (field, None)
        } else {
            let Err(error) = validator.validate(&content) else {
                let reply = DialogAnswer::Reply(json!({"action":"accept","content":content}));
                return auto.finish(&mut on_auto, reply);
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
            .map(|(label, _, recommended)| option_with_recommended(label, "", *recommended))
            .collect();
        let other_index = options.len();
        options.push(option("Other", "Write your own answer"));
        let mut question = HarnessUserQuestion {
            explain: Some({
                let mut id = crate::user_questions::ExplainIdentity::new(fields.len() > 1);
                id.secret = field.sensitive;
                id.decision = Some(field.prompt.to_owned());
                id
            }),
            kind: HarnessQuestionKind::AcpQuestion {
                other_index: Some(other_index),
                multi: false,
            },
            question: field.prompt.to_owned(),
            options,
            restored_indices: Vec::new(),
        };
        if let Some(error) = validation_error {
            if let Some(id) = &mut question.explain {
                id.retry = true;
            }
            question
                .question
                .push_str(&format!("\nForm validation failed: {error}"));
        }
        loop {
            let answer = auto
                .answer(&field.id, question.clone(), field.sensitive, &mut ask)
                .await?;
            if let Some((_, value, _)) = field.choices.get(answer.selected_index) {
                values.insert(field.id.clone(), value.clone());
                break;
            }
            if answer.selected_index != other_index {
                bail!("Unavailable ACP question selection");
            }
            let notes = answer.notes.as_deref().unwrap_or_default().trim();
            if notes.is_empty() {
                auto.forget(&field.id);
                if let Some(id) = &mut question.explain {
                    id.id = uuid::Uuid::new_v4();
                    id.retry = true;
                }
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
fn saved_protocol_form_answers_keep_accept_decline_cancel_and_single_index_decoding() {
    let schema =
        json!({"type":"object","properties":{"note":{"type":"string"}},"required":["note"]});
    assert_eq!(
        validate_form_answer(
            &schema,
            encode_dialog_selection(json!({"index":1,"notes":r#"{"note":"saved"}"#}))
        )
        .unwrap(),
        json!({"action":"accept","content":{"note":"saved"}})
    );
    for (index, action) in [(2, "decline"), (3, "cancel")] {
        assert_eq!(
            validate_form_answer(&schema, encode_dialog_selection(json!({"index":index}))).unwrap(),
            json!({"action":action})
        );
    }
    assert_eq!(
        validate_form_answer(&schema, json!({"action":"decline"})).unwrap(),
        json!({"action":"decline"})
    );
    assert_eq!(
        validate_form_answer(&schema, json!({"action":"cancel"})).unwrap(),
        json!({"action":"cancel"})
    );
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
    policy: EffectiveApproval,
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
    // Read-only edit denial precedes every Full Access branch, for every
    // ACP provider; persistent grants are stripped before this point.
    if read_only && matches!(tool["kind"].as_str(), Some("edit" | "delete" | "move")) {
        return Some(decline());
    }
    if provider == Provider::Claude {
        if tool["rawInput"].get("questions").is_some()
            || tool["name"] == "AskUserQuestion"
            || tool["title"] == "AskUserQuestion"
        {
            return None;
        }
        if policy.is_full_access() {
            return Some(select("allow_once").unwrap_or_else(decline));
        }
    }
    if provider == Provider::Copilot && read_only {
        return Some(decline());
    }
    if provider == Provider::OpenCode && read_only {
        if policy.is_full_access() {
            return Some(select("allow_once").unwrap_or_else(decline));
        }
        match tool["kind"].as_str() {
            Some("edit" | "delete" | "move") => return Some(decline()),
            Some("execute") => {
                return match opencode::read_only_shell_decision(tool, cwd) {
                    Some(false) => Some(decline()),
                    Some(true) if policy.is_local_auto() => {
                        Some(select("allow_once").unwrap_or_else(decline))
                    }
                    _ => None,
                };
            }
            _ if tool["name"] == "shell" => return Some(decline()),
            _ => {}
        }
    }
    if policy.is_full_access() {
        return Some(select("allow_once").unwrap_or_else(decline));
    }
    if policy.is_provider_auto() {
        // The provider reviews these; only its escalations reach here and
        // they open the one-time permission question.
        return None;
    }
    if auto_permission_decision(tool, cwd)? {
        select("allow_once")
    } else {
        Some(decline())
    }
}

// Auto and saved permission replay must inspect the same path spellings.
pub(crate) const FILE_PATH_KEYS: &[&str] = &[
    "Path",
    "TargetFile",
    "AbsolutePath",
    "path",
    "filePath",
    "file_path",
    "notebook_path",
];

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
fn extra_command_permissions(tool: &Value) -> bool {
    let raw = &tool["rawInput"];
    [
        "additionalPermissions",
        "networkApprovalContext",
        "permissions",
    ]
    .iter()
    .any(|key| !raw[key].is_null() || !tool[key].is_null())
        || [
            "cmd",
            "commandLine",
            "command_line",
            "exec",
            "program",
            "args",
        ]
        .iter()
        .any(|key| raw.get(key).is_some())
}

fn auto_permission_decision(tool: &Value, cwd: &Utf8Path) -> Option<bool> {
    let raw = &tool["rawInput"];
    let same_path = |a: &str, b: &str| same_path_in_cwd(cwd, a, b);
    match tool["kind"].as_str() {
        Some("execute") => {
            if extra_command_permissions(tool)
                || raw
                    .get("workdir")
                    .is_some_and(|dir| !dir.as_str().is_some_and(|s| same_path(s, ".")))
            {
                return None;
            }
            let command = action_input(raw, &["CommandLine", "command"], |a, b| a == b)?;
            let dir = if raw.get("Cwd").is_some() || raw.get("cwd").is_some() {
                action_input(raw, &["Cwd", "cwd"], same_path)?
            } else {
                "."
            };
            let decision = codex_approval_decision(
                EffectiveApproval::LocalAuto,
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
            let path = action_input(raw, FILE_PATH_KEYS, same_path)?;
            if tool["locations"].as_array().into_iter().flatten().any(|l| {
                l["path"]
                    .as_str()
                    .is_none_or(|loc| !same_path_in_cwd(cwd, loc, path))
            }) {
                return None;
            }
            codex_approval_decision(
                EffectiveApproval::LocalAuto,
                "item/fileChange/requestApproval",
                &json!({"path":path}),
                cwd,
            )
            .approved()
        }
        _ => None,
    }
}

struct FormFieldPresentation {
    choices: Vec<(String, Value, bool)>,
    custom: bool,
    string_custom: bool,
    multi: bool,
}

fn form_field_presentation(
    field: &Value,
    definition: &Value,
    form: &FormSchema,
) -> FormFieldPresentation {
    let is_array = definition["type"] == "array" || field["type"] == "array";
    let item_definition = is_array.then(|| {
        definition
            .get("items")
            .map(|items| form.definitions(items).last().unwrap_or(items))
            .unwrap_or(definition)
    });
    let source = item_definition.unwrap_or(definition);
    let choices = form_choices(source, form);
    let has_custom_alternative = source
        .get("oneOf")
        .or_else(|| source.get("anyOf"))
        .and_then(Value::as_array)
        .is_some_and(|alternatives| alternatives.len() > choices.len());
    let multi = is_array && !choices.is_empty();
    let custom = if multi {
        has_custom_alternative
    } else {
        choices.is_empty() || has_custom_alternative
    };
    // A custom value replaces an array property as a whole unless choices are
    // being collected for its items. Do not parse item-level strings as the
    // property value.
    let custom_value_schema = if multi { source } else { definition };
    let string_custom =
        custom && form_custom_accepts_string(field, definition, custom_value_schema, form);
    FormFieldPresentation {
        choices,
        custom,
        string_custom,
        multi,
    }
}

fn opencode_custom_companion<'a>(
    id: &str,
    properties: &'a serde_json::Map<String, Value>,
    form: &FormSchema,
) -> Option<&'a String> {
    let (companion_key, companion) = properties.get_key_value(&format!("{id}_custom"))?;
    if companion["type"] != "string" {
        return None;
    }
    let field = properties.get(id)?;
    let definition = form.definitions(field).last().unwrap_or(field);
    let is_array = definition["type"] == "array" || field["type"] == "array";
    let source = if is_array {
        definition
            .get("items")
            .map(|items| form.definitions(items).last().unwrap_or(items))
            .unwrap_or(definition)
    } else {
        definition
    };
    (!form_choices(source, form).is_empty()).then_some(companion_key)
}

fn form_custom_accepts_string(
    field: &Value,
    definition: &Value,
    source: &Value,
    form: &FormSchema,
) -> bool {
    for schema in [field, definition, source] {
        match schema.get("type") {
            Some(Value::String(kind)) if kind == "string" => return true,
            Some(Value::Array(kinds)) if kinds.iter().any(|kind| kind == "string") => {
                return true;
            }
            _ => {}
        }
    }
    let Some(alternatives) = source
        .get("oneOf")
        .or_else(|| source.get("anyOf"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    let mut found = false;
    for alternative in alternatives {
        if form_alternative_is_choice(alternative, form) {
            continue;
        }
        found = true;
        if !form_schema_accepts_string(alternative, form) {
            return false;
        }
    }
    found
}

fn form_alternative_is_choice(alternative: &Value, form: &FormSchema) -> bool {
    let hint = |key: &str| {
        form.definitions(alternative)
            .find_map(|value| value.get(key))
    };
    hint("title").and_then(Value::as_str).is_some() && hint("const").is_some()
}

fn form_schema_accepts_string(value: &Value, form: &FormSchema) -> bool {
    let resolved = form.definitions(value).last().unwrap_or(value);
    match resolved.get("type") {
        Some(Value::String(kind)) => kind == "string",
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "string"),
        None => {
            !resolved.is_object()
                || resolved.as_object().is_some_and(|object| {
                    !object.keys().any(|key| {
                        matches!(
                            key.as_str(),
                            "properties"
                                | "items"
                                | "enum"
                                | "const"
                                | "oneOf"
                                | "anyOf"
                                | "allOf"
                                | "not"
                                | "prefixItems"
                        )
                    })
                })
        }
        _ => false,
    }
}

fn parse_form_custom_value(text: &str, string_value: bool) -> Result<Value> {
    ensure!(!text.trim().is_empty(), "Enter a value");
    if string_value {
        Ok(json!(text))
    } else {
        Ok(serde_json::from_str(text)?)
    }
}

#[derive(Default)]
struct FormNavigation {
    targeted: bool,
    reviewing: bool,
}
impl FormNavigation {
    fn validate<'a>(
        &mut self,
        validator: &jsonschema::Validator,
        values: &Value,
        keys: impl Iterator<Item = &'a str> + Clone,
        sensitive: bool,
    ) -> std::result::Result<DialogAnswer, (usize, String)> {
        let Err(validation) = validator.validate(values) else {
            return Ok(DialogAnswer::Reply(
                json!({"action":"accept","content":values}),
            ));
        };
        let property = validation
            .instance_path
            .as_str()
            .strip_prefix('/')
            .and_then(|p| p.split('/').next())
            .or_else(|| {
                validation
                    .schema_path
                    .as_str()
                    .strip_prefix("/properties/")
                    .and_then(|p| p.split('/').next())
            });
        let field = property.and_then(|raw| {
            let name = raw.replace("~1", "/").replace("~0", "~");
            keys.clone().position(|key| key == name).or_else(|| {
                name.strip_suffix("_custom")
                    .and_then(|parent| keys.clone().position(|key| key == parent))
            })
        });
        self.targeted = field.is_some();
        self.reviewing = field.is_none();
        let message = if sensitive {
            "Form validation failed. Check your answers.".to_owned()
        } else {
            format!("Form validation failed: {validation}")
        };
        Err((field.unwrap_or_default(), message))
    }
    fn add_keep(&self, options: &mut Vec<UserQuestionOption>) -> Option<usize> {
        self.reviewing.then(|| {
            let index = options.len();
            options.push(option("Keep current answer", "Review next field"));
            index
        })
    }
    fn keep(&self, index: Option<usize>, answer: &HarnessLiveAnswer) -> bool {
        self.reviewing
            && crate::user_questions::keeps_answer(
                index,
                answer.selected_index,
                &answer.selected_indices,
                answer.notes.as_deref(),
            )
    }
    fn next(&mut self, index: usize, count: usize) -> usize {
        if std::mem::take(&mut self.targeted) {
            count
        } else {
            index + 1
        }
    }
}

fn form_choice_recommended(alternative: &Value, form: &FormSchema) -> bool {
    ["recommended", "isRecommended", "is_recommended"]
        .iter()
        .any(|key| {
            form.definitions(alternative)
                .any(|definition| definition.get(*key).and_then(Value::as_bool) == Some(true))
        })
}

fn form_choices(field: &Value, form: &FormSchema) -> Vec<(String, Value, bool)> {
    if let Some(options) = field["oneOf"]
        .as_array()
        .or_else(|| field["anyOf"].as_array())
    {
        return options
            .iter()
            .filter_map(|alternative| {
                let hint = |key: &str| form.definitions(alternative).find_map(|v| v.get(key));
                Some((
                    hint("title")?.as_str()?.into(),
                    hint("const")?.clone(),
                    form_choice_recommended(alternative, form),
                ))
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
                    false,
                )
            })
            .collect();
    }
    if field["type"] == "boolean" {
        return vec![
            ("Yes".into(), Value::Bool(true), false),
            ("No".into(), Value::Bool(false), false),
        ];
    }
    Vec::new()
}
