use super::*;

impl AcpDialog {
    pub(crate) fn bind_form(
        &mut self,
        session_file: Option<&Utf8Path>,
        cwd: &Utf8Path,
        id: &str,
        generation: Option<u64>,
    ) -> Result<()> {
        if self.question.kind != HarnessQuestionKind::AcpForm {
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
                crate::trust_store::sha256_hex(&serde_json::to_vec(&identity)?)
            )));
        }
        Ok(())
    }
}

pub(super) struct Field {
    key: String,
    title: String,
    choices: Vec<(String, Value)>,
    multi: bool,
    custom: bool,
    required: bool,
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
            || choices.iter().any(|(_, v)| !v.is_string())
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
        let title = field["title"].as_str().unwrap_or(key);
        let required = schema["required"]
            .as_array()
            .is_some_and(|a| a.iter().any(|id| id == key));
        fields.push(Field {
            key: key.clone(),
            title: format!(
                "{title}{}\n{}",
                if required { " (required)" } else { "" },
                field["description"].as_str().unwrap_or("")
            ),
            choices,
            multi,
            custom,
            required,
        });
    }
    (!fields.is_empty()).then_some(fields)
}
pub(super) async fn interact<F, Fut>(
    dialog: &AcpDialog,
    form: &FormSchema,
    fields: Vec<Field>,
    mut ask: F,
) -> Result<DialogAnswer>
where
    F: FnMut(HarnessUserQuestion) -> Fut,
    Fut: Future<Output = Result<HarnessLiveAnswer>>,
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
    let message = dialog.params["message"].as_str().unwrap_or("OpenCode");
    let sensitive = [
        "password",
        "secret",
        "token",
        "credential",
        "api key",
        "private key",
    ]
    .iter()
    .any(|key| {
        format!("{message} {}", dialog.params["requestedSchema"])
            .to_lowercase()
            .contains(key)
    });
    loop {
        if index == fields.len() {
            if fields.len() > 1 {
                let mut options = vec![option("Submit answers", "")];
                options.extend(
                    fields
                        .iter()
                        .map(|f| option(&format!("Edit {}", f.key), "")),
                );
                options.push(option("Cancel form", ""));
                let a = ask(HarnessUserQuestion {
                    question: format!(
                        "Review answers\n{}",
                        if sensitive {
                            "Sensitive answers hidden".into()
                        } else {
                            crate::log_redaction::redact_secrets(&values.to_string())
                        }
                    ),
                    explain: None,
                    kind: HarnessQuestionKind::AcpForm,
                    options,
                })
                .await?;
                if a.selected_index > fields.len() {
                    return Ok(DialogAnswer::Reply(json!({"action":"cancel"})));
                }
                if a.selected_index > 0 {
                    index = a.selected_index - 1;
                    continue;
                }
            }
            if form.validator.is_valid(&values) {
                return Ok(DialogAnswer::Reply(
                    json!({"action":"accept","content":values}),
                ));
            }
            error = "Check the form constraints and edit your answers.".into();
            index = 0;
        }
        let f = &fields[index];
        let custom = format!("{}_custom", f.key);
        let mut selected = values[&f.key].as_array().cloned().unwrap_or_default();
        let mut typed = values[&custom].as_str().unwrap_or_default().to_owned();
        let mut candidate = values.clone();
        let obj = candidate.as_object_mut().unwrap();
        obj.remove(&f.key);
        obj.remove(&custom);
        loop {
            let mut options = f
                .choices
                .iter()
                .map(|(name, v)| {
                    let checked = selected.contains(v) || values[&f.key] == *v;
                    option(
                        &format!(
                            "{}{}",
                            if f.multi {
                                if checked { "[x] " } else { "[ ] " }
                            } else if checked {
                                "✓ "
                            } else {
                                ""
                            },
                            name
                        ),
                        "",
                    )
                })
                .collect::<Vec<_>>();
            let done = options.len();
            if f.multi {
                options.push(option("Confirm selection", ""))
            }
            let skip = options.len();
            if !f.required {
                options.push(option("Skip", ""))
            }
            let cancel = options.len();
            options.push(option("Cancel form", ""));
            let other_index = options.len();
            if f.custom {
                options.push(option("Other", "Write a custom answer"))
            }
            let draft = if typed.is_empty() || sensitive {
                String::new()
            } else {
                format!(
                    "\nCustom answer · {}",
                    crate::log_redaction::redact_secrets(&typed)
                )
            };
            let answer = ask(HarnessUserQuestion {
                question: format!(
                    "{message}\n{} / {} · {}{draft}\n{error}",
                    index + 1,
                    fields.len(),
                    f.title
                ),
                options,
                explain: (!sensitive)
                    .then(|| crate::user_questions::ExplainIdentity::new(fields.len() > 1)),
                kind: HarnessQuestionKind::AcpQuestion { other_index },
            })
            .await?;
            let n = answer.selected_index;
            if n == cancel {
                return Ok(DialogAnswer::Reply(json!({"action":"cancel"})));
            }
            if !f.required && n == skip {
                break;
            }
            if let Some((_, v)) = f.choices.get(n) {
                if f.multi {
                    if let Some(i) = selected.iter().position(|x| x == v) {
                        selected.remove(i);
                    } else {
                        selected.push(v.clone());
                    }
                    continue;
                }
                candidate[&f.key] = v.clone();
                break;
            }
            if f.custom && n == other_index {
                typed = answer.notes.unwrap_or_default().trim().to_owned();
                if typed.is_empty() {
                    continue;
                }
                if f.multi {
                    continue;
                }
                if f.required {
                    candidate[&f.key] = f.choices[0].1.clone();
                }
                candidate[&custom] = json!(typed);
                break;
            }
            ensure!(f.multi && n == done, "Invalid OpenCode choice");
            candidate[&f.key] = json!(selected);
            if !typed.is_empty() {
                candidate[&custom] = json!(typed);
            }
            break;
        }
        if form
            .validator
            .iter_errors(&candidate)
            .any(|e| e.schema_path.as_str().starts_with("/properties/"))
        {
            error = "Choose a value allowed by this field.".into();
            continue;
        }
        values = candidate;
        error.clear();
        let serialized = values.to_string();
        if !sensitive
            && let Some(path) = &dialog.draft
            && crate::log_redaction::redact_secrets(&serialized) == serialized
        {
            write_json(path, &values)?;
        }
        index += 1;
    }
}
