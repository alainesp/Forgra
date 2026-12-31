use super::*;

pub(super) fn read_only_shell_decision(tool: &Value, cwd: &Utf8Path) -> Option<bool> {
    let raw = &tool["rawInput"];
    let Some(command) = action_input(raw, &["command", "CommandLine"], |a, b| a == b) else {
        return Some(false);
    };
    if tool.get("name").is_some_and(|name| name != "shell")
        || ["cwd", "Cwd", "workdir"].iter().any(|key| {
            raw.get(key).is_some_and(|dir| {
                !dir.as_str()
                    .is_some_and(|dir| same_path_in_cwd(cwd, dir, "."))
            })
        })
    {
        return Some(false);
    }

    if extra_command_permissions(tool) {
        return None;
    }
    // The shared Auto policy requires explicit paths for patches. OpenCode's
    // read-only agent can already read the worktree and needs the whole diff.
    let mut words = command.strip_suffix(" -- .").unwrap_or(command).split(' ');
    if words.next() == Some("git")
        && words.next() == Some("diff")
        && words.all(|word| {
            matches!(
                word,
                "HEAD"
                    | "--cached"
                    | "--staged"
                    | "--stat"
                    | "--name-only"
                    | "--name-status"
                    | "--no-color"
                    | "--patch"
                    | "-p"
            )
        })
    {
        return Some(true);
    }
    // The shared classifier compares executable basenames. Don't automatically
    // run a workspace-supplied executable just because its name matches.
    let decision = auto_permission_decision(tool, cwd);
    if decision == Some(true)
        && !command
            .split_whitespace()
            .next()?
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return None;
    }
    decision
}

impl AcpDialog {
    pub(crate) fn bind_form(
        &mut self,
        session_file: Option<&Utf8Path>,
        cwd: &Utf8Path,
        id: &str,
        generation: Option<u64>,
    ) -> Result<()> {
        if !self.question.kind.is_acp() || self.question.kind == HarnessQuestionKind::AcpPermission
        {
            return Ok(());
        }
        if let Some(path) = session_file {
            let identity = json!([
                "opencode",
                path,
                cwd,
                id,
                generation,
                self.params["message"],
                self.params["requestedSchema"]
            ]);
            self.draft = Some(path.with_file_name(format!(
                "form-{}.json",
                crate::hashing::sha256_hex(&serde_json::to_vec(&identity)?)
            )));
        }
        Ok(())
    }
}

pub(super) struct Field {
    key: String,
    header: Option<String>,
    description: Option<String>,
    choices: Vec<(String, Value, bool)>,
    multi: bool,
    custom: bool,
    required: bool,
}

pub(super) fn normalize_title(value: &str) -> Option<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}

pub(super) fn compose_question(
    field_title: Option<&str>,
    description: Option<&str>,
    key: &str,
    message: &str,
    progress: Option<(usize, usize)>,
    extra_lines: impl IntoIterator<Item = String>,
) -> String {
    let field_title = field_title.and_then(normalize_title);
    let message_title = normalize_title(message);
    let title = field_title
        .clone()
        .or_else(|| message_title.clone())
        .or_else(|| normalize_title(key))
        .unwrap_or_default();
    let mut body = Vec::new();
    if let Some((index, total)) = progress
        && total > 1
    {
        body.push(format!("Question {index} of {total}"));
    }
    let description = description.map(str::trim).filter(|text| !text.is_empty());
    if let Some(description) = description {
        if description != title {
            body.push(description.to_owned());
        }
    } else if field_title.is_some() {
        let message_body = message.trim();
        if !message_body.is_empty()
            && normalize_title(message_body).as_deref() != Some(title.as_str())
        {
            body.push(message_body.to_owned());
        }
    }
    for line in extra_lines {
        let line = line.trim_end();
        if !line.trim().is_empty() {
            body.push(line.to_owned());
        }
    }
    if body.is_empty() {
        title
    } else {
        format!("{title}\n{}", body.join("\n"))
    }
}
pub(super) fn fields(schema: &Value, form: &FormSchema) -> Option<Vec<Field>> {
    let props = schema["properties"].as_object()?;
    if props.is_empty() || schema["type"] != "object" || sensitive_schema(schema, form) {
        return None;
    }
    let mut fields = vec![];
    for (key, field) in props {
        if crate::log_redaction::is_secret_key_name(key) {
            return None;
        }
        if let Some(parent) = key.strip_suffix("_custom") {
            if !props.contains_key(parent) || field["type"] != "string" {
                return None;
            }
            continue;
        }
        let multi = field["type"] == "array";
        let options = if multi { &field["items"] } else { field };
        let choices = form_choices(options, form);
        if choices.is_empty()
            || choices.iter().any(|(_, v, _)| !v.is_string())
            || options
                .get("enum")
                .or_else(|| options.get("oneOf"))?
                .as_array()?
                .len()
                != choices.len()
        {
            return None;
        }
        let custom = props.contains_key(&format!("{key}_custom"));
        let required = schema["required"]
            .as_array()
            .is_some_and(|a| a.iter().any(|id| id == key));
        fields.push(Field {
            key: key.clone(),
            header: field["title"].as_str().map(str::to_owned),
            description: field["description"].as_str().map(str::to_owned),
            choices,
            multi,
            custom,
            required,
        });
    }
    (!fields.is_empty()).then_some(fields)
}
pub(super) fn sensitive(params: &Value) -> bool {
    let message = params["message"].as_str().unwrap_or_default();
    let text = format!("{message} {}", params["requestedSchema"]).to_lowercase();
    [
        "password",
        "secret",
        "token",
        "credential",
        "api key",
        "private key",
    ]
    .iter()
    .any(|key| text.contains(key))
}

pub(super) async fn interact<F, Fut, A>(
    dialog: &AcpDialog,
    form: &FormSchema,
    fields: Vec<Field>,
    auto_answer: bool,
    mut ask: F,
    mut on_auto: A,
) -> Result<DialogAnswer>
where
    F: FnMut(HarnessUserQuestion) -> Fut,
    Fut: Future<Output = Result<HarnessLiveAnswer>>,
    A: FnMut(HarnessUserQuestion, HarnessLiveAnswer) -> Result<()>,
{
    let mut values = if let Some(path) = &dialog.draft
        && path.try_exists()?
    {
        read_json::<Value>(path)?
    } else {
        json!({})
    };
    ensure!(values.is_object(), "Invalid OpenCode form draft");
    let mut index = 0;
    let mut error = String::new();
    let mut navigation = super::FormNavigation::default();
    let message = dialog.params["message"].as_str().unwrap_or_default();
    let sensitive = sensitive(&dialog.params);
    let mut auto = AutoAnswers::new(auto_answer);
    loop {
        if index == fields.len() {
            match navigation.validate(
                &form.validator,
                &values,
                fields.iter().map(|f| f.key.as_str()),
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
        let f = &fields[index];
        let custom = format!("{}_custom", f.key);
        let restored_indices: Vec<usize> = match values.get(&f.key) {
            Some(Value::Array(selected)) if f.multi => f
                .choices
                .iter()
                .enumerate()
                .filter_map(|(index, (_, value, _))| selected.contains(value).then_some(index))
                .collect(),
            Some(value) if !f.multi => f
                .choices
                .iter()
                .position(|(_, choice, _)| value == choice)
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        let mut typed = values[&custom].as_str().unwrap_or_default().to_owned();
        let mut candidate = values.clone();
        let obj = candidate.as_object_mut().unwrap();
        obj.remove(&f.key);
        obj.remove(&custom);
        let next_values;
        let mut retry = !error.is_empty() && navigation.targeted;
        loop {
            let mut options = f
                .choices
                .iter()
                .map(|(name, _, recommended)| option_with_recommended(name, "", *recommended))
                .collect::<Vec<_>>();
            let other_index = if f.custom {
                let index = options.len();
                options.push(option("Other", "Write a custom answer"));
                Some(index)
            } else {
                None
            };
            let keep = navigation.add_keep(&mut options);
            let mut extra = Vec::new();
            if !typed.is_empty() && !sensitive {
                extra.push(format!(
                    "Custom answer · {}",
                    crate::log_redaction::redact_secrets(&typed)
                ));
            }
            if !error.is_empty() {
                extra.push(error.clone());
            }
            let question = HarnessUserQuestion {
                question: compose_question(
                    f.header.as_deref(),
                    f.description.as_deref(),
                    &f.key,
                    message,
                    (fields.len() > 1).then_some((index + 1, fields.len())),
                    extra,
                ),
                options,
                explain: Some({
                    let mut id = crate::user_questions::ExplainIdentity::new(fields.len() > 1);
                    id.secret = sensitive;
                    id.keep_index = keep;
                    id.retry = retry;
                    id.decision = Some(
                        f.description
                            .as_ref()
                            .or(f.header.as_ref())
                            .unwrap_or(&f.key)
                            .clone(),
                    );
                    id
                }),
                kind: HarnessQuestionKind::AcpOpenCodeQuestion {
                    other_index,
                    multi: f.multi,
                },
                restored_indices: restored_indices.clone(),
            };
            let answer = auto.answer(&f.key, question, sensitive, &mut ask).await?;
            retry = true;
            if navigation.keep(keep, &answer) {
                next_values = values.clone();
                break;
            }
            let mut next = candidate.clone();
            if f.multi {
                let notes = answer
                    .notes
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let mut indices = answer.selected_indices.clone();
                if indices.is_empty() && notes.is_empty() {
                    auto.forget(&f.key);
                    error = "Choose a value allowed by this field.".into();
                    continue;
                }
                if !notes.is_empty() && !f.custom {
                    auto.forget(&f.key);
                    error = "Choose a value allowed by this field.".into();
                    continue;
                }
                let mut selected = Vec::with_capacity(indices.len());
                for index in indices.drain(..) {
                    let Some((_, value, _)) = f.choices.get(index) else {
                        bail!("Invalid OpenCode choice");
                    };
                    selected.push(value.clone());
                }
                next[&f.key] = json!(selected);
                typed = notes;
                if !typed.is_empty() {
                    next[&custom] = json!(typed);
                }
            } else {
                let n = answer.selected_index;
                if let Some((_, value, _)) = f.choices.get(n) {
                    next[&f.key] = value.clone();
                } else if f.custom && Some(n) == other_index {
                    typed = answer
                        .notes
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    if typed.is_empty() {
                        auto.forget(&f.key);
                        continue;
                    }
                    if f.required {
                        next[&f.key] = f.choices[0].1.clone();
                    }
                    next[&custom] = json!(typed);
                } else {
                    bail!("Invalid OpenCode choice");
                }
            }
            if form
                .validator
                .iter_errors(&next)
                .any(|e| e.schema_path.as_str().starts_with("/properties/"))
            {
                auto.forget(&f.key);
                error = "Choose a value allowed by this field.".into();
                continue;
            }
            next_values = next;
            break;
        }
        values = next_values;
        error.clear();
        let serialized = values.to_string();
        if !sensitive
            && let Some(path) = &dialog.draft
            && crate::log_redaction::redact_secrets(&serialized) == serialized
        {
            write_json(path, &values)?;
        }
        index = navigation.next(index, fields.len());
    }
}
