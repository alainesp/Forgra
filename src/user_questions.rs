use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::artifacts::{
    ArtifactStore, StepStatus, StepTaskMetadata, TaskMetadata, TaskStatus, read_json,
};
use crate::harness_adapters::{HarnessQuestionKind, HarnessUserQuestion};
use crate::workflows::types::{Step, UserQuestionOption, UserQuestionPresentation};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ExplainIdentity {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<TranscriptField>,
    pub secret: bool,
    pub batch: bool,
    pub origin: Option<(camino::Utf8PathBuf, crate::harness_adapters::HarnessOptions)>,
}

impl ExplainIdentity {
    pub fn new(batch: bool) -> Box<Self> {
        Box::new(Self {
            id: Uuid::new_v4(),
            decision: None,
            retry: false,
            keep_index: None,
            fields: Vec::new(),
            secret: false,
            batch,
            origin: None,
        })
    }

    pub fn codex(question: &Value, batch: bool) -> Box<Self> {
        let mut identity = Self::new(batch);
        identity.decision = question["question"]
            .as_str()
            .or_else(|| question["title"].as_str())
            .map(str::to_owned);
        identity.secret = [
            "isSecret",
            "is_secret",
            "secret",
            "sensitive",
            "isSensitive",
        ]
        .iter()
        .any(|key| {
            question
                .get(key)
                .is_some_and(|flag| flag.as_bool() != Some(false))
        });
        identity
    }

    pub fn workflow(
        mut self: Box<Self>,
        request: &crate::harness_adapters::HarnessRequest,
    ) -> Box<Self> {
        let mut options = request.options.clone();
        if request.harness == crate::workflows::types::HarnessKind::Codex {
            options.effort = Some(
                options
                    .codex_effort_for_role(request.harness_role)
                    .to_owned(),
            );
        }
        self.origin = Some((request.cwd.clone(), options));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TranscriptField {
    pub id: Uuid,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion: Option<String>,
    pub prompt: String,
    pub choices: Vec<(String, Value)>,
}

pub(crate) fn keeps_answer(
    keep_index: Option<usize>,
    selected: usize,
    indices: &[usize],
    notes: Option<&str>,
) -> bool {
    // Restored checkboxes can still be selected alongside Keep.
    keep_index.is_some_and(|keep| {
        indices.contains(&keep)
            || (indices.is_empty() && selected == keep && notes.is_none_or(str::is_empty))
    })
}

impl ExplainIdentity {
    pub fn submission(
        &self,
        prompt: &str,
        text: &str,
        selected: usize,
        indices: &[usize],
        notes: Option<&str>,
    ) -> crate::artifacts::TranscriptEvent {
        if keeps_answer(self.keep_index, selected, indices, notes) {
            // Resolve the review prompt without duplicating the original answer.
            return crate::artifacts::TranscriptEvent::tool_call(EXCHANGE, None, Value::Null, "")
                .with_item_id(Some(self.id.to_string()))
                .with_status(Some("resolved".into()));
        }
        exchange(self, prompt, Some(text), false)
    }

    pub fn rejected_form_events(
        &self,
        prompt: &str,
        submitted: &Value,
    ) -> Vec<crate::artifacts::TranscriptEvent> {
        let selection = crate::acp::dialog_selection(submitted);
        let notes = selection.and_then(|s| s["notes"].as_str());
        let parsed = notes.and_then(|s| serde_json::from_str::<Value>(s).ok());
        let content = parsed.as_ref().unwrap_or(submitted);
        let mut events = Vec::new();
        if content.is_object() {
            let reply = json!({"content":content});
            for event in self.form_events(Some(&reply)) {
                if event.status() == Some("answered") {
                    // The original pending field remains answerable.
                    events.push(event.with_item_id(Some(Uuid::new_v4().to_string())));
                }
            }
        }
        if events.is_empty() {
            let mut attempt = Self::new(false);
            attempt.secret = self.secret || (selection.is_some() && notes.is_none());
            let text = notes
                .or_else(|| submitted.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| submitted.to_string());
            events.push(exchange(&attempt, prompt, Some(&text), false));
        }
        events.push(
            crate::artifacts::TranscriptEvent::tool_call(
                EXCHANGE,
                None,
                Value::Null,
                "*Validation failed*\n",
            )
            .with_status(Some("resolved".into())),
        );
        events
    }

    // Queued ACP clients submit a single object for the entire schema.
    pub fn form_events(&self, answer: Option<&Value>) -> Vec<crate::artifacts::TranscriptEvent> {
        self.fields
            .iter()
            .map(|field| {
                let mut id = ExplainIdentity::new(false);
                id.id = field.id;
                id.secret = self.secret;
                let value = answer.and_then(|a| a["content"].get(&field.key));
                let label = |v: &Value| {
                    field
                        .choices
                        .iter()
                        .find(|(_, value)| value == v)
                        .map(|(name, _)| sanitized_user_question_option_label(name))
                        .unwrap_or_else(|| {
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        })
                };
                let custom = field
                    .companion
                    .as_ref()
                    .and_then(|key| answer?["content"].get(key)?.as_str())
                    .filter(|text| !text.is_empty());
                // Required single-select fields carry a placeholder alongside custom text.
                let text = match (value, custom) {
                    (Some(Value::Array(items)), notes) => {
                        let mut labels = items.iter().map(label).collect::<Vec<_>>().join(", ");
                        if let Some(notes) = notes {
                            if !labels.is_empty() {
                                labels.push('\n');
                            }
                            labels.push_str(notes);
                        }
                        Some(labels)
                    }
                    (_, Some(notes)) => Some(notes.to_owned()),
                    (value, None) => value.map(label),
                };
                exchange(&id, &field.prompt, text.as_deref(), answer.is_some())
            })
            .collect()
    }
}

pub(crate) const EXCHANGE: &str = "forgra/question";

pub(crate) fn exchange(
    identity: &ExplainIdentity,
    prompt: &str,
    answer: Option<&str>,
    ended: bool,
) -> crate::artifacts::TranscriptEvent {
    exchange_with_auto(identity, prompt, answer, ended, false)
}

pub(crate) fn exchange_auto(
    identity: &ExplainIdentity,
    prompt: &str,
    answer: &str,
) -> crate::artifacts::TranscriptEvent {
    exchange_with_auto(identity, prompt, Some(answer), false, true)
}

fn exchange_with_auto(
    identity: &ExplainIdentity,
    prompt: &str,
    answer: Option<&str>,
    ended: bool,
    auto: bool,
) -> crate::artifacts::TranscriptEvent {
    use crate::log_redaction::redact_transcript_text;
    let question = redact_transcript_text(identity.decision.as_deref().unwrap_or_else(|| {
        crate::acp::strip_question_request_token(prompt)
            .split("\nForm validation failed")
            .next()
            .unwrap_or_default()
            .split("\nSupply the form as JSON in the answer notes.")
            .next()
            .unwrap_or_default()
    }));
    let answer = answer.map(|a| {
        if identity.secret {
            "[REDACTED]".into()
        } else {
            redact_transcript_text(a)
        }
    });
    let quote = |text: &str| {
        let mut quoted = String::new();
        let mut lines = text.split('\n').peekable();
        while let Some(line) = lines.next() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            quoted.push_str(line);
            if let Some(next) = lines.peek() {
                if !line.is_empty() && !next.is_empty() {
                    quoted.push_str("  ");
                }
                quoted.push_str("\n>");
                if !next.is_empty() {
                    quoted.push(' ');
                }
            }
        }
        quoted
    };
    let (state, body) = match &answer {
        Some(a) => (
            "answered",
            format!(
                "> **Model** {}\n>\n> **{}** {}\n",
                quote(&question),
                if auto { "Auto (recommended)" } else { "You" },
                quote(a)
            ),
        ),
        None if ended => (
            "unanswered",
            format!(
                "> **Model** {}\n>\n> *No answer recorded*\n",
                quote(&question)
            ),
        ),
        None if identity.retry => ("pending", "*Validation failed*\n".into()),
        None => ("pending", String::new()),
    };
    let args = if auto {
        json!({"question":question,"answer":answer,"retry":identity.retry,"auto":true})
    } else {
        json!({"question":question,"answer":answer,"retry":identity.retry})
    };
    crate::artifacts::TranscriptEvent::tool_call(EXCHANGE, None, args, body)
        .with_item_id(Some(identity.id.to_string()))
        .with_status(Some(state.into()))
}

pub(crate) fn auto_answer_text(
    question: &HarnessUserQuestion,
    answer: &crate::harness_adapters::HarnessLiveAnswer,
) -> String {
    let indices = if answer.selected_indices.is_empty() {
        vec![answer.selected_index]
    } else {
        answer.selected_indices.clone()
    };
    display_answer(
        question.kind,
        &question.options,
        &indices,
        answer.notes.as_deref(),
        answer.answer["answer"].as_str().unwrap_or_default(),
    )
}

/// Completed `Auto (recommended)` exchange plus its display text. Muse
/// identities are always marked secret for manual answers, but only
/// non-sensitive Muse questions are auto-answered, so their redacted labels
/// stay readable.
pub(crate) fn auto_answer_exchange(
    question: &HarnessUserQuestion,
    answer: &crate::harness_adapters::HarnessLiveAnswer,
) -> (crate::artifacts::TranscriptEvent, String) {
    let text = auto_answer_text(question, answer);
    let mut identity = question
        .explain
        .as_deref()
        .cloned()
        .unwrap_or_else(|| *ExplainIdentity::new(false));
    if question.kind.is_muse() {
        identity.secret = false;
    }
    (exchange_auto(&identity, &question.question, &text), text)
}

pub(crate) fn display_answer(
    kind: HarnessQuestionKind,
    options: &[UserQuestionOption],
    indices: &[usize],
    notes: Option<&str>,
    fallback: &str,
) -> String {
    let mut labels = indices
        .iter()
        .filter(|&&i| Some(i) != kind.other_option_index())
        .filter_map(|&i| options.get(i))
        .filter(|o| o.description != USER_QUESTION_NOTES_DESCRIPTION)
        .map(|o| sanitized_user_question_option_label(&o.label))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(notes) = notes.filter(|s| !s.is_empty()) {
        if !labels.is_empty() {
            labels.push('\n');
        }
        labels.push_str(notes);
    }
    if labels.is_empty() {
        fallback.into()
    } else {
        labels
    }
}

pub(crate) const NONE_OF_THE_ABOVE_LABEL: &str = "None of the above";
pub(crate) const USER_QUESTION_NOTES_DESCRIPTION: &str =
    "Provide the answer in notes or type it in the CLI.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueuedUserQuestion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    pub(crate) task_id: Uuid,
    pub(crate) step_id: String,
    pub(crate) question: String,
    pub(crate) presentation: UserQuestionPresentation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) question_kind: Option<HarnessQuestionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolver_invocation: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) options: Vec<UserQuestionOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) restored_indices: Vec<usize>,
    #[serde(default, skip_serializing_if = "std::collections::VecDeque::is_empty")]
    pub(crate) remaining: std::collections::VecDeque<HarnessUserQuestion>,
    pub(crate) output_schema: Value,
}

pub(crate) fn read_queued_user_question(
    store: &ArtifactStore,
    step_id: &str,
) -> Result<QueuedUserQuestion> {
    let metadata = store.read_metadata()?;
    let path = metadata
        .step(step_id)
        .and_then(|step| step.pending_question.as_deref())
        .map(|path| store.root().join(path))
        .ok_or_else(|| anyhow::anyhow!("step '{step_id}' has no pending question"))?;
    read_json(&path).with_context(|| format!("reading queued question {}", path.as_str()))
}

pub(crate) fn reconcile_queued_user_question(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
) -> Result<Option<String>> {
    reconcile_question_for_step(store, metadata, None)
}

pub(crate) fn reconcile_question_for_step(
    store: &ArtifactStore,
    metadata: &mut TaskMetadata,
    expected_step: Option<&str>,
) -> Result<Option<String>> {
    if !task_status_allows_question_reconciliation(metadata.status) {
        return Ok(None);
    }
    let Some(graph) = metadata.runtime_graph() else {
        return Ok(None);
    };

    for step_id in graph.topological_order() {
        let Some(step) = graph.step(&step_id) else {
            continue;
        };
        if metadata.step(&step_id).is_none() {
            continue;
        }
        let Some(question_path) = metadata
            .step(&step_id)
            .and_then(|step| step.pending_question.as_deref())
        else {
            continue;
        };
        if !store.root().join(question_path).exists() {
            continue;
        }
        let Ok(question) = read_queued_user_question(store, &step_id) else {
            continue;
        };
        if question.task_id != metadata.id || question.step_id != step_id {
            continue;
        }
        let Some(step_meta) = metadata.step(&step_id) else {
            continue;
        };
        if !step_status_allows_question_reconciliation(
            store,
            step,
            step_meta,
            &question.presentation,
        ) {
            continue;
        }

        if let Some(expected) = expected_step {
            anyhow::ensure!(
                expected == step_id,
                "pending question is for step '{step_id}', not '{expected}'"
            );
        }
        if step_meta.status != StepStatus::WaitingForUser {
            metadata.update_step(&step_id, |step_meta| {
                step_meta.status = StepStatus::WaitingForUser;
                step_meta.error = None;
            })?;
        }
        store.set_task_status(metadata, TaskStatus::WaitingForUser)?;
        return Ok(Some(step_id));
    }

    Ok(None)
}

fn task_status_allows_question_reconciliation(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Queued
            | TaskStatus::Running
            | TaskStatus::WaitingForDependencies
            | TaskStatus::WaitingForUser
            | TaskStatus::Stopped
    )
}

fn step_status_allows_question_reconciliation(
    store: &ArtifactStore,
    step: &Step,
    step_meta: &StepTaskMetadata,
    presentation: &UserQuestionPresentation,
) -> bool {
    match step_meta.status {
        StepStatus::Pending | StepStatus::Running | StepStatus::WaitingForUser => true,
        StepStatus::Completed => {
            presentation_allows_completed_step_recovery(presentation)
                && completed_step_has_artifact(store, step, step_meta)
        }
        StepStatus::Blocked | StepStatus::Failed | StepStatus::Skipped => false,
    }
}

fn completed_step_has_artifact(
    store: &ArtifactStore,
    step: &Step,
    step_meta: &StepTaskMetadata,
) -> bool {
    step_meta
        .artifact
        .as_deref()
        .map(|artifact| store.root().join(artifact).is_file())
        .unwrap_or_else(|| {
            store
                .artifact_path_with_format(&step.id, step.artifact_format)
                .is_file()
        })
}

fn presentation_allows_completed_step_recovery(presentation: &UserQuestionPresentation) -> bool {
    matches!(
        presentation,
        UserQuestionPresentation::Checkpoint { .. }
            | UserQuestionPresentation::PlanApproval { .. }
            | UserQuestionPresentation::ReviewApproval { .. }
            | UserQuestionPresentation::ConflictScopeApproval { .. }
            | UserQuestionPresentation::GitConflictResolution { .. }
    )
}

pub(crate) fn sanitized_user_question_option_label(label: &str) -> String {
    let label = strip_user_question_footer_text(label, true);
    strip_user_question_recommended_marker(&label).0
}

pub(crate) fn sanitized_user_question_option_description(description: &str) -> String {
    strip_user_question_footer_text(description, false)
}

pub(crate) fn user_question_label_has_recommended_marker(label: &str) -> bool {
    let label = strip_user_question_footer_text(label, true);
    strip_user_question_recommended_marker(&label).1
}

pub(crate) fn user_question_option_is_recommended(option: &UserQuestionOption) -> bool {
    option.recommended || user_question_label_has_recommended_marker(&option.label)
}

pub(crate) fn is_none_of_the_above_option(option: &UserQuestionOption) -> bool {
    sanitized_user_question_option_label(&option.label) == NONE_OF_THE_ABOVE_LABEL
}

pub(crate) fn user_question_answer_payload(
    index: usize,
    option: &UserQuestionOption,
    notes: Option<&str>,
) -> Value {
    let mut value = serde_json::Map::new();
    value.insert("index".to_owned(), json!(index + 1));
    value.insert(
        "answer".to_owned(),
        json!(sanitized_user_question_option_label(&option.label)),
    );
    value.insert(
        "description".to_owned(),
        json!(sanitized_user_question_option_description(
            &option.description
        )),
    );
    if let Some(notes) = notes.map(str::trim).filter(|notes| !notes.is_empty()) {
        value.insert("notes".to_owned(), json!(notes));
    }
    Value::Object(value)
}

fn strip_user_question_recommended_marker(text: &str) -> (String, bool) {
    const MARKER: &str = "(recommended)";

    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(MARKER) {
        let suffix_start = trimmed.len().saturating_sub(MARKER.len());
        let before = &trimmed[..suffix_start];
        if before.is_empty() || before.chars().next_back().is_some_and(char::is_whitespace) {
            return (before.trim_end().to_owned(), true);
        }
    }
    if lower.starts_with(MARKER) {
        let rest = &trimmed[MARKER.len()..];
        if rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace) {
            return (rest.trim_start().to_owned(), true);
        }
    }
    (trimmed.to_owned(), false)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AutoAnswerSelection {
    pub selected_index: usize,
    pub selected_indices: Vec<usize>,
    pub payload: Value,
}

impl AutoAnswerSelection {
    pub(crate) fn to_live_answer(
        &self,
        acp_token: Option<&str>,
    ) -> crate::harness_adapters::HarnessLiveAnswer {
        let mut answer = self.payload.clone();
        if let Some(token) = acp_token
            && let Some(object) = answer.as_object_mut()
        {
            object.insert("acpRequest".to_owned(), json!(token));
        }
        crate::harness_adapters::HarnessLiveAnswer {
            selected_index: self.selected_index,
            selected_indices: self.selected_indices.clone(),
            answer,
            notes: None,
        }
    }
}

pub(crate) fn resolve_recommended_auto_answer(
    question: &HarnessUserQuestion,
    sensitive: bool,
    selection_bounds: Option<(usize, usize)>,
) -> Option<AutoAnswerSelection> {
    if !matches!(
        question.kind,
        HarnessQuestionKind::Clarification
            | HarnessQuestionKind::CodexAppServerUserInput
            | HarnessQuestionKind::AcpQuestion { .. }
            | HarnessQuestionKind::AcpOpenCodeQuestion { .. }
            | HarnessQuestionKind::AcpFormQuestion { .. }
            | HarnessQuestionKind::MuseInput { .. }
    ) {
        return None;
    }
    if sensitive {
        return None;
    }
    if question
        .explain
        .as_ref()
        .is_some_and(|explain| explain.retry || explain.keep_index.is_some())
    {
        return None;
    }
    let other_index = question.kind.other_option_index();
    let keep_index = question.explain.as_ref().and_then(|e| e.keep_index);
    let selectable = question
        .options
        .iter()
        .enumerate()
        .filter(|(index, option)| {
            Some(*index) != other_index
                && Some(*index) != keep_index
                && !is_none_of_the_above_option(option)
                && !is_non_selectable_option(option)
        });
    let recommended = selectable
        .filter(|(_, option)| user_question_option_is_recommended(option))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if question.kind.is_multi_select() {
        if recommended.is_empty() {
            return None;
        }
        let count = recommended.len();
        if let Some((min, max)) = selection_bounds
            && !(min..=max).contains(&count)
        {
            return None;
        }
        let first = recommended[0];
        let mut payload = user_question_answer_payload(first, &question.options[first], None);
        let object = payload.as_object_mut()?;
        object.insert(
            "indices".to_owned(),
            json!(
                recommended
                    .iter()
                    .map(|index| index + 1)
                    .collect::<Vec<_>>()
            ),
        );
        object.insert(
            "answers".to_owned(),
            json!(
                recommended
                    .iter()
                    .map(|index| {
                        sanitized_user_question_option_label(&question.options[*index].label)
                    })
                    .collect::<Vec<_>>()
            ),
        );
        Some(AutoAnswerSelection {
            selected_index: first,
            selected_indices: recommended,
            payload,
        })
    } else {
        if recommended.len() != 1 {
            return None;
        }
        let index = recommended[0];
        Some(AutoAnswerSelection {
            selected_index: index,
            selected_indices: Vec::new(),
            payload: user_question_answer_payload(index, &question.options[index], None),
        })
    }
}

/// Free-text rows (synthetic Codex `Answer`, notes rows) and `Other` never
/// count as a recommended choice, even when a provider flags them.
fn is_non_selectable_option(option: &UserQuestionOption) -> bool {
    sanitized_user_question_option_description(&option.description)
        == USER_QUESTION_NOTES_DESCRIPTION
        || sanitized_user_question_option_label(&option.label).eq_ignore_ascii_case("other")
}

fn strip_user_question_footer_text(text: &str, trim_sentence_punctuation: bool) -> String {
    let mut cleaned = text.trim().to_owned();
    loop {
        let lower = cleaned.to_ascii_lowercase();
        let footer = [
            "optionally, add details in notes (tab).",
            "optionally, add details in notes (tab)",
            "tab to add notes | enter to submit answer | esc to interrupt",
            "tab to add notes | enter to submit answer",
            "tab to add notes",
            "enter to submit answer | esc to interrupt",
            "enter to submit answer",
            "esc to interrupt",
        ]
        .iter()
        .filter_map(|footer| lower.find(footer))
        .min();
        let Some(index) = footer else {
            break;
        };
        cleaned.truncate(index);
        cleaned = cleaned
            .trim_end_matches(|ch: char| {
                ch.is_whitespace()
                    || matches!(ch, '|' | '-' | ':' | ';')
                    || (trim_sentence_punctuation && ch == '.')
            })
            .trim()
            .to_owned();
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(label: &str, description: &str, recommended: bool) -> UserQuestionOption {
        UserQuestionOption {
            label: label.to_owned(),
            description: description.to_owned(),
            recommended,
        }
    }

    #[test]
    fn user_question_sanitized_option_label_strips_codex_footer_and_recommended_suffix() {
        assert_eq!(
            sanitized_user_question_option_label(
                "Run checks (recommended) tab to add notes | enter to submit answer"
            ),
            "Run checks"
        );
    }

    #[test]
    fn user_question_sanitized_description_strips_footer_without_sentence_punctuation() {
        assert_eq!(
            sanitized_user_question_option_description(
                "Continue the workflow. tab to add notes | enter to submit answer | esc to interrupt"
            ),
            "Continue the workflow."
        );
    }

    #[test]
    fn user_question_recommended_detection_uses_flag_or_suffix() {
        assert!(user_question_option_is_recommended(&option(
            "Approve", "allow", true
        )));
        assert!(user_question_option_is_recommended(&option(
            "Approve (recommended)",
            "allow",
            false
        )));
        assert!(user_question_option_is_recommended(&option(
            "(RECOMMENDED) Approve",
            "allow",
            false
        )));
        assert!(!user_question_option_is_recommended(&option(
            "Deny", "reject", false
        )));
        assert_eq!(
            sanitized_user_question_option_label("(Recommended) Approve"),
            "Approve"
        );
        assert_eq!(
            sanitized_user_question_option_label("Approve (Recommended)"),
            "Approve"
        );
        assert!(!user_question_label_has_recommended_marker(
            "Approve(Recommended)"
        ));
    }

    fn question(
        kind: HarnessQuestionKind,
        options: Vec<UserQuestionOption>,
    ) -> HarnessUserQuestion {
        HarnessUserQuestion {
            explain: Some(ExplainIdentity::new(false)),
            question: "Choose".into(),
            options,
            kind,
            restored_indices: Vec::new(),
        }
    }

    #[test]
    fn auto_answer_resolver_enforces_recommended_single_and_multi_selection() {
        let single = question(
            HarnessQuestionKind::Clarification,
            vec![option("Alpha", "", false), option("Beta", "", false)],
        );
        assert!(resolve_recommended_auto_answer(&single, false, None).is_none());

        let ok = question(
            HarnessQuestionKind::CodexAppServerUserInput,
            vec![option("Alpha", "", true), option("Beta", "", false)],
        );
        let selection = resolve_recommended_auto_answer(&ok, false, None).unwrap();
        assert_eq!(selection.selected_index, 0);
        assert_eq!(selection.payload["index"], json!(1));
        assert_eq!(selection.payload["answer"], json!("Alpha"));
        let live = selection.to_live_answer(Some("token"));
        assert_eq!(live.answer["acpRequest"], json!("token"));
        assert_eq!(live.selected_index, 0);

        let ambiguous = question(
            HarnessQuestionKind::CodexAppServerUserInput,
            vec![option("Alpha", "", true), option("Beta", "", true)],
        );
        assert!(resolve_recommended_auto_answer(&ambiguous, false, None).is_none());

        let multi = question(
            HarnessQuestionKind::MuseInput {
                other_index: Some(2),
                multi: true,
            },
            vec![
                option("One", "", true),
                option("Two", "", true),
                option("Other", "", false),
                option("Three", "", false),
            ],
        );
        let selection = resolve_recommended_auto_answer(&multi, false, Some((1, 2))).unwrap();
        assert_eq!(selection.selected_indices, vec![0, 1]);
        assert_eq!(selection.payload["indices"], json!([1, 2]));
        assert_eq!(selection.payload["answers"], json!(["One", "Two"]));
        assert!(resolve_recommended_auto_answer(&multi, false, Some((1, 1))).is_none());
        assert!(resolve_recommended_auto_answer(&multi, true, Some((1, 2))).is_none());

        for kind in [
            HarnessQuestionKind::CodexAppServerApproval,
            HarnessQuestionKind::AcpPermission,
            HarnessQuestionKind::MusePermission,
            HarnessQuestionKind::CodexUpdate,
            HarnessQuestionKind::AcpForm,
        ] {
            let q = question(kind, vec![option("Yes", "", true), option("No", "", false)]);
            assert!(
                resolve_recommended_auto_answer(&q, false, None).is_none(),
                "{kind:?}"
            );
        }

        let free_text = question(
            HarnessQuestionKind::CodexAppServerUserInput,
            vec![UserQuestionOption {
                label: "Answer".into(),
                description: USER_QUESTION_NOTES_DESCRIPTION.into(),
                recommended: true,
            }],
        );
        assert!(resolve_recommended_auto_answer(&free_text, false, None).is_none());

        let mut retry = ok.clone();
        retry.explain.as_mut().unwrap().retry = true;
        assert!(resolve_recommended_auto_answer(&retry, false, None).is_none());

        let mut keep = ok.clone();
        keep.explain.as_mut().unwrap().keep_index = Some(1);
        assert!(resolve_recommended_auto_answer(&keep, false, None).is_none());
    }

    #[test]
    fn exchange_auto_labels_answer_and_sets_auto_payload() {
        let identity = ExplainIdentity::new(false);
        let manual = exchange(&identity, "Question?", Some("Answer"), false);
        assert!(manual.body().contains("> **You** Answer"));
        let crate::artifacts::TranscriptEvent::ToolCall { params, .. } = manual else {
            panic!("expected tool call");
        };
        assert!(params.get("auto").is_none());

        let auto = exchange_auto(&identity, "Question?", "Answer");
        assert_eq!(
            auto.body(),
            "> **Model** Question?\n>\n> **Auto (recommended)** Answer\n"
        );
        let crate::artifacts::TranscriptEvent::ToolCall { params, .. } = auto else {
            panic!("expected tool call");
        };
        assert_eq!(params["auto"], json!(true));
        assert_eq!(params["answer"], json!("Answer"));

        let mut secret = ExplainIdentity::new(false);
        secret.secret = true;
        let redacted = exchange_auto(&secret, "Question?", "private");
        assert!(redacted.body().contains("[REDACTED]"));
        assert!(
            !crate::artifacts::encode_transcript_event(&redacted)
                .unwrap()
                .contains("private")
        );
    }

    #[test]
    fn user_question_answer_payload_sanitizes_option_and_trims_notes() {
        let payload = user_question_answer_payload(
            1,
            &option(
                "None of the aboveOptionally, add details in notes (tab).",
                "Custom answer tab to add notes",
                false,
            ),
            Some("  custom guidance  "),
        );

        assert_eq!(
            payload,
            json!({
                "index": 2,
                "answer": NONE_OF_THE_ABOVE_LABEL,
                "description": "Custom answer",
                "notes": "custom guidance"
            })
        );
    }

    #[test]
    fn user_question_answer_payload_omits_blank_notes() {
        let payload = user_question_answer_payload(0, &option("Answer", "", false), Some(" \n "));

        assert_eq!(
            payload,
            json!({
                "index": 1,
                "answer": "Answer",
                "description": ""
            })
        );
    }

    #[test]
    fn user_question_none_of_the_above_detection_uses_sanitized_label() {
        assert!(is_none_of_the_above_option(&option(
            "None of the aboveOptionally, add details in notes (tab).",
            USER_QUESTION_NOTES_DESCRIPTION,
            false
        )));
    }
}
