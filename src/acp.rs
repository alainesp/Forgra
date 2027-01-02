//! Bidirectional ACP v1 connection owned by one Forgra turn.
mod antigravity_compaction;
pub(crate) mod chat_host;
pub(crate) mod claude;
pub(crate) mod copilot;
mod dialog;
mod idle;
mod modes;
pub(crate) mod opencode;
pub(crate) use opencode::Stalled;
pub(crate) mod provider;
use crate::harness_adapters::approval::Resolution;
pub(crate) mod live_usage;
pub(crate) mod sessions;
mod usage;
pub(crate) use dialog::{
    AcpDialog, DialogAnswer, FILE_PATH_KEYS, dialog_selection, encode_dialog_selection,
    validate_form_answer,
};
use provider::Provider;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;
use usage::{TurnUsage, session_usd};

use crate::artifacts::{
    RequestUsageRecord, StepUsageMetrics, TranscriptEvent, read_json, write_json,
};
use crate::bounded_process::{AsyncProcessTree, ProcessTermination, configure_async_process_group};
use crate::harness_adapters::{HarnessOptions, HarnessUserQuestion};
use crate::harness_catalog::{
    ANTIGRAVITY_DEFAULT_EFFORT, ANTIGRAVITY_DEFAULT_MODEL, HarnessCatalogEntry, HarnessModel,
    antigravity::{effort_name, model_choice},
    is_antigravity_default_model,
};
use crate::project_environment::ProjectCommandEnvironment;
use crate::workflows::types::HarnessImageAttachment;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenCodeContext {
    pub used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u64>,
    /// Provider-qualified model selection that produced this reading.
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Session {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "deserialize_provider")]
    pub provider: Option<crate::workflows::types::HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copilot: Option<copilot::Posture>,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub completed_compaction_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_context: Option<OpenCodeContext>,
    pub cwd: Utf8PathBuf,
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub commands: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    /// Provider primary agent before switching to a read-only or explicit agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_agent: Option<String>,
}

fn deserialize_provider<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::workflows::types::HarnessKind>, D::Error> {
    let kind = Option::<crate::workflows::types::HarnessKind>::deserialize(d)?;
    if kind.is_some_and(|k| !k.is_acp()) {
        return Err(serde::de::Error::custom("Invalid ACP provider"));
    }
    Ok(kind)
}

const REQUEST_TOKEN_PREFIX: &str = "Request ";

pub(crate) fn tag_question_request(question: &mut String) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    question.push('\n');
    question.push_str(REQUEST_TOKEN_PREFIX);
    question.push_str(&token);
    token
}

pub(crate) fn question_request_token(question: &str) -> Option<&str> {
    question
        .lines()
        .last()
        .and_then(|line| line.strip_prefix(REQUEST_TOKEN_PREFIX))
        .filter(|token| !token.is_empty())
}

pub(crate) fn strip_question_request_token(question: &str) -> &str {
    let trimmed = question.trim_end();
    if let Some((head, tail)) = trimmed.rsplit_once('\n')
        && tail
            .strip_prefix(REQUEST_TOKEN_PREFIX)
            .is_some_and(|token| !token.is_empty())
    {
        head
    } else {
        trimmed
    }
}

fn find_config_option<'a>(config_options: &'a Value, category: &str) -> Option<&'a Value> {
    config_options
        .as_array()?
        .iter()
        .find(|o| o["category"] == category || o["id"] == category)
}

fn select_options(option: &Value) -> Vec<&Value> {
    let mut choices = Vec::new();
    for item in option["options"].as_array().into_iter().flatten() {
        if let Some(group_options) = item["options"].as_array() {
            choices.extend(group_options.iter());
        } else {
            choices.push(item);
        }
    }
    choices
}

fn choice_matches(choice: &Value, matches: impl Fn(&str) -> bool) -> bool {
    ["value", "name"]
        .iter()
        .any(|key| choice[key].as_str().is_some_and(&matches))
}

impl Session {
    pub(crate) fn ensure_settled(&self) -> Result<()> {
        ensure!(
            !self.copilot.as_ref().is_some_and(|state| state.pending),
            "Copilot submission is uncertain. Inspect the transcript and retained work before using /fresh in chat or retry-step in a workflow"
        );
        Ok(())
    }

    pub(crate) fn provider(&self) -> Provider {
        Provider::from_harness(
            self.provider
                .unwrap_or(crate::workflows::types::HarnessKind::Antigravity),
        )
    }

    pub(crate) fn config_option(&self, category: &str) -> Option<&Value> {
        find_config_option(&self.config, category)
    }

    pub(crate) fn current_value(&self, category: &str) -> Option<&str> {
        self.config_option(category)?["currentValue"].as_str()
    }

    fn option_label(&self, category: &str, value: &str) -> Option<&str> {
        select_options(self.config_option(category)?)
            .into_iter()
            .find(|choice| choice["value"] == value)
            .and_then(|choice| choice["name"].as_str())
    }

    pub(crate) fn model_label<'a>(&'a self, requested: Option<&'a str>) -> Option<&'a str> {
        let value = requested.or_else(|| self.current_value("model"))?;
        Some(self.option_label("model", value).unwrap_or(value))
    }

    pub(crate) fn changes_model(&self, model: Option<&str>) -> bool {
        let Some(model) = model else { return false };
        if self.provider() != Provider::Antigravity {
            return self.current_value("model") != Some(model);
        }
        let Some((id, label)) = self.current_choice("model") else {
            return true;
        };
        let base = model_choice(id, label).0;
        let same = [id, label, base]
            .iter()
            .any(|value| model.eq_ignore_ascii_case(value))
            || (self.provider() == Provider::Antigravity
                && [id, label, base].iter().any(|value| {
                    crate::harness_catalog::antigravity::same_model_family(model, value)
                }));
        !same
    }

    pub(crate) fn select_option_entries(&self, category: &str) -> Option<Vec<(String, String)>> {
        let option = self.config_option(category)?;
        let entries = select_options(option)
            .into_iter()
            .filter(|choice| self.provider() != Provider::Copilot || copilot::available(choice))
            .filter_map(|choice| {
                let id = choice["value"].as_str()?;
                Some((
                    choice["name"].as_str().unwrap_or(id).to_owned(),
                    id.to_owned(),
                ))
            })
            .collect::<Vec<_>>();
        (!entries.is_empty()).then_some(entries)
    }

    fn current_choice(&self, category: &str) -> Option<(&str, &str)> {
        let id = self.current_value(category)?;
        let label = self.option_label(category, id).unwrap_or(id);
        Some((id, label))
    }

    pub(crate) fn opencode_model_id_for_report(&self, reported: &str) -> Option<String> {
        if reported.contains('/') {
            return Some(reported.to_owned());
        }
        let option = self.config_option("model");
        if let Some(option) = option {
            let choices = select_options(option);
            if let Some(value) = choices.iter().find_map(|choice| {
                (choice["value"].as_str() == Some(reported))
                    .then(|| choice["value"].as_str())
                    .flatten()
            }) {
                return Some(value.to_owned());
            }
            let names: BTreeSet<&str> = choices
                .iter()
                .filter(|choice| choice["name"].as_str() == Some(reported))
                .filter_map(|choice| choice["value"].as_str())
                .collect();
            if names.len() == 1 {
                return names.into_iter().next().map(str::to_owned);
            }
        }
        None
    }

    pub(crate) fn opencode_context_matches_current_model(&self) -> bool {
        if self.provider() != Provider::OpenCode {
            return false;
        }
        let Some(context) = &self.opencode_context else {
            return false;
        };
        let Some(current) = self.current_value("model") else {
            return false;
        };
        context.model_id == current
    }

    pub(crate) fn opencode_progress_context(&self) -> Option<crate::agent_progress::Context> {
        if !self.opencode_context_matches_current_model() {
            return None;
        }
        let context = self.opencode_context.as_ref()?;
        Some(crate::agent_progress::Context {
            used: context.used,
            capacity: context.capacity,
        })
    }

    pub(crate) fn current_model_selection(&self) -> (Option<String>, Option<String>) {
        if self.provider() != Provider::Antigravity {
            // Preserve the exact model and effort identifiers advertised by the provider.
            let model = self.current_value("model").map(str::to_owned);
            let effort = self
                .current_value("thought_level")
                .filter(|id| !id.eq_ignore_ascii_case("default"))
                .map(str::to_owned);
            return (model, effort);
        }
        let model = self
            .current_choice("model")
            .map(|(id, label)| model_choice(id, label));
        let effort = model.and_then(|(_, effort)| effort).or_else(|| {
            self.current_choice("thought_level")
                .map(|(id, name)| effort_name(id, name))
        });
        (
            model.map(|(name, _)| name.to_owned()),
            effort.map(str::to_owned),
        )
    }

    pub(crate) fn model_catalog(
        &self,
        discovered: &HarnessCatalogEntry,
    ) -> Option<HarnessCatalogEntry> {
        let provider = self.provider();
        let mut catalog = HarnessCatalogEntry::default();
        for (label, id) in self.select_option_entries("model")? {
            match provider {
                Provider::Antigravity => catalog.add_antigravity_choice(&id, &label),
                Provider::OpenCode | Provider::Claude | Provider::Copilot => {
                    catalog.models.push(HarnessModel {
                        display: Some(label),
                        ..HarnessModel::plain(id)
                    })
                }
            }
        }
        let (current, _) = self.current_model_selection();
        for model in &mut catalog.models {
            if !model.efforts.is_empty() {
                continue;
            }
            // ACP reports separate thought levels only for its current model.
            model.efforts = if Some(&model.value) == current.as_ref() {
                self.select_option_entries("thought_level")
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(name, id)| match provider {
                        Provider::Antigravity => Some(effort_name(&id, &name).to_owned()),
                        Provider::OpenCode | Provider::Claude | Provider::Copilot => {
                            (!id.eq_ignore_ascii_case("default")).then_some(id)
                        }
                    })
                    .collect()
            } else {
                discovered
                    .model_efforts(provider.harness_kind(), &model.value)
                    .unwrap_or_default()
            };
        }
        match provider {
            Provider::Antigravity => {
                for (id, label) in &discovered.antigravity_model_labels {
                    catalog
                        .antigravity_model_labels
                        .entry(id.clone())
                        .or_insert_with(|| label.clone());
                }
            }
            Provider::Copilot => {}
            Provider::OpenCode | Provider::Claude => {
                catalog
                    .discovered_effort_models
                    .clone_from(&discovered.discovered_effort_models);
                if let Some(model) = current {
                    catalog.discovered_effort_models.insert(model);
                }
                if provider == Provider::OpenCode {
                    catalog.opencode_agents = opencode::agents(&self.config);
                }
                catalog
                    .fallback_efforts
                    .clone_from(&discovered.fallback_efforts);
            }
        }
        Some(catalog)
    }

    fn provider_model_selection(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        new_session: bool,
    ) -> Result<(Option<String>, Option<String>)> {
        let mut advertised = HarnessCatalogEntry::default();
        let choices = self.select_option_entries("model").unwrap_or_default();
        for (label, id) in &choices {
            advertised.add_antigravity_choice(id, label);
        }
        let default_model = new_session
            && choices.iter().any(|(label, id)| {
                is_antigravity_default_model(model_choice(id, label).0)
                    || is_antigravity_default_model(id)
            });
        let model = model.or(default_model.then_some(ANTIGRAVITY_DEFAULT_MODEL));
        let (requested, effort) = advertised.antigravity_selection(model, effort);
        let current = self.current_choice("model");
        let name = requested.as_deref().or_else(|| {
            effort.as_ref()?;
            current.map(|(id, label)| model_choice(id, label).0)
        });
        let Some(name) = name else {
            return Ok((requested, effort));
        };
        let matching: Vec<_> = choices
            .iter()
            .filter_map(|(label, id)| {
                let (model, level) = model_choice(id, label);
                model.eq_ignore_ascii_case(name).then_some((id, level))
            })
            .collect();
        let Some(&(first_id, _)) = matching.first() else {
            return Ok((requested, effort));
        };
        let preferred_high = new_session && is_antigravity_default_model(name);
        if let Some(effort) = effort
            .as_deref()
            .or(preferred_high.then_some(ANTIGRAVITY_DEFAULT_EFFORT))
            && let Some(&(id, _)) = matching
                .iter()
                .find(|(_, level)| level.is_some_and(|e| e.eq_ignore_ascii_case(effort)))
        {
            return Ok((Some(id.clone()), None));
        }
        // For independent model and thought-level controls, the latter must be
        // resolved against the choices returned *after* the model changes.
        if let Some(&(id, _)) = matching.iter().find(|(_, level)| level.is_none()) {
            return Ok((requested.map(|_| id.clone()), effort));
        }
        if let Some(effort) = effort {
            bail!(
                "ACP model '{name}' does not offer effort '{effort}'. Change the model or effort in the composer or Settings."
            );
        }
        let id = matching
            .into_iter()
            .find(|(id, _)| current.is_some_and(|(active, _)| active == *id))
            .map_or(first_id, |(id, _)| id);
        Ok((Some(id.clone()), None))
    }

    pub(crate) fn available_commands(&self) -> Vec<(String, String)> {
        // The limits worker negotiates /usage on its own connection. Copilot
        // chat may only expose Forgra's local commands.
        if self.provider() == Provider::Copilot {
            return Vec::new();
        }
        self.commands
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|command| {
                let name = command["name"].as_str()?.trim().trim_start_matches('/');
                (!name.is_empty()).then(|| {
                    (
                        name.to_owned(),
                        command["description"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
            })
            .collect()
    }
}

#[derive(Debug)]
pub(crate) struct Steer {
    pub id: uuid::Uuid,
    pub prompt: String,
    pub images: Vec<HarnessImageAttachment>,
}
#[cfg(test)]
impl From<&str> for Steer {
    fn from(text: &str) -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            prompt: text.into(),
            images: vec![],
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Delivery {
    Pending,
    Dispatched,
    Accepted,
    Queued,
    Unconfirmed,
    NotSent,
}

impl Delivery {
    pub(crate) fn codex(turn: &str, result: Option<&Value>, error: Option<&Value>) -> Delivery {
        if let Some(error) = error {
            return Delivery::rejection(error);
        }
        if result.and_then(|v| v["turnId"].as_str()) == Some(turn) {
            Self::Accepted
        } else {
            Self::Unconfirmed
        }
    }

    pub(crate) fn rejection(error: &Value) -> Self {
        let message = error["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(error["code"].as_i64(), Some(-32601 | -32602))
            || [
                "no active turn",
                "no active turn to steer",
                "turn has completed",
                "turn is not active",
                "turn mismatch",
                "turn id mismatch",
                "not supported",
                "unsupported",
                "declined",
                "rejected",
                "too late",
            ]
            .contains(&message.trim().trim_end_matches('.'))
        {
            Self::Queued
        } else {
            Self::Unconfirmed
        }
    }
}

pub(crate) fn opencode_writable_warning_event() -> TranscriptEvent {
    TranscriptEvent::tool_output(
        Some("approval".into()),
        Some("opencode".into()),
        "Warning: OpenCode uses its configured primary agent and local permissions. Locally allowed actions can bypass Forgra approval dialogs.".to_owned(),
    )
}

pub(crate) fn dialog_cancelled_reply(dialog: &AcpDialog) -> Value {
    if dialog.question.kind == crate::harness_adapters::HarnessQuestionKind::AcpPermission {
        json!({"outcome":{"outcome":"cancelled"}})
    } else {
        json!({"action":"decline"})
    }
}

pub(crate) trait Host {
    fn steering_request(&self) -> Option<&crate::harness_adapters::HarnessRequest> {
        None
    }
    fn images(&self) -> Option<crate::tui::image_history::ImageStore> {
        None
    }
    fn workflow_output(&self) -> Option<crate::workflows::types::StepArtifactFormat> {
        None
    }
    fn inspection_only(&self) -> bool {
        false
    }
    fn interactive(&self) -> bool {
        false
    }
    fn approval(&mut self, _approval: &Resolution) -> Result<()> {
        Ok(())
    }
    /// Emits the warning for a writable OpenCode turn. Workflow hosts keep
    /// emitting it on every writable turn; interactive chats may suppress it
    /// after the first one.
    fn opencode_writable_warning(&mut self) -> Result<()> {
        self.event(opencode_writable_warning_event())
    }
    fn provider_defaults(&self) -> bool {
        false
    }
    fn provider(&self) -> Provider;
    fn role(&self) -> Option<crate::workflows::types::HarnessRole> {
        None
    }
    // Workflow recovery files are invocation-specific. Chat sessions share
    // their file across turns, so include the durable turn generation too.
    fn form_generation(&self) -> Option<u64> {
        None
    }
    fn resources(&self) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }

    async fn delivery(&mut self, _id: uuid::Uuid, _state: Delivery) -> Result<()> {
        Ok(())
    }

    fn live_tool(&mut self, _update: &Value) {}
    fn progress(&mut self, _update: crate::agent_progress::Update) {}

    fn live_usage(&self) -> Option<live_usage::LiveUsageHandle> {
        None
    }
    fn idle_timeout(&self) -> Option<Duration> {
        None
    }
    fn recover_idle(&mut self, _recoveries: u32, _timeout: Duration) -> Result<String> {
        bail!("ACP idle recovery unavailable")
    }
    fn session(&mut self, session: &Session) -> Result<()>;
    /// Resolves after the usage owner has persisted the snapshot.
    async fn usage(
        &mut self,
        usage: StepUsageMetrics,
        records: &[RequestUsageRecord],
    ) -> Result<()>;
    fn event(&mut self, event: TranscriptEvent) -> Result<()>;
    fn immediate_answer(&mut self, dialog: &AcpDialog) -> Result<Option<Value>> {
        Ok(dialog.automatic.clone())
    }
    fn question(&mut self, request: &AcpDialog) -> Result<PendingAnswer>;
    fn is_compaction(&self) -> bool {
        false
    }
    async fn before_prompt(&mut self, _session: &Session) -> Result<()> {
        Ok(())
    }
    async fn primary_response(&mut self, _status: Delivery) -> Result<()> {
        Ok(())
    }
    // Opening a session does not guarantee that a pending answer was sent.
    async fn prompt_sent(&mut self) -> Result<()> {
        Ok(())
    }
    // A host may need another prompt after end_turn, without a provider RPC to reply to.
    async fn finish_prompt(&mut self, _text: &mut String) -> Result<PromptAction> {
        Ok(PromptAction::Complete)
    }
}

pub(crate) enum PromptAction {
    Complete,
    Continue(String, crate::agent_progress::Update),
    Pause(HarnessUserQuestion),
}

pub(crate) type PendingAnswer = Pin<Box<dyn Future<Output = Result<DialogAnswer>> + Send>>;
pub(crate) struct Turn<'a> {
    pub approval: Resolution,
    pub cwd: &'a Utf8Path,
    pub repo_temp_root: Option<&'a Utf8Path>,
    pub environment: &'a ProjectCommandEnvironment,
    pub options: &'a HarnessOptions,
    pub read_only: bool,
    pub plan: bool,
    pub prompt: &'a str,
    pub images: &'a [HarnessImageAttachment],
    pub resume: bool,
    pub session_file: Option<&'a Utf8Path>,
    pub cancellation: CancellationToken,
    pub steer: Option<mpsc::UnboundedReceiver<Steer>>,
}

#[derive(Default)]
pub(crate) struct Outcome {
    pub approval: Option<Resolution>,
    pub text: String,
    pub usage: StepUsageMetrics,
    pub request_usage: Vec<RequestUsageRecord>,
    pub question: Option<HarnessUserQuestion>,
}

struct OwnedProcess {
    child: Child,
    tree: AsyncProcessTree,
    label: &'static str,
}

struct Connection<W = ChildStdin, R = ChildStdout> {
    claude_scope: Option<&'static str>,
    provider: Provider,
    process: Option<OwnedProcess>,
    input: W,
    lines: Lines<BufReader<R>>,
    next_id: u64,
    steering: bool,
    embedded: bool,
    setup: BTreeMap<String, SetupUpdates>,
    /// Session updates that arrived while a prompt was outstanding but did
    /// not belong to it. The persistent host drains these as background work.
    deferred: VecDeque<Value>,
    /// Only the persistent chat host re-routes non-current updates; one-shot
    /// callers keep their original ignore/child-update behavior.
    defer_background: bool,
    native_compaction: bool,
    compaction_watcher: antigravity_compaction::Watcher,
}

#[derive(Default)]
struct SetupUpdates {
    completed_compaction_ids: BTreeSet<String>,
    commands: Option<Value>,
    config: Option<Value>,
    modes: Vec<modes::ModeUpdate>,
    usd: Option<f64>,
    context: Option<(u64, Option<u64>, Option<String>)>,
    clear_context: bool,
}

fn is_native_compaction_update(msg: &Value) -> bool {
    msg["method"] == "session/update"
        && msg.get("id").is_none()
        && msg["params"]["update"]["sessionUpdate"] == "compaction_update"
        && msg["params"]["update"]["_meta"]
            .get("opencode/child-session")
            .is_none()
}

fn completed_compaction_id(update: &Value) -> Option<&str> {
    if update["sessionUpdate"] != "compaction_update" || update["status"] != "completed" {
        return None;
    }
    update["compactionId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
}

fn usage_context_values(update: &Value) -> Option<(u64, Option<u64>)> {
    let used = update["used"].as_u64()?;
    let capacity = match &update["size"] {
        Value::Null => None,
        size => Some(size.as_u64()?).filter(|capacity| *capacity > 0),
    };
    Some((used, capacity))
}

fn reported_model(update: &Value) -> Option<&str> {
    update["usage"]["model"]
        .as_str()
        .filter(|model| !model.is_empty())
}

fn opencode_context_snapshot(session: &Session, update: &Value) -> Option<OpenCodeContext> {
    let (used, capacity) = usage_context_values(update)?;
    let model_id = match reported_model(update) {
        Some(model) => session.opencode_model_id_for_report(model)?,
        None => session.current_value("model").map(str::to_owned)?,
    };
    Some(OpenCodeContext {
        used,
        capacity,
        model_id,
    })
}

fn raw_context_snapshot(
    session: &Session,
    raw: (u64, Option<u64>, Option<String>),
) -> Option<OpenCodeContext> {
    let (used, capacity, reported) = raw;
    let model_id = match reported.as_deref() {
        Some(model) => session.opencode_model_id_for_report(model)?,
        None => session.current_value("model").map(str::to_owned)?,
    };
    Some(OpenCodeContext {
        used,
        capacity,
        model_id,
    })
}

impl SetupUpdates {
    fn observe(&mut self, provider: Provider, method: &str, params: &Value) -> Result<()> {
        let update = &params["update"];
        if update["_meta"].get("opencode/child-session").is_some() {
            return Ok(());
        }
        if let Some(id) = completed_compaction_id(update) {
            self.completed_compaction_ids.insert(id.to_owned());
            if method != "session/load" {
                self.context = None;
                self.clear_context = true;
            }
            return Ok(());
        }
        match update["sessionUpdate"].as_str() {
            Some("available_commands_update") if update["availableCommands"].is_array() => {
                self.commands = Some(update["availableCommands"].clone());
            }
            // Load replays history. Only command advertisements describe this
            // connection. Use the load reply and later calls for configuration.
            _ if method == "session/load" => {}
            // There is no active prompt while opening or configuring a session.
            Some("current_mode_update" | "config_option_update")
                if params.get("promptId").is_some() || update.get("promptId").is_some() => {}
            Some("current_mode_update") => {
                self.modes
                    .push(modes::ModeUpdate::current(&update["currentModeId"]));
            }
            Some("config_option_update")
                if provider == Provider::Copilot || update["configOptions"].is_array() =>
            {
                if provider == Provider::Copilot
                    && let Some(previous) = &self.config
                {
                    copilot::validate_setup_change(previous, &update["configOptions"])?;
                }
                self.modes
                    .extend(modes::ModeUpdate::from_options(&update["configOptions"]));
                self.config = Some(update["configOptions"].clone());
            }
            _ => {
                if let Some(total) = session_usd(update) {
                    self.usd = Some(total);
                }
                if provider == Provider::OpenCode
                    && update["sessionUpdate"] == "usage_update"
                    && let Some((used, capacity)) = usage_context_values(update)
                {
                    self.context =
                        Some((used, capacity, reported_model(update).map(str::to_owned)));
                }
            }
        }
        Ok(())
    }

    fn apply(self, session: &mut Session, reply: &Value) -> bool {
        let previous_model = session.current_value("model").map(str::to_owned);
        let config = reply
            .get("configOptions")
            .filter(|v| v.is_array())
            .cloned()
            .or(self.config);
        let mut changed = config.is_some()
            || self.commands.is_some()
            || self.usd.is_some()
            || self.context.is_some()
            || !self.completed_compaction_ids.is_empty();
        session
            .completed_compaction_ids
            .extend(self.completed_compaction_ids);
        if let Some(config) = config {
            session.config = config;
        }
        if let Some(commands) = self.commands {
            session.commands = commands;
        }
        if session.provider() == Provider::OpenCode {
            if self.clear_context && session.opencode_context.take().is_some() {
                changed = true;
            }
            let next_model = session.current_value("model").map(str::to_owned);
            if previous_model.is_some()
                && next_model != previous_model
                && session
                    .opencode_context
                    .as_ref()
                    .is_some_and(|context| next_model.as_deref() != Some(context.model_id.as_str()))
                && session.opencode_context.take().is_some()
            {
                changed = true;
            }
            if let Some(raw) = self.context
                && let Some(snapshot) = raw_context_snapshot(session, raw)
                && session.opencode_context.as_ref() != Some(&snapshot)
            {
                session.opencode_context = Some(snapshot);
                changed = true;
            }
        } else if session.opencode_context.take().is_some() {
            changed = true;
        }
        if self.usd.is_some() {
            session.last_session_usd = self.usd;
        }
        changed
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        let _ = self.tree.terminate(&mut self.child, self.label);
    }
}

#[cfg(test)]
pub(crate) fn command_args(read_only: bool, options: &HarnessOptions) -> Vec<&'static str> {
    let approval = Resolution::resolve_for_provider(
        options,
        crate::harness_adapters::CodexSandboxMode::WorkspaceWrite,
        true,
        Some(crate::workflows::types::HarnessKind::Antigravity),
    );
    provider::antigravity_command_args(
        options.full_access_requested(),
        read_only || approval.effective.is_provider_auto(),
    )
}

impl Connection {
    async fn spawn(turn: &Turn<'_>, host: &mut impl Host) -> Result<Self> {
        let provider = host.provider();
        if provider == Provider::Claude {
            let scope = claude::scope(turn, host);
            let program = crate::commands::resolve_command("claude")?;
            let temp_root = turn.repo_temp_root.or(Some(turn.cwd));
            let temp_context = crate::repo_temp::ProbeTempContext {
                state_root: temp_root.map(Utf8Path::to_path_buf),
                mode: crate::repo_temp::RepoTempMode::CreateIfRepo,
            };
            crate::claude::validate(&program, &turn.cancellation, &temp_context).await?;
            let mut command = claude::command(&program, scope)?;
            crate::repo_temp::apply_repo_temp_env_tokio(
                &mut command,
                temp_root,
                crate::repo_temp::RepoTempMode::CreateIfRepo,
            );
            if scope == "write" {
                turn.environment.apply_to_tokio_command(&mut command);
                command.env("FORGRA_CLAUDE_PROGRAM", &program);
            }
            command.current_dir(turn.cwd);
            return Self::start_process(provider, command, Some(scope));
        }
        let spec = provider::launch_spec(provider, turn)?;
        Self::spawn_spec(
            provider,
            spec,
            turn.cwd,
            turn.repo_temp_root,
            crate::repo_temp::RepoTempMode::CreateIfRepo,
            turn.environment,
            None,
        )
    }

    fn spawn_discovery(
        base: &Utf8Path,
        provider: Provider,
        temp_context: &crate::repo_temp::ProbeTempContext,
    ) -> Result<Self> {
        let spec = match provider {
            Provider::Copilot => copilot::discovery_spec()?,
            Provider::OpenCode => provider::LaunchSpec {
                executable: crate::commands::resolve_command(provider.command_name())?,
                args: vec!["acp".into()],
                env: vec![("OPENCODE_DISABLE_AUTOUPDATE".into(), "true".into())],
            },
            Provider::Claude => bail!("Claude Code discovery requires a scoped worker"),
            Provider::Antigravity => bail!("Antigravity discovery does not use ACP sessions"),
        };
        Self::spawn_spec(
            provider,
            spec,
            base,
            temp_context.state_root.as_deref(),
            temp_context.mode,
            &ProjectCommandEnvironment::default(),
            None,
        )
    }

    fn spawn_spec(
        provider: Provider,
        spec: provider::LaunchSpec,
        cwd: &Utf8Path,
        temp_root: Option<&Utf8Path>,
        temp_mode: crate::repo_temp::RepoTempMode,
        environment: &ProjectCommandEnvironment,
        claude_scope: Option<&'static str>,
    ) -> Result<Self> {
        let mut command =
            crate::commands::background_harness_command(provider.harness_kind(), spec.executable);
        crate::repo_temp::apply_repo_temp_env_tokio(
            &mut command,
            temp_root.or(Some(cwd)),
            temp_mode,
        );
        // Provider safeguards always take precedence over project settings.
        environment.apply_to_tokio_command(&mut command);
        command.args(spec.args).envs(spec.env).current_dir(cwd);
        Self::start_process(provider, command, claude_scope)
    }

    fn start_process(
        provider: Provider,
        mut command: tokio::process::Command,
        claude_scope: Option<&'static str>,
    ) -> Result<Self> {
        command
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure_async_process_group(&mut command, ProcessTermination::ProcessTree);
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {} acp", provider.command_name()))?;
        let label = match provider {
            Provider::Antigravity => "Antigravity ACP",
            Provider::OpenCode => "OpenCode ACP",
            Provider::Claude => "Claude Code ACP",
            Provider::Copilot => "Copilot ACP",
        };
        let tree = AsyncProcessTree::attach(&child, label, ProcessTermination::ProcessTree);
        let input = child.stdin.take().context("opening ACP stdin")?;
        let lines = BufReader::new(child.stdout.take().context("opening ACP stdout")?).lines();
        Ok(Self {
            claude_scope,
            provider,
            process: Some(OwnedProcess { child, tree, label }),
            input,
            lines,
            next_id: 0,
            steering: false,
            embedded: false,
            setup: BTreeMap::new(),
            deferred: VecDeque::new(),
            defer_background: false,
            native_compaction: false,
            compaction_watcher: antigravity_compaction::Watcher::disabled(),
        })
    }
}

const OPENCODE_EFFORT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
const OPENCODE_SESSION_DELETE_TIMEOUT: Duration = Duration::from_secs(2);
const OPENCODE_SETTLEMENT_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
pub(crate) struct OpenCodeEffortDiscovery {
    pub agents: Vec<String>,
    pub(crate) efforts: BTreeMap<String, Vec<String>>,
    pub(crate) warnings: Vec<String>,
}

struct OpenCodeEffortCollection {
    agents: Vec<String>,
    efforts: BTreeMap<String, Vec<String>>,
    warnings: Vec<String>,
    timed_out: bool,
}

struct OpenCodeEffortProbe {
    discovery: OpenCodeEffortDiscovery,
    cleanup_error: Option<anyhow::Error>,
    timed_out: bool,
}

fn advertised_effort_values(config: &Value, provider: Provider) -> Vec<String> {
    find_config_option(config, "thought_level")
        .map(select_options)
        .unwrap_or_default()
        .into_iter()
        .filter(|choice| provider != Provider::Copilot || copilot::available(choice))
        .filter_map(|choice| choice["value"].as_str())
        .filter(|value| !value.eq_ignore_ascii_case("default"))
        .map(str::to_owned)
        .collect()
}

fn opencode_selected_model_config(
    updated: &Value,
    setup: Option<SetupUpdates>,
    model: &str,
) -> Result<Value> {
    let config = updated
        .get("configOptions")
        .filter(|value| value.is_array())
        .cloned()
        .or_else(|| setup.and_then(|setup| setup.config))
        .with_context(|| {
            format!("OpenCode omitted config options after selecting model '{model}'")
        })?;
    let confirmed =
        find_config_option(&config, "model").and_then(|option| option["currentValue"].as_str());
    ensure!(
        confirmed == Some(model),
        "OpenCode did not confirm model '{model}' before effort discovery (reported '{}')",
        confirmed.unwrap_or("<none>")
    );
    Ok(config)
}

async fn collect_opencode_model_efforts<
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
>(
    client: &mut Connection<W, R>,
    session_id: &str,
    opened: &Value,
    models: &[String],
    deadline: tokio::time::Instant,
) -> Result<OpenCodeEffortCollection> {
    let setup = client.setup.remove(session_id);
    let initial_config = opened
        .get("configOptions")
        .filter(|value| value.is_array())
        .cloned()
        .or_else(|| setup.and_then(|setup| setup.config))
        .context("OpenCode discovery session omitted config options")?;
    let offered: BTreeSet<String> = find_config_option(&initial_config, "model")
        .map(select_options)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|choice| choice["value"].as_str().map(str::to_owned))
        .collect();
    let config_id = find_config_option(&initial_config, "model")
        .and_then(|option| option["id"].as_str())
        .filter(|id| !id.is_empty())
        .unwrap_or("model")
        .to_owned();
    let mut collection = OpenCodeEffortCollection {
        agents: opencode::agents(&initial_config),
        efforts: BTreeMap::new(),
        warnings: Vec::new(),
        timed_out: false,
    };
    for model in models {
        if !offered.contains(model) {
            continue;
        }
        if tokio::time::Instant::now() >= deadline {
            collection.warnings.push(format!(
                "OpenCode effort discovery timed out before probing model '{model}'"
            ));
            collection.timed_out = true;
            break;
        }
        let updated = match tokio::time::timeout_at(
            deadline,
            client.call(
                "session/set_config_option",
                json!({
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": model,
                }),
            ),
        )
        .await
        {
            Ok(Ok(updated)) => updated,
            Ok(Err(error)) => {
                collection.warnings.push(format!(
                    "OpenCode effort discovery failed for model '{model}': {error:#}"
                ));
                continue;
            }
            Err(_) => {
                collection.warnings.push(format!(
                    "OpenCode effort discovery timed out while probing model '{model}'"
                ));
                collection.timed_out = true;
                break;
            }
        };
        let setup = client.setup.remove(session_id);
        let config = match opencode_selected_model_config(&updated, setup, model) {
            Ok(config) => config,
            Err(error) => {
                collection.warnings.push(format!(
                    "OpenCode effort discovery failed for model '{model}': {error:#}"
                ));
                continue;
            }
        };
        collection.efforts.insert(
            model.clone(),
            advertised_effort_values(&config, Provider::OpenCode),
        );
    }
    Ok(collection)
}

async fn delete_opencode_discovery_session<W, R>(
    client: &mut Connection<W, R>,
    session_id: &str,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
{
    tokio::time::timeout(
        OPENCODE_SESSION_DELETE_TIMEOUT,
        client.call("session/delete", json!({"sessionId": session_id})),
    )
    .await
    .map_err(|_| anyhow::anyhow!("OpenCode discovery session '{session_id}' delete timed out"))?
    .with_context(|| format!("deleting OpenCode discovery session '{session_id}'"))?;
    Ok(())
}

async fn probe_opencode_model_efforts_outcome<W, R>(
    client: &mut Connection<W, R>,
    base: &Utf8Path,
    models: &[String],
) -> Result<OpenCodeEffortProbe>
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
{
    let deadline = tokio::time::Instant::now() + OPENCODE_EFFORT_DISCOVERY_TIMEOUT;
    let init = tokio::time::timeout_at(
        deadline,
        client.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientInfo": {"name": "Forgra", "version": env!("CARGO_PKG_VERSION")},
                "clientCapabilities": {
                    "elicitation": {"form": {}},
                    "session": {"compaction": {}}
                }
            }),
        ),
    )
    .await
    .context("OpenCode effort discovery timed out during initialize")??;
    ensure!(init["protocolVersion"] == 1, "OpenCode must support ACP v1");
    let opened = tokio::time::timeout_at(
        deadline,
        client.call(
            "session/new",
            json!({"cwd": base.as_str(), "mcpServers": []}),
        ),
    )
    .await
    .context("OpenCode effort discovery timed out opening a session")??;
    let session_id = opened["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("OpenCode omitted its discovery session ID")?
        .to_owned();
    // Cleanup runs outside the discovery deadline so a timed-out probe still
    // deletes the provider session it opened.
    let collected =
        collect_opencode_model_efforts(client, &session_id, &opened, models, deadline).await;
    let cleanup_error = delete_opencode_discovery_session(client, &session_id)
        .await
        .err();
    match collected {
        Ok(collection) => {
            let mut warnings = collection.warnings;
            if let Some(error) = &cleanup_error {
                warnings.push(format!(
                    "OpenCode discovery session '{session_id}' cleanup failed: {error:#}"
                ));
            }
            Ok(OpenCodeEffortProbe {
                discovery: OpenCodeEffortDiscovery {
                    agents: collection.agents,
                    efforts: collection.efforts,
                    warnings,
                },
                cleanup_error,
                timed_out: collection.timed_out,
            })
        }
        Err(error) => {
            if let Some(cleanup_error) = cleanup_error {
                Err(error.context(format!(
                    "OpenCode discovery session '{session_id}' cleanup also failed: {cleanup_error:#}"
                )))
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(test)]
async fn probe_opencode_model_efforts<W, R>(
    client: &mut Connection<W, R>,
    base: &Utf8Path,
    models: &[String],
) -> Result<BTreeMap<String, Vec<String>>>
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
{
    let probe = probe_opencode_model_efforts_outcome(client, base, models).await?;
    if let Some(error) = probe.cleanup_error {
        return Err(error);
    }
    if probe.timed_out {
        bail!("OpenCode effort discovery timed out");
    }
    Ok(probe.discovery.efforts)
}

async fn shutdown_discovery(client: &mut Connection) {
    let _ = client.input.shutdown().await;
    if let Some(process) = client.process.as_mut()
        && matches!(
            tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await,
            Ok(Ok(_))
        )
    {
        let _ = process.tree.root_exited();
    }
}

pub(crate) async fn discover_opencode_model_efforts_report(
    base: &Utf8Path,
    models: &[String],
) -> Result<OpenCodeEffortDiscovery> {
    let temp_context = crate::repo_temp::ProbeTempContext::owning(base);
    let mut client = Connection::spawn_discovery(base, Provider::OpenCode, &temp_context)?;
    let result = probe_opencode_model_efforts_outcome(&mut client, base, models).await;
    shutdown_discovery(&mut client).await;
    result.map(|probe| probe.discovery)
}

#[allow(dead_code)]
pub(crate) async fn discover_opencode_model_efforts(
    base: &Utf8Path,
    models: &[String],
) -> Result<BTreeMap<String, Vec<String>>> {
    let temp_context = crate::repo_temp::ProbeTempContext::owning(base);
    let mut client = Connection::spawn_discovery(base, Provider::OpenCode, &temp_context)?;
    let result = probe_opencode_model_efforts_outcome(&mut client, base, models).await;
    shutdown_discovery(&mut client).await;
    let probe = result?;
    if let Some(error) = probe.cleanup_error {
        return Err(error);
    }
    if probe.timed_out {
        bail!("OpenCode effort discovery timed out");
    }
    Ok(probe.discovery.efforts)
}

impl<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin> Connection<W, R> {
    async fn send(&mut self, mut msg: Value) -> Result<()> {
        msg["jsonrpc"] = json!("2.0");
        let mut bytes = serde_json::to_vec(&msg)?;
        bytes.push(b'\n');
        tokio::time::timeout(Duration::from_secs(5), async {
            self.input.write_all(&bytes).await?;
            self.input.flush().await
        })
        .await
        .with_context(|| {
            format!(
                "{} acp stopped reading requests",
                self.provider.command_name()
            )
        })??;
        Ok(())
    }
    async fn cancel_session(&mut self, session: &Session) {
        let message = json!({"method":"session/cancel","params":{"sessionId":session.session_id}});
        let _ = tokio::time::timeout(Duration::from_secs(1), self.send(message)).await;
    }

    async fn start(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "id":id, "method":method, "params":params }))
            .await?;
        Ok(id)
    }
    async fn read(&mut self) -> Result<Value> {
        let line = self
            .lines
            .next_line()
            .await?
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::UnexpectedEof))
            .with_context(|| {
                format!("{} acp closed its connection", self.provider.command_name())
            })?;
        let msg: Value = serde_json::from_str(&line).context("invalid ACP message")?;
        if is_native_compaction_update(&msg) {
            self.native_compaction = true;
        }
        Ok(msg)
    }
    async fn unsupported(&mut self, id: &Value) -> Result<()> {
        self.send(json!({"id":id,"error":{"code":-32601,"message":"Unsupported ACP request"}}))
            .await
    }
    async fn reply_dialog(
        &mut self,
        dialog: &AcpDialog,
        value: Value,
        result: &mut Outcome,
        host: &mut impl Host,
    ) -> Result<()> {
        if dialog.permission_denied(&value)
            && let Some(approval) = result.approval.as_mut()
            && !approval.review_blocked
        {
            approval.review_blocked = true;
            host.approval(approval)?;
        }
        self.send(json!({"id":dialog.id,"result":value})).await?;
        if let Some(path) = &dialog.draft {
            crate::artifacts::remove_file_if_exists(path)?;
        }
        Ok(())
    }
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(30), async {
            let id = self.start(method, params).await?;
            loop {
                let msg = self.read().await?;
                if msg.get("method").is_none() && msg["id"] == id {
                    return response(&msg, method, self.provider);
                }
                if msg.get("method").is_some() && msg.get("id").is_some() {
                    self.unsupported(&msg["id"]).await?;
                } else if msg["method"] == "session/update"
                    && let Some(id) = msg["params"]["sessionId"].as_str()
                {
                    self.setup.entry(id.to_owned()).or_default().observe(
                        self.provider,
                        method,
                        &msg["params"],
                    )?;
                }
            }
        })
        .await
        .with_context(|| {
            format!(
                "{} acp timed out during {method}",
                self.provider.command_name()
            )
        })?
    }

    fn apply_config_update(
        &mut self,
        session: &mut Session,
        updated: &Value,
        mode_updates: &mut Vec<modes::ModeUpdate>,
    ) -> bool {
        let mut updates = self.setup.remove(&session.session_id).unwrap_or_default();
        mode_updates.append(&mut updates.modes);
        mode_updates.extend(modes::ModeUpdate::from_reply(updated));
        updates.apply(session, updated)
    }

    #[cfg(test)]
    async fn configure_opencode_session(
        &mut self,
        turn: &Turn<'_>,
        session: &mut Session,
        mode_updates: &mut Vec<modes::ModeUpdate>,
    ) -> Result<bool> {
        self.configure_opencode_selection(
            turn.options.model.as_deref(),
            turn.options.effort.as_deref(),
            session,
            mode_updates,
        )
        .await
    }

    async fn configure_opencode_selection(
        &mut self,
        requested_model: Option<&str>,
        requested_effort: Option<&str>,
        session: &mut Session,
        mode_updates: &mut Vec<modes::ModeUpdate>,
    ) -> Result<bool> {
        let mut changed = false;
        // Changing the model replaces the advertised variants. Resolve each
        // selection against the latest session and require confirmation.
        for (category, label, requested) in [
            ("model", "model", requested_model),
            ("thought_level", "effort", requested_effort),
        ] {
            let requested = requested.map(str::trim).filter(|s| !s.is_empty());
            let (option, chosen, selection) = if category == "model" {
                let option = session
                    .config_option(category)
                    .context("OpenCode session does not advertise a model selector")?;
                let offered = select_options(option);
                let model = if let Some(requested) = requested {
                    if requested.contains('/')
                        || offered
                            .iter()
                            .any(|choice| choice["value"].as_str() == Some(requested))
                    {
                        requested.to_owned()
                    } else {
                        let mut matches = offered.iter().copied().filter(|choice| {
                            choice_matches(choice, |value| value.eq_ignore_ascii_case(requested))
                        });
                        match (matches.next(), matches.next()) {
                            (Some(choice), None) => {
                                choice["value"].as_str().unwrap_or(requested).to_owned()
                            }
                            _ => requested.to_owned(),
                        }
                    }
                } else {
                    option["currentValue"]
                        .as_str()
                        .filter(|model| !model.trim().is_empty())
                        .context(
                            "OpenCode session has no selected model; select one in the composer or Settings before submission",
                        )?
                        .to_owned()
                };
                let deepseek = if model.contains("deepseek-v4.1-flash") {
                    " DeepSeek Flash requires Global in the OpenCode workspace privacy region settings."
                } else {
                    ""
                };
                ensure!(
                    offered
                        .iter()
                        .any(|choice| choice["value"].as_str() == Some(model.as_str())),
                    "OpenCode model '{model}' is unavailable. Offered models: {}. Change the model in the composer or Settings.{deepseek}",
                    offered_choices(option)
                );
                (option, json!(model), format!("model '{model}'"))
            } else {
                let Some(effort) = requested else { continue };
                if effort.eq_ignore_ascii_case("default")
                    && session.config_option(category).is_none()
                {
                    continue;
                }
                let model = session.current_value("model").unwrap_or_default();
                let option = session.config_option(category).with_context(|| {
                    format!(
                        "OpenCode model '{model}' does not offer effort '{effort}'. Change the effort in the composer or Settings."
                    )
                })?;
                let choice = select_options(option).into_iter()
                    .find(|choice| choice_matches(choice, |value| value.eq_ignore_ascii_case(effort)))
                    .with_context(|| format!(
                        "OpenCode model '{model}' does not offer effort '{effort}'. Offered variants: {}. Change the effort in the composer or Settings.",
                        offered_choices(option)
                    ))?;
                (
                    option,
                    choice["value"].clone(),
                    format!("effort '{effort}' for model '{model}'"),
                )
            };
            if option["currentValue"] == chosen {
                continue;
            }
            let updated = self
                .call(
                    "session/set_config_option",
                    json!({
                        "sessionId": session.session_id,
                        "configId": option["id"],
                        "value": chosen,
                    }),
                )
                .await
                .with_context(|| format!("selecting OpenCode {selection}"))?;
            changed |= self.apply_config_update(session, &updated, mode_updates);
            let after = session.config_option(category).with_context(|| {
                format!("OpenCode session omitted its {label} selector after selection")
            })?;
            ensure!(
                after["currentValue"] == chosen,
                "OpenCode did not confirm {selection} before submission. Change the model or effort in the composer or Settings."
            );
        }
        Ok(changed)
    }

    async fn open(
        &mut self,
        turn: &Turn<'_>,
        host: &mut impl Host,
    ) -> Result<(Session, bool, Resolution)> {
        let provider = self.provider;
        let init = self
            .call(
                "initialize",
                if provider == Provider::Copilot {
                    copilot::init_params(host.interactive())
                } else {
                    json!({
                        "protocolVersion": 1,
                        "clientInfo": {"name": "Forgra", "version": env!("CARGO_PKG_VERSION")},
                        "clientCapabilities": {
                            "elicitation": {"form": {}},
                            "session": {"compaction": {}}
                        }
                    })
                },
            )
            .await?;
        ensure!(
            init["protocolVersion"] == 1,
            "{} must support ACP v1",
            provider.command_name()
        );
        if provider == Provider::Copilot {
            copilot::handshake(&init)?;
        }
        self.native_compaction |= antigravity_compaction::agent_advertises_compaction(&init);
        let caps = &init["agentCapabilities"];
        self.steering = provider != Provider::Claude
            && (init["_meta"]["steering"]["supported"] == true
                || caps["_meta"]["steering"]["supported"] == true);
        self.embedded = caps["promptCapabilities"]["embeddedContext"] == true;
        let mut params = json!({"cwd":turn.cwd,"mcpServers":[]});
        if provider == Provider::OpenCode
            && caps["sessionCapabilities"]["additionalDirectories"].is_object()
        {
            params["additionalDirectories"] = json!([]);
        }
        let mut prior = turn
            .session_file
            .filter(|_| turn.resume)
            .map(read_json::<Session>)
            .transpose()?;
        let mut posture = (provider == Provider::Copilot).then(|| copilot::posture(turn));
        let new_session = prior.is_none();
        let (id, config) = if let Some(prior) = &prior {
            prior.ensure_settled()?;
            ensure!(
                prior.provider() == provider,
                "{} ACP session belongs to a {} provider; start a fresh session in the same workspace",
                provider.display_name(),
                prior.provider().display_name()
            );
            ensure!(
                prior.cwd == turn.cwd,
                "ACP session belongs to {}; retry explicitly in the restored workspace",
                prior.cwd
            );
            if let (Some(next), Some(saved)) = (&mut posture, &prior.copilot) {
                next.totals = saved.totals.clone();
            }
            ensure!(
                prior.copilot == posture,
                "Copilot permission posture changed. Start a fresh session"
            );
            params["sessionId"] = json!(prior.session_id);
            let method = if provider != Provider::Copilot
                && caps
                    .pointer("/sessionCapabilities/resume")
                    .is_some_and(Value::is_object)
            {
                "session/resume"
            } else if caps["loadSession"] == true {
                "session/load"
            } else {
                bail!(
                    "{} cannot reopen the saved ACP session",
                    provider.command_name()
                )
            };
            let config = self.call(method, params).await.with_context(|| {
                format!(
                    "reopening ACP session {}. Use /fresh in chat or task retry-step in a workflow to continue from saved work",
                    prior.session_id
                )
            })?;
            ensure!(
                config["sessionId"]
                    .as_str()
                    .is_none_or(|id| id == prior.session_id),
                "{} reopened a different session",
                provider.command_name()
            );
            ensure!(
                config.get("cwd").is_none_or(|cwd| cwd == turn.cwd.as_str()),
                "{} reopened a different workspace",
                provider.command_name()
            );
            (prior.session_id.clone(), config)
        } else {
            let config = self.call("session/new", params).await?;
            let id = config["sessionId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .with_context(|| format!("{} omitted its session ID", provider.command_name()))?
                .to_owned();
            (id, config)
        };
        ensure!(
            config.get("cwd").is_none_or(|v| v == turn.cwd.as_str()),
            "ACP returned a different workspace"
        );
        let images = caps.pointer("/promptCapabilities/image") == Some(&Value::Bool(true));
        let mut opening = self.setup.remove(&id).unwrap_or_default();
        if let Some(state) = &posture {
            copilot::validate_setup(&config, &opening, state.full_access)?;
        }
        let mut mode_updates = std::mem::take(&mut opening.modes);
        let mut session = Session {
            provider: Some(provider.harness_kind()),
            last_session_usd: prior.as_ref().map_or(Some(0.0), |s| s.last_session_usd),
            opencode_context: prior
                .as_ref()
                .filter(|_| provider == Provider::OpenCode)
                .and_then(|s| s.opencode_context.clone()),
            completed_compaction_ids: prior
                .as_mut()
                .map(|s| std::mem::take(&mut s.completed_compaction_ids))
                .unwrap_or_default(),
            session_id: id,
            cwd: turn.cwd.to_owned(),
            images: Some(images),
            commands: Value::Null,
            config: if provider == Provider::OpenCode {
                prior
                    .as_ref()
                    .map(|session| session.config.clone())
                    .filter(|config| !config.is_null())
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            },
            copilot: posture,
            writable_agent: prior.as_ref().and_then(|s| s.writable_agent.clone()),
        };
        let mut config_changed = opening.apply(&mut session, &config);
        if provider != Provider::OpenCode
            && prior
                .as_ref()
                .is_some_and(|session| session.opencode_context.is_some())
        {
            config_changed = true;
        }
        // Copilot may still be showing an unconfirmed default selection. Keep the
        // previous session intact if configuring a replacement fails.
        if new_session
            && provider != Provider::Copilot
            && let Some(path) = turn.session_file
        {
            write_json(path, &session)?;
        }
        if provider == Provider::Copilot {
            self.configure_copilot(turn, &mut session, prior.as_ref())
                .await?;
            config_changed = true;
        } else if provider == Provider::Antigravity {
            let saved_model = prior.as_ref().and_then(|s| s.current_value("model"));
            let saved_effort = prior
                .as_ref()
                .filter(|s| !s.changes_model(turn.options.model.as_deref()))
                .and_then(|s| {
                    s.current_choice("model")
                        .and_then(|(id, name)| model_choice(id, name).1)
                        .or_else(|| s.current_value("thought_level"))
                });
            let mut prefer_neon_high = false;
            let (model, effort) = session.provider_model_selection(
                turn.options.model.as_deref().or(saved_model),
                turn.options.effort.as_deref().or(saved_effort),
                new_session && !host.provider_defaults(),
            )?;
            for (category, explicit) in [
                ("model", model.as_deref()),
                ("thought_level", effort.as_deref()),
            ] {
                let preference = match category {
                    "thought_level" if prefer_neon_high => Some(ANTIGRAVITY_DEFAULT_EFFORT),
                    _ => None,
                };
                let Some(value) = explicit.or(preference) else {
                    continue;
                };
                let selection = if let Some(option) = session.config_option(category) {
                    let choices = select_options(option);
                    let chosen = choices
                        .iter()
                        .copied()
                        .find(|choice| choice["value"] == value)
                        .or_else(|| {
                            choices.iter().copied().find(|choice| {
                                choice_matches(choice, |name| name.eq_ignore_ascii_case(value))
                            })
                        });
                    let Some(chosen) = chosen else {
                        if explicit.is_none() {
                            continue;
                        }
                        if category == "thought_level" {
                            return Err(crate::harness_adapters::EffortUnavailableError::new(
                                provider.harness_kind(),
                                turn.options.model.clone(),
                                value.to_owned(),
                                format!(
                                    "ACP {category} selection '{value}' is unavailable. Offered choices: {}. Change the model or effort in the composer or Settings.",
                                    option["options"]
                                ),
                            )
                            .into());
                        }
                        bail!(
                            "ACP {category} selection '{value}' is unavailable. Offered choices: {}. Change the model or effort in the composer or Settings.",
                            option["options"]
                        );
                    };
                    if category == "model" {
                        let id = chosen["value"].as_str().unwrap_or_default();
                        let (name, variant) =
                            model_choice(id, chosen["name"].as_str().unwrap_or(id));
                        prefer_neon_high = new_session
                            && variant.is_none()
                            && (is_antigravity_default_model(name)
                                || is_antigravity_default_model(id));
                    }
                    if chosen["value"] == option["currentValue"] {
                        continue;
                    }
                    json!({"sessionId": session.session_id, "configId": option["id"], "value": chosen["value"]})
                } else if explicit.is_some() {
                    bail!(
                        "ACP session does not offer {category} '{value}'. Change the model or effort in the composer or Settings."
                    );
                } else {
                    continue;
                };
                let requested = selection["value"].clone();
                let updated = self.call("session/set_config_option", selection).await?;
                // Empty acknowledgements are supported. A returned configuration
                // or session notification must agree with the requested choice.
                let reported = updated["configOptions"].is_array()
                    || self
                        .setup
                        .get(&session.session_id)
                        .is_some_and(|updates| updates.config.is_some());
                config_changed |=
                    self.apply_config_update(&mut session, &updated, &mut mode_updates);
                if reported && explicit.is_some() {
                    ensure!(
                        session
                            .config_option(category)
                            .is_some_and(|option| option["currentValue"] == requested),
                        "Antigravity did not confirm {category} '{value}' for model '{}' and effort '{}'. Change the model or effort in the composer or Settings.",
                        turn.options
                            .model
                            .as_deref()
                            .or(model.as_deref())
                            .unwrap_or("Automatic"),
                        turn.options
                            .effort
                            .as_deref()
                            .or(effort.as_deref())
                            .unwrap_or("Default"),
                    );
                }
            }
        }
        // ACP may advertise commands immediately after the resume response.
        if (host.is_compaction()
            || (matches!(provider, Provider::OpenCode | Provider::Claude)
                && turn.prompt.starts_with("/provider ")))
            && session.commands.is_null()
        {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while session.commands.is_null() {
                let Ok(message) = tokio::time::timeout_at(deadline, self.read()).await else {
                    break;
                };
                let message = message?;
                if message.get("method").is_some() && message.get("id").is_some() {
                    self.unsupported(&message["id"]).await?;
                } else if message["method"] == "session/update"
                    && message["params"]["sessionId"] == session.session_id
                {
                    let mut updates = SetupUpdates::default();
                    updates.observe(provider, "session/resume", &message["params"])?;
                    mode_updates.append(&mut updates.modes);
                    config_changed |= updates.apply(&mut session, &Value::Null);
                }
            }
        }
        let approval = self
            .configure_mode(turn, &mut session, &config, &mode_updates)
            .await?;
        if provider == Provider::OpenCode {
            let model = &turn.options.model;
            let effort = turn.options.effort.clone().or_else(|| {
                if session.changes_model(model.as_deref()) {
                    Some("default".into())
                } else {
                    None
                }
            });
            // Agent selection can replace the advertised model and variant.
            // Resolve and confirm them only after the final agent is selected.
            config_changed |= self
                .configure_opencode_selection(
                    model.as_deref(),
                    effort.as_deref(),
                    &mut session,
                    &mut mode_updates,
                )
                .await?;
            ensure!(
                session.current_value("mode") == Some(approval.provider_setting.as_str()),
                "OpenCode changed its primary agent during model configuration"
            );
            if session.opencode_context.is_some()
                && !session.opencode_context_matches_current_model()
            {
                session.opencode_context = None;
                config_changed = true;
            }
        }
        let mut watcher = antigravity_compaction::Watcher::new(
            provider,
            turn.environment,
            &session.session_id,
            self.native_compaction,
        );
        for id in watcher.seed_baseline().await {
            config_changed |= session.completed_compaction_ids.insert(id);
        }
        self.compaction_watcher = watcher;
        if provider == Provider::OpenCode && !turn.read_only {
            host.opencode_writable_warning()?;
        }
        host.approval(&approval)?;
        if approval.effective.is_provider_auto() || approval.reason.is_some() {
            host.event(TranscriptEvent::tool_output(
                Some("approval".into()),
                Some(provider.command_name().into()),
                approval.notice_for_provider(true, provider.display_name()),
            ))?;
        }
        if config_changed || !new_session || session.config_option("mode").is_some() {
            save_session(turn, host, &session)?;
        } else {
            host.session(&session)?;
        }
        let image_cap = session.images == Some(true);
        Ok((session, image_cap, approval))
    }
}

fn offered_choices(option: &Value) -> String {
    let values = select_options(option)
        .into_iter()
        .filter_map(|choice| {
            choice["value"]
                .as_str()
                .map(|value| match choice["name"].as_str() {
                    Some(name) if name != value => format!("{value} ({name})"),
                    _ => value.to_owned(),
                })
        })
        .collect::<Vec<_>>();
    if values.is_empty() {
        "none".to_owned()
    } else {
        values.join(", ")
    }
}

fn response(msg: &Value, method: &str, provider: Provider) -> Result<Value> {
    if let Some(error) = msg.get("error") {
        let message = error["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if provider == Provider::Copilot
            && ["organization", "policy", "forbidden", "not authorized"]
                .iter()
                .any(|s| message.contains(s))
        {
            bail!("Copilot access restricted by organization or provider policy");
        }
        if is_auth_error(error) {
            match provider {
                Provider::Claude => {
                    bail!("Claude Code authentication required. Run `claude auth login`")
                }
                Provider::Antigravity => {
                    bail!("Antigravity authentication required. Sign in using agy acp --login");
                }
                Provider::Copilot => bail!(
                    "Copilot authentication required. Run copilot login or configure a native model provider"
                ),
                Provider::OpenCode => {
                    bail!(
                        "OpenCode authentication required. Run `opencode auth login` in the terminal"
                    );
                }
            }
        }
        if provider == Provider::Antigravity
            && method == "session/prompt"
            && let Some(details) = error["message"]
                .as_str()
                .and_then(crate::rate_limits::antigravity_quota_banner_details)
        {
            let mut scrubbed = error.clone();
            crate::log_redaction::scrub_payload(&mut scrubbed, true);
            let context = format!(
                "{} {method}: {}",
                provider.command_name(),
                crate::log_redaction::redact_secrets(&scrubbed.to_string())
            );
            return Err(
                anyhow::anyhow!(crate::rate_limits::AntigravityQuotaBannerStop::new(details))
                    .context(context),
            );
        }
        let mut error = error.clone();
        crate::log_redaction::scrub_payload(&mut error, true);
        bail!(
            "{} {method}: {}",
            provider.command_name(),
            crate::log_redaction::redact_secrets(&error.to_string())
        );
    }
    msg.get("result")
        .cloned()
        .context("ACP response omitted result")
}
fn save_session(turn: &Turn<'_>, host: &mut impl Host, session: &Session) -> Result<()> {
    if let Some(path) = turn.session_file {
        write_json(path, session)?;
    }
    host.session(session)
}

fn invalidate_balance(turn: &Turn<'_>, host: &mut impl Host, session: &mut Session) -> Result<()> {
    // Once a prompt is sent, a later turn cannot attribute the gap from this balance.
    if session.last_session_usd.take().is_some() {
        save_session(turn, host, session)?;
    }
    Ok(())
}

// Ask can fall back to saved context only before sending the prompt. Keep the
// opened session with its connection so submission never needs to reopen it.
pub(crate) struct Prepared {
    client: Connection,
    opened: (Session, bool, Resolution),
}

pub(crate) async fn prepare(turn: Turn<'_>, host: &mut impl Host) -> Result<Box<Prepared>> {
    let mut client = Connection::spawn(&turn, host).await?;
    let opened = client.open(&turn, host).await?;
    Ok(Box::new(Prepared { client, opened }))
}

pub(crate) async fn run(
    turn: Turn<'_>,
    host: &mut impl Host,
    timeout: Duration,
) -> Result<Outcome> {
    run_prepared(turn, host, timeout, None).await
}

pub(crate) async fn run_prepared(
    turn: Turn<'_>,
    host: &mut impl Host,
    timeout: Duration,
    prepared: Option<Box<Prepared>>,
) -> Result<Outcome> {
    let (mut client, opened) = match prepared {
        Some(prepared) => (prepared.client, Some(prepared.opened)),
        None => (Connection::spawn(&turn, host).await?, None),
    };
    let result = run_connected_with_session(&mut client, turn, host, timeout, opened).await;
    let _ = client.input.shutdown().await;
    if let Some(process) = client.process.as_mut()
        && matches!(
            tokio::time::timeout(Duration::from_secs(2), process.child.wait()).await,
            Ok(Ok(_))
        )
    {
        process.tree.root_exited()?;
    }
    result
}

#[derive(Default)]
struct AgentMessage {
    key: Option<String>,
    // Byte lengths in the extracted handoff and the redacted transcript.
    published: Option<(usize, usize)>,
    // Measuring a direct block can extract destinations in an open paragraph.
    // Publish those receipts only when the paragraph closes.
    deferred: Vec<TranscriptEvent>,
    deferred_until: usize,
    direct: Vec<(uuid::Uuid, usize, usize)>,
}

impl AgentMessage {
    fn key(&mut self) -> &str {
        self.key
            .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
    }

    fn image_offset(
        &mut self,
        store: &crate::tui::image_history::ImageStore,
        body: &str,
        pending: &str,
        format: Option<crate::workflows::types::StepArtifactFormat>,
    ) -> usize {
        let redact = crate::log_redaction::redact_secrets;
        if format != Some(crate::workflows::types::StepArtifactFormat::Json)
            && body.len() <= crate::tui::image_history::MAX_STREAM_BYTES
            && body.contains("![")
            && (pending.contains("![") || pending.contains("]:"))
        {
            let capture = store.capture_markdown(self.key().to_owned(), body, Some(redact));
            if !capture.events.is_empty() {
                self.deferred_until = body.len();
                self.deferred.extend(capture.events);
            }
            return redact(&capture.text).len();
        }
        match self.published {
            Some((_, length)) => length + redact(pending).len(),
            None => redact(body).len(),
        }
    }

    fn chunk(
        &mut self,
        host: &mut impl Host,
        pending: &mut String,
        body: &str,
        text: &str,
    ) -> Result<()> {
        if self.published.is_some() {
            pending.push_str(text);
        } else {
            emit_agent_chunk(host, pending, text)?;
        }
        if !text.contains('\n')
            || host.workflow_output() == Some(crate::workflows::types::StepArtifactFormat::Json)
            || !body.contains("![")
        {
            return Ok(());
        }
        let plan = host
            .workflow_output()
            .and_then(|_| body.trim_start().strip_prefix("<forgra_plan>"));
        if let Some(store) = host.images()
            && let Some((end, capture)) = store.completed_blocks(
                self.deferred_until,
                self.key(),
                plan.unwrap_or(body),
                Some(crate::log_redaction::redact_secrets),
            )
        {
            let raw_start = body.len() - pending.len();
            let start = self.published.map_or(raw_start, |(length, _)| length);
            // Agent text is append-only. Hold receipts with the text while
            // destinations or replacement spans can still change. A later
            // capture reuses these IDs without issuing another receipt.
            self.deferred.extend(capture.events);
            if plan.is_none()
                && !capture.unresolved_images
                && !capture.text.contains("[image omitted]")
                && end > raw_start
                && let Some(retained) = capture.text.get(start..)
            {
                let safe = crate::log_redaction::redact_secrets(retained);
                let length = self.published.map_or_else(
                    || crate::log_redaction::redact_secrets(&body[..raw_start]).len(),
                    |(_, length)| length,
                ) + safe.len();
                if !safe.is_empty() {
                    host.event(TranscriptEvent::agent(safe))?;
                }
                pending.drain(..end - raw_start);
                self.published = Some((capture.text.len(), length));
                for event in self.deferred.drain(..) {
                    host.event(event)?;
                }
            }
        }
        Ok(())
    }
}

fn complete_agent(
    message: &mut AgentMessage,
    host: &mut impl Host,
    pending: &mut String,
    body: &mut String,
    final_answer: bool,
) -> Result<()> {
    if (!pending.is_empty() || message.published.is_some())
        && body.contains("![")
        && (!final_answer
            || host.workflow_output() != Some(crate::workflows::types::StepArtifactFormat::Json))
        && let Some(store) = host.images()
    {
        let prefix = body
            .strip_suffix(pending.as_str())
            .context("Unexpected ACP message boundary")?;
        let prefix = message.published.take().map_or_else(
            || crate::log_redaction::scrub_images(prefix).len(),
            |(length, _)| length,
        );
        let plan = host.workflow_output().and_then(|_| {
            body.trim()
                .strip_prefix("<forgra_plan>")?
                .strip_suffix("</forgra_plan>")
        });
        let mut capture = store.capture_markdown(
            message.key().to_owned(),
            plan.unwrap_or(body),
            Some(crate::log_redaction::redact_secrets),
        );
        let start = if let Some(plan) = plan {
            let start = body.len() - body.trim_start().len() + "<forgra_plan>".len();
            capture.text = format!(
                "{}{}{}",
                &body[..start],
                capture.text,
                &body[start + plan.len()..]
            );
            start
        } else {
            0
        };
        let changes = message
            .direct
            .drain(..)
            .filter_map(|(id, raw, initial)| {
                let offset = capture.retained_offset(body, raw, start);
                (offset != initial).then_some((id, offset))
            })
            .collect();
        store.reposition(changes);
        *pending = capture
            .text
            .get(prefix..)
            .context("Invalid ACP image offset")?
            .to_owned();
        // Classify Plan questions from the same retained Markdown that
        // went to the transcript. JSON still goes untouched to validation.
        if host.workflow_output() != Some(crate::workflows::types::StepArtifactFormat::Json) {
            *body = capture.text;
        }
        flush_agent_text(host, pending)?;
        for event in message.deferred.drain(..).chain(capture.events) {
            host.event(event)?;
        }
        return Ok(());
    }
    flush_agent_text(host, pending)
}

fn flush_agent_text(host: &mut impl Host, pending: &mut String) -> Result<()> {
    if !pending.is_empty() {
        host.event(TranscriptEvent::agent(
            crate::log_redaction::redact_secrets(pending),
        ))?;
        pending.clear();
    }
    Ok(())
}

pub(super) fn emit_agent_chunk(
    host: &mut impl Host,
    pending: &mut String,
    text: &str,
) -> Result<()> {
    let previous = pending.len();
    pending.push_str(text);
    // A reference definition can precede the image. Keep either marker
    // through completion, even when the provider split it between chunks.
    if let Some(end) = text.rfind('\n')
        && !pending.trim_start().starts_with('{')
        && !pending.contains("![")
        && !pending.contains("]:")
        && !pending
            .as_bytes()
            .windows(5)
            .any(|s| s.eq_ignore_ascii_case(b"data:"))
    {
        pending.truncate(previous + end + 1);
        flush_agent_text(host, pending)?;
        pending.push_str(&text[end + 1..]);
    }
    Ok(())
}

#[cfg(test)]
async fn run_connected<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin>(
    client: &mut Connection<W, R>,
    turn: Turn<'_>,
    host: &mut impl Host,
    timeout: Duration,
) -> Result<Outcome> {
    run_connected_with_session(client, turn, host, timeout, None).await
}

async fn run_connected_with_session<
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
>(
    client: &mut Connection<W, R>,
    turn: Turn<'_>,
    host: &mut impl Host,
    timeout: Duration,
    opened: Option<(Session, bool, Resolution)>,
) -> Result<Outcome> {
    let mut pending_text = String::new();
    let provider = client.provider;
    let deadline = (!timeout.is_zero()).then(|| tokio::time::Instant::now() + timeout);
    let prompt = run_prompt(client, turn, &mut pending_text, host, opened, deadline);
    let result = if let Some(deadline) = deadline {
        tokio::time::timeout_at(deadline, prompt)
            .await
            .with_context(|| format!("{} ACP step timed out", provider.display_name()))
            .and_then(|r| r)
    } else {
        prompt.await
    };
    if provider == Provider::OpenCode {
        host.progress(crate::agent_progress::Update::ProviderNotice(None));
    }
    flush_agent_text(host, &mut pending_text)?;
    result
}

pub(crate) fn parse_json_output(text: &str) -> Option<Value> {
    let text = blank_json_fence_lines(text)?;
    last_complete_json_value(&text)
}

fn blank_json_fence_lines(text: &str) -> Option<String> {
    let mut blanked = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for line in text.lines() {
        if let Some((indent, marker, run, rest)) = fence_candidate(line) {
            if indent > 3 {
                return None;
            }
            match fence {
                None => {
                    if !is_json_fence_opening(rest) {
                        return None;
                    }
                    fence = Some((marker, run));
                }
                Some((opening_marker, opening_run)) => {
                    if marker != opening_marker
                        || run < opening_run
                        || !rest.bytes().all(|b| b == b' ' || b == b'\t')
                    {
                        return None;
                    }
                    fence = None;
                }
            }
            blanked.push('\n');
            continue;
        }
        blanked.push_str(line);
        blanked.push('\n');
    }
    if fence.is_some() {
        return None;
    }
    Some(blanked)
}

fn fence_candidate(line: &str) -> Option<(usize, u8, usize, &str)> {
    let bytes = line.as_bytes();
    let mut start = 0;
    while start < bytes.len() && bytes[start] == b' ' {
        start += 1;
    }
    if start >= bytes.len() || (bytes[start] != b'`' && bytes[start] != b'~') {
        return None;
    }
    let marker = bytes[start];
    let mut end = start;
    while end < bytes.len() && bytes[end] == marker {
        end += 1;
    }
    if end - start < 3 {
        return None;
    }
    Some((start, marker, end - start, &line[end..]))
}

fn is_json_fence_opening(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t']);
    let Some(label) = rest.get(..4) else {
        return false;
    };
    label.eq_ignore_ascii_case("json") && rest[4..].bytes().all(|b| b == b' ' || b == b'\t')
}

fn last_complete_json_value(text: &str) -> Option<Value> {
    let mut last = None;
    for value in serde_json::Deserializer::from_str(text).into_iter::<Value>() {
        last = Some(value.ok()?);
    }
    last
}

fn prompt_blocks(text: &str, images: &[HarnessImageAttachment]) -> Result<Vec<Value>> {
    let mut prompt = vec![json!({"type":"text","text":text})];
    for image in images {
        let bytes = std::fs::read(&image.path)
            .with_context(|| format!("reading image attachment {}", image.path))?;
        prompt.push(image_block(&image.mime_type, &bytes));
    }
    Ok(prompt)
}

fn image_block(mime: &str, bytes: &[u8]) -> Value {
    json!({"type":"image","mimeType":mime,"data":STANDARD.encode(bytes)})
}

fn current_prompt_update(update: &Value, outstanding: &BTreeMap<u64, PromptKind>) -> bool {
    !outstanding.is_empty()
        && update
            .get("promptId")
            .is_none_or(|id| id.as_u64().is_some_and(|id| outstanding.contains_key(&id)))
}

fn explicit_prompt_id(values: &[&Value]) -> Option<u64> {
    values
        .iter()
        .find_map(|v| v.get("promptId").and_then(Value::as_u64))
}

fn is_auth_error(error: &Value) -> bool {
    error["code"] == -32000
        || error["message"]
            .as_str()
            .is_some_and(|m| m.to_ascii_lowercase().contains("authentication required"))
}

fn is_fatal_steer_error(msg: &Value, error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::rate_limits::AntigravityQuotaBannerStop>()
            .is_some()
    }) || is_auth_error(&msg["error"])
}

async fn finish_steer<H: Host>(
    workflow: &mut Option<crate::workflow_steering::Turn>,
    host: &mut H,
    submission: uuid::Uuid,
    state: Delivery,
) -> Result<()> {
    if let Some(active) = workflow.as_mut() {
        active.finish(submission, state);
    } else {
        host.delivery(submission, state).await?;
    }
    Ok(())
}

async fn note_steer_activity<H: Host>(
    steering_rpc: bool,
    post_completion_activity: &mut bool,
    steers: &mut BTreeMap<u64, uuid::Uuid>,
    outstanding_prompts: &BTreeMap<u64, PromptKind>,
    workflow: &mut Option<crate::workflow_steering::Turn>,
    host: &mut H,
    prompt_id: Option<u64>,
) -> Result<()> {
    if steering_rpc {
        return Ok(());
    }
    *post_completion_activity = true;
    let target = match prompt_id {
        Some(pid) => Some(pid),
        None if outstanding_prompts.len() == 1 => outstanding_prompts
            .iter()
            .next()
            .filter(|(_, kind)| **kind == PromptKind::Steer)
            .map(|(&pid, _)| pid),
        None => None,
    };
    if let Some(submission) = target.and_then(|pid| steers.remove(&pid)) {
        finish_steer(workflow, host, submission, Delivery::Accepted).await?;
    }
    Ok(())
}

fn record_opencode_context(
    session: &mut Session,
    update: &Value,
) -> Option<(bool, crate::agent_progress::Context)> {
    if session.provider() != Provider::OpenCode {
        return None;
    }
    let snapshot = opencode_context_snapshot(session, update)?;
    let context = crate::agent_progress::Context {
        used: snapshot.used,
        capacity: snapshot.capacity,
    };
    let changed = session.opencode_context.as_ref() != Some(&snapshot);
    if changed {
        session.opencode_context = Some(snapshot);
    }
    Some((changed, context))
}

fn is_opencode_activity(update: &Value) -> bool {
    matches!(
        update["sessionUpdate"].as_str(),
        Some(
            "agent_message_chunk"
                | "agent_thought_chunk"
                | "tool_call"
                | "tool_call_update"
                | "config_option_update"
                | "current_mode_update"
                | "plan"
                | "compaction_update"
        )
    )
}

async fn record_completed_compaction(
    id: &str,
    turn: &Turn<'_>,
    session: &mut Session,
    usage: &mut TurnUsage,
    result: &mut Outcome,
    host: &mut impl Host,
) -> Result<bool> {
    if session.completed_compaction_ids.contains(id) {
        return Ok(false);
    }
    host.progress(crate::agent_progress::Update::Context(None));

    // Leave partial lines buffered so redaction still spans message chunks.
    let item_id = format!("acp:{}", json!([session.session_id, id]));
    host.event(TranscriptEvent::context_compaction().with_item_id(Some(item_id)))?;
    usage.record_compaction();
    session.opencode_context = None;
    usage.publish(result, turn, session, host).await?;
    session.completed_compaction_ids.insert(id.to_owned());
    save_session(turn, host, session)?;
    Ok(true)
}

async fn drain_antigravity_compactions(
    watcher: &mut antigravity_compaction::Watcher,
    turn: &Turn<'_>,
    session: &mut Session,
    usage: &mut TurnUsage,
    result: &mut Outcome,
    host: &mut impl Host,
) -> Result<usize> {
    if !watcher.is_enabled() {
        return Ok(0);
    }
    let mut recorded = 0;
    for id in watcher.poll_new_ids().await {
        if record_completed_compaction(&id, turn, session, usage, result, host).await? {
            recorded += 1;
        }
    }
    Ok(recorded)
}

async fn settle_antigravity_compaction(
    watcher: &mut antigravity_compaction::Watcher,
    turn: &Turn<'_>,
    session: &mut Session,
    usage: &mut TurnUsage,
    result: &mut Outcome,
    host: &mut impl Host,
) -> Result<()> {
    if !watcher.is_enabled() || !watcher.might_exist().await {
        return Ok(());
    }
    let settle_deadline =
        tokio::time::Instant::now() + antigravity_compaction::COMPACT_SETTLE_TIMEOUT;
    loop {
        let now = tokio::time::Instant::now();
        if now >= settle_deadline {
            break;
        }
        let next = (now + antigravity_compaction::COMPACT_SETTLE_STEP).min(settle_deadline);
        tokio::select! {
            biased;
            _ = turn.cancellation.cancelled() => break,
            _ = tokio::time::sleep_until(next) => {}
        }
        if drain_antigravity_compactions(watcher, turn, session, usage, result, host).await? > 0 {
            break;
        }
    }
    Ok(())
}

async fn handle_compaction(
    message: &Value,
    outstanding: &BTreeMap<u64, PromptKind>,
    turn: &Turn<'_>,
    session: &mut Session,
    usage: &mut TurnUsage,
    result: &mut Outcome,
    host: &mut impl Host,
) -> Result<()> {
    let params = &message["params"];
    if message["method"] != "session/update"
        || message.get("id").is_some()
        || params["sessionId"] != session.session_id
    {
        return Ok(());
    }
    let update = &params["update"];
    if !current_prompt_update(update, outstanding) {
        return Ok(());
    }
    if host.is_compaction() && update["sessionUpdate"] == "compaction_update" {
        let provider = host.provider().display_name();
        match update["status"].as_str() {
            Some("failed") => bail!("{provider} compaction failed"),
            Some("cancelled" | "canceled") => bail!("{provider} compaction cancelled"),
            _ => {}
        }
    }
    let Some(id) = completed_compaction_id(update) else {
        return Ok(());
    };
    record_completed_compaction(id, turn, session, usage, result, host).await?;
    Ok(())
}

fn steering_delivery(reply: &Value, steering_rpc: bool) -> Delivery {
    if reply["error"].is_object() {
        return Delivery::rejection(&reply["error"]);
    }
    if steering_rpc {
        match reply["result"]["outcome"].as_str() {
            Some("injected") => Delivery::Accepted,
            Some("promptRequired") => Delivery::Queued,
            _ => Delivery::Unconfirmed,
        }
    } else if reply["result"]["stopReason"] == "end_turn" {
        Delivery::Accepted
    } else {
        Delivery::Unconfirmed
    }
}

async fn run_prompt<W: tokio::io::AsyncWrite + Unpin, R: tokio::io::AsyncRead + Unpin>(
    client: &mut Connection<W, R>,
    mut turn: Turn<'_>,
    pending_text: &mut String,
    host: &mut impl Host,
    opened: Option<(Session, bool, Resolution)>,
    deadline: Option<tokio::time::Instant>,
) -> Result<Outcome> {
    let provider = client.provider;
    let open_code = provider == Provider::OpenCode;
    let token = turn.cancellation.clone();
    let (mut session, image_cap, approval) = tokio::select! {
        biased;
        _ = token.cancelled() => bail!("aborted by user"),
        result = async {
            match opened {
                Some(session) => Ok(session),
                None => client.open(&turn, host).await,
            }
        } => result?,
    };
    let mut compaction_watcher = std::mem::take(&mut client.compaction_watcher);
    ensure!(
        image_cap || turn.images.is_empty(),
        "ACP session does not accept images"
    );
    let explicit = turn
        .prompt
        .strip_prefix("/provider ")
        .filter(|_| matches!(provider, Provider::OpenCode | Provider::Claude));
    if provider == Provider::Copilot {
        copilot::check_input(turn.prompt)?;
    }
    let mut prompt = prompt_blocks(turn.prompt, turn.images)?;
    if let Some(command) = explicit {
        let command = command.trim_start().trim_start_matches('/');
        let name = command
            .split_whitespace()
            .next()
            .context("Specify a provider command")?;
        ensure!(
            session.available_commands().iter().any(|(n, _)| n == name),
            "{} command '{name}' unavailable in current session",
            provider.display_name()
        );
        prompt[0]["text"] = json!(format!("/{command}"));
    }
    let resources = host.resources()?;
    ensure!(
        resources.is_empty() || (provider != Provider::Antigravity && client.embedded),
        "{} does not advertise embedded text resources",
        provider.display_name()
    );
    prompt.extend(resources);
    let mut usage = TurnUsage::new(&session, host.live_usage());
    host.before_prompt(&session).await?;
    let saved = if let Some(state) = &mut session.copilot {
        state.pending = true;
        session.last_session_usd = None;
        save_session(&turn, host, &session)
    } else {
        invalidate_balance(&turn, host, &mut session)
    };
    if let Err(error) = saved {
        // A queued correction may already have been marked dispatched by before_prompt.
        host.primary_response(Delivery::NotSent).await?;
        if let Some(state) = &mut session.copilot {
            state.pending = false;
            save_session(&turn, host, &session)?;
        }
        return Err(error);
    }
    let id = client
        .start(
            "session/prompt",
            json!({"sessionId":session.session_id,"prompt":prompt}),
        )
        .await?;
    usage.start_prompt(
        id,
        &session,
        turn.options.model.as_deref(),
        false,
        turn.prompt,
    );
    host.prompt_sent().await?;
    let mut result = Outcome {
        approval: Some(approval.clone()),
        ..Default::default()
    };
    let mut dialogs = VecDeque::<AcpDialog>::new();
    let mut pending: Option<(AcpDialog, PendingAnswer)> = None;
    let mut calls = BTreeMap::<String, Value>::new();
    let mut launches = BTreeSet::new();
    let mut assistant_message = None::<String>;
    let mut markdown = AgentMessage::default();
    let mut direct = crate::tui::image_history::DirectImages::default();
    host.progress(crate::agent_progress::Update::Reset);
    if open_code && let Some(context) = session.opencode_progress_context() {
        host.progress(crate::agent_progress::Update::Context(Some(context)));
    }
    let mut progress_model = if open_code {
        session.current_value("model").map(str::to_owned)
    } else {
        session
            .model_label(turn.options.model.as_deref())
            .map(str::to_owned)
    };
    // Only a primary (or recovery) prompt may publish a workflow endpoint.
    // An overlapping steering prompt never becomes the next destination.
    let steering_rpc = matches!(provider, Provider::OpenCode | Provider::Copilot);
    let supported = provider != Provider::Claude && (!steering_rpc || client.steering);
    let open_workflow =
        |request: Option<&crate::harness_adapters::HarnessRequest>, session: &Session, id: u64| {
            if !supported {
                return None;
            }
            crate::workflow_steering::Turn::open(
                request?,
                &session.session_id,
                &id.to_string(),
                session.current_value("model"),
                image_cap && provider != Provider::Copilot,
            )
        };
    let mut outstanding_prompts = BTreeMap::from([(id, PromptKind::Primary)]);
    let mut steers = BTreeMap::new();
    let mut post_completion_activity = false;
    let mut reset_text_on_next_chunk = false;
    let mut workflow = open_workflow(host.steering_request(), &session, id);
    let mut steering_deadline = None;
    let idle_timeout = if open_code {
        host.idle_timeout().or(Some(Duration::from_secs(600)))
    } else {
        host.idle_timeout()
    };
    let mut idle = idle::Idle::new(idle_timeout);
    let mut compaction_poll_at =
        tokio::time::Instant::now() + antigravity_compaction::POLL_INTERVAL;
    let mut retry_at: Option<tokio::time::Instant> = None;
    let mut retry_label = String::new();
    let mut next_tick = tokio::time::Instant::now();
    let mut child_tools = BTreeMap::new();
    let mut settlement_deadline: Option<tokio::time::Instant> = None;
    let mut settlement_done = false;
    loop {
        if !outstanding_prompts.is_empty()
            && let Some(active) = workflow.as_mut()
        {
            active.update_model(session.current_value("model"));
            active.pause(pending.is_some() || !dialogs.is_empty());
        }
        // Once the last RPC completes, late submissions belong to the TUI queue.
        let finished = outstanding_prompts.is_empty()
            && steers.is_empty()
            && pending.is_none()
            && dialogs.is_empty();
        if finished {
            if open_code && !settlement_done && settlement_deadline.is_none() {
                if usage.has_terminal_report() {
                    settlement_done = true;
                } else {
                    let now = tokio::time::Instant::now();
                    let budget = deadline.map_or(OPENCODE_SETTLEMENT_TIMEOUT, |end| {
                        end.saturating_duration_since(now)
                            .saturating_sub(Duration::from_millis(50))
                            .min(OPENCODE_SETTLEMENT_TIMEOUT)
                    });
                    settlement_done = budget.is_zero();
                    settlement_deadline = (!settlement_done).then_some(now + budget);
                }
            }
            complete_agent(&mut markdown, host, pending_text, &mut result.text, true)?;
            if result.text.trim().is_empty()
                && !host.is_compaction()
                && (host.workflow_output().is_none()
                    || (host.role() == Some(crate::workflows::types::HarnessRole::WorkflowAsk)
                        && host.workflow_output()
                            == Some(crate::workflows::types::StepArtifactFormat::Markdown)))
                && let Some(answer) = direct.answer()
            {
                result.text = answer;
                host.event(TranscriptEvent::agent(&result.text))?;
                if let Some(store) = host.images() {
                    store.mark_prepared();
                }
            }
            result.usage.tool_calls = calls.len() as u64;
        }
        let settling = settlement_deadline.is_some();
        if pending.is_none()
            && let Some(dialog) = dialogs.pop_front()
        {
            let answer = host.question(&dialog)?;
            pending = Some((dialog, answer));
        }
        // Only native `_session/steering` providers drain missing receipts
        // after all `session/prompt` RPCs finish; Antigravity steers run as
        // full `session/prompt` turns in `outstanding_prompts`.
        let awaiting_receipts = steering_rpc
            && workflow.is_some()
            && outstanding_prompts.is_empty()
            && !steers.is_empty()
            && pending.is_none()
            && dialogs.is_empty();
        if awaiting_receipts {
            steering_deadline
                .get_or_insert_with(|| crate::workflow_steering::receipt_deadline(deadline));
        } else {
            steering_deadline = None;
        }
        let idle_deadline = retry_at.or_else(|| idle.deadline());
        let event = tokio::select! {
            biased;
            _=token.cancelled()=>TurnEvent::Cancel,
            action = host.finish_prompt(&mut result.text), if finished && !settling => match action? {
                action @ (PromptAction::Complete | PromptAction::Pause(_)) => {
                    usage.mark_completed();
                    usage.publish(&mut result, &turn, &mut session, host).await?;
                    if let PromptAction::Pause(question) = action {
                        result.question = Some(question);
                    }
                    usage.settle_copilot(&turn, host, &mut session)?;
                    return Ok(result);
                }
                PromptAction::Continue(input, progress) => {
                    let reset = matches!(progress, crate::agent_progress::Update::Reset);
                    host.progress(progress);
                    if open_code && reset
                        && let Some(context) = session.opencode_progress_context()
                    {
                        host.progress(crate::agent_progress::Update::Context(Some(context)));
                    }
                    settlement_done = false;
                    settlement_deadline = None;
                    result.text.clear();
                    markdown = AgentMessage::default();
                    direct = Default::default();
                    assistant_message = None;
                    post_completion_activity = false;
                    reset_text_on_next_chunk = false;
                    TurnEvent::Prompt(PromptKind::Primary, input,None)
                }
            },
            answer=async{pending.as_mut().expect("pending dialog").1.as_mut().await},if pending.is_some()=>TurnEvent::Answer(answer?),
            _ = async { tokio::time::sleep_until(steering_deadline.unwrap()).await }, if steering_deadline.is_some() => TurnEvent::SteeringTimeout,
            input = async { turn.steer.as_mut().expect("steer channel").recv().await },
                if !outstanding_prompts.is_empty() && turn.steer.is_some() && pending.is_none() && dialogs.is_empty() => {
                    let Some(input) = input else {
                        turn.steer = None;
                        continue;
                    };
                    if provider == Provider::Copilot && copilot::check_input(&input.prompt).is_err() {
                        host.delivery(input.id, Delivery::NotSent).await?;
                        continue;
                    }
                    if provider == Provider::Claude
                        || (steering_rpc && !client.steering)
                        || (provider == Provider::Copilot && !input.images.is_empty())
                    {
                        host.delivery(input.id, Delivery::Queued).await?;
                        continue;
                    }
                    if !input.images.is_empty() && !image_cap {
                        host.delivery(input.id, Delivery::NotSent).await?;
                        continue;
                    }
                    let Ok(blocks) = prompt_blocks(&input.prompt, &input.images) else {
                        host.delivery(input.id, Delivery::NotSent).await?;
                        continue;
                    };
                    TurnEvent::Prompt(PromptKind::Steer, input.prompt, Some((input.id, blocks)))
                },
            _=tokio::time::sleep_until(next_tick), if retry_at.is_some() && !finished=>{
                let at=retry_at.unwrap();
                if at<=tokio::time::Instant::now(){retry_at=None;idle.restart(at, host);host.progress(crate::agent_progress::Update::ProviderNotice(None));}
                else{
                    host.progress(crate::agent_progress::Update::ProviderNotice(Some(format!("Retry in {}s · {retry_label}",at.saturating_duration_since(tokio::time::Instant::now()).as_secs()+1))));
                    next_tick=(tokio::time::Instant::now()+Duration::from_secs(1)).min(at);
                }
                continue;
            }
            _=async { tokio::time::sleep_until(idle_deadline.unwrap()).await }, if !finished && !awaiting_receipts && idle_deadline.is_some() && pending.is_none() => {
                if result.approval.as_ref().is_some_and(|a| a.review_blocked) {
                    bail!(
                        "{} permission declined. Inspect the transcript before continuing",
                        provider.display_name()
                    );
                }
                if matches!(provider,Provider::OpenCode|Provider::Copilot) {
                    if let Some(at)=retry_at.take(){ idle.restart(at, host);host.progress(crate::agent_progress::Update::ProviderNotice(None)); continue; }
                    let Some(stall) = idle.warn_or_stall(host)? else { continue };
                    client.cancel_session(&session).await;
                    return Err(stall.into());
                }
                if provider == Provider::Claude {
                    client.cancel_session(&session).await;
                    bail!("Claude Code stopped responding. Inspect the interrupted turn before retrying in a fresh session.");
                }
                let continuation = idle.recover(host)?;
                TurnEvent::Prompt(PromptKind::Recovery, continuation,None)
            },
            _=async { tokio::time::sleep_until(settlement_deadline.unwrap()).await }, if settling => {
                settlement_deadline = None;
                settlement_done = true;
                continue;
            }
            msg=client.read(), if !finished || settling => match msg {
                Err(e) if (awaiting_receipts || finished && settling) && e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset)) => {
                    settlement_deadline = None;
                    settlement_done = true;
                    if awaiting_receipts {
                        TurnEvent::SteeringTimeout
                    } else {
                        continue;
                    }
                }
                result => TurnEvent::Message(result?),
            },
            _=tokio::time::sleep_until(compaction_poll_at), if compaction_watcher.is_enabled() && !outstanding_prompts.is_empty() && !finished && pending.is_none() => {
                compaction_poll_at =
                    tokio::time::Instant::now() + antigravity_compaction::POLL_INTERVAL;
                if drain_antigravity_compactions(
                    &mut compaction_watcher,
                    &turn,
                    &mut session,
                    &mut usage,
                    &mut result,
                    host,
                )
                .await?
                    > 0
                {
                    idle.ordinary_activity(host);
                }
                continue;
            }
            input = crate::workflow_steering::Turn::receive(&mut workflow),
                if !outstanding_prompts.is_empty() && workflow.is_some() && pending.is_none() && dialogs.is_empty() => {
                    let Some((id, input)) = input else {continue};
                    if provider == Provider::Copilot && copilot::check_input(&input.text).is_err() {
                        if let Some(active) = workflow.as_mut() {
                            active.finish(id, Delivery::NotSent);
                        }
                        continue;
                    }
                    let mut blocks = Vec::new();
                    if !input.text.is_empty() {
                        blocks.push(json!({"type":"text","text":input.text}));
                    }
                    blocks.extend(input.images.iter().map(|image| image_block("image/png", &image.png_bytes)));
                    TurnEvent::Prompt(PromptKind::Steer, input.text.clone(), Some((id, blocks)))
                },
        };
        match event {
            TurnEvent::Prompt(kind, input, steer) => {
                idle.prompt(kind, host);
                compaction_watcher.reset_bursts();
                settlement_done = false;
                settlement_deadline = None;
                if kind == PromptKind::Primary {
                    launches.clear();
                }
                let (submission, blocks) = match steer {
                    Some((id, blocks)) => (Some(id), blocks),
                    None => (None, prompt_blocks(&input, &[])?),
                };
                invalidate_balance(&turn, host, &mut session)?;
                if let Some(id) = submission
                    && workflow.is_none()
                {
                    host.delivery(id, Delivery::Dispatched).await?;
                }
                if let (Some(id), Some(active)) = (submission, workflow.as_mut())
                    && !active.dispatch(id)
                {
                    continue;
                }
                if kind == PromptKind::Steer && steering_rpc {
                    let Some(submission) = submission else {
                        bail!("missing ACP steering submission")
                    };
                    let params = json!({"sessionId":session.session_id,"prompt":blocks});
                    let id = client.start("_session/steering", params).await?;
                    steers.insert(id, submission);
                    continue;
                }
                if provider == Provider::Copilot {
                    copilot::check_input(&input)?;
                }
                let params = json!({"sessionId":session.session_id,"prompt":blocks});
                let id = client.start("session/prompt", params).await?;
                if let Some(submission) = submission {
                    steers.insert(id, submission);
                }
                usage.start_prompt(
                    id,
                    &session,
                    turn.options.model.as_deref(),
                    !outstanding_prompts.is_empty(),
                    &input,
                );
                if kind == PromptKind::Primary {
                    host.prompt_sent().await?;
                }
                if kind == PromptKind::Primary
                    || (kind == PromptKind::Recovery && workflow.is_none())
                {
                    workflow = open_workflow(host.steering_request(), &session, id);
                }
                outstanding_prompts.insert(id, kind);
                usage
                    .publish(&mut result, &turn, &mut session, host)
                    .await?;
            }
            TurnEvent::SteeringTimeout => {
                workflow = None;
                steering_deadline = None;
                steers.clear();
            }
            TurnEvent::Cancel => {
                if retry_at.is_some() {
                    host.progress(crate::agent_progress::Update::ProviderNotice(None));
                }
                client.cancel_session(&session).await;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while (!outstanding_prompts.is_empty() || !steers.is_empty())
                    && let Ok(Ok(message)) = tokio::time::timeout_at(deadline, client.read()).await
                {
                    if client.native_compaction {
                        compaction_watcher.disable();
                    }
                    handle_compaction(
                        &message,
                        &outstanding_prompts,
                        &turn,
                        &mut session,
                        &mut usage,
                        &mut result,
                        host,
                    )
                    .await?;
                    usage.observe_message(&message, &outstanding_prompts, &session);
                    if message.get("method").is_none()
                        && let Some(id) = message["id"].as_u64()
                    {
                        if let Some(submission) = steers.remove(&id) {
                            if let Some(active) = workflow.as_mut() {
                                active
                                    .finish(submission, steering_delivery(&message, steering_rpc));
                            } else if steering_rpc {
                                let state = if message["error"].is_object() {
                                    Delivery::rejection(&message["error"])
                                } else {
                                    Delivery::Unconfirmed
                                };
                                host.delivery(submission, state).await?;
                            }
                        }
                        outstanding_prompts.remove(&id);
                    }
                    usage
                        .publish(&mut result, &turn, &mut session, host)
                        .await?;
                }
                let _ = drain_antigravity_compactions(
                    &mut compaction_watcher,
                    &turn,
                    &mut session,
                    &mut usage,
                    &mut result,
                    host,
                )
                .await;
                bail!("aborted by user")
            }
            TurnEvent::Answer(answer) => {
                idle.restart(tokio::time::Instant::now(), host);
                let (dialog, _) = pending.take().expect("active dialog");
                match answer {
                    DialogAnswer::Reply(value) => {
                        client
                            .reply_dialog(&dialog, value, &mut result, host)
                            .await?;
                    }
                    DialogAnswer::Pause(question) => {
                        if provider == Provider::Copilot {
                            usage
                                .publish(&mut result, &turn, &mut session, host)
                                .await?;
                            usage.settle_copilot(&turn, host, &mut session)?;
                        }
                        result.question = Some(question);
                        return Ok(result);
                    }
                }
            }
            TurnEvent::Message(mut msg) => {
                if client.native_compaction {
                    compaction_watcher.disable();
                }
                if settling {
                    if open_code
                        && msg["method"] == "session/update"
                        && msg["params"]["sessionId"] == session.session_id
                    {
                        let update = &msg["params"]["update"];
                        if update["_meta"].get("opencode/child-session").is_some() {
                            if client.defer_background {
                                client.deferred.push_back(msg);
                            }
                            continue;
                        }
                        if update["sessionUpdate"] == "usage_update" {
                            if !usage.is_current_turn_update(update, &outstanding_prompts, true) {
                                if client.defer_background {
                                    client.deferred.push_back(msg);
                                }
                                continue;
                            }
                            let context = record_opencode_context(&mut session, update);
                            let context_changed =
                                context.as_ref().is_some_and(|(changed, _)| *changed);
                            let context_value = context.map(|(_, value)| value);
                            if context_changed {
                                save_session(&turn, host, &session)?;
                            }
                            let terminal = usage.observe_settlement_usage(update, &session);
                            usage
                                .publish(&mut result, &turn, &mut session, host)
                                .await?;
                            if let Some(context) = context_value {
                                host.progress(crate::agent_progress::Update::Context(Some(
                                    context,
                                )));
                            }
                            if terminal {
                                settlement_deadline = None;
                                settlement_done = true;
                            }
                        } else if client.defer_background {
                            client.deferred.push_back(msg);
                        }
                    } else if client.defer_background
                        && open_code
                        && msg.get("method").is_some()
                        && msg.get("id").is_some()
                        && msg["params"]["sessionId"] == session.session_id
                    {
                        client.deferred.push_back(msg);
                    } else if msg.get("method").is_some() && msg.get("id").is_some() {
                        client.unsupported(&msg["id"]).await?;
                    }
                    continue;
                }
                let params = &msg["params"];
                let update = &params["update"];
                let current_update = msg["method"] == "session/update"
                    && msg.get("id").is_none()
                    && params["sessionId"] == session.session_id
                    && current_prompt_update(params, &outstanding_prompts)
                    && current_prompt_update(update, &outstanding_prompts);
                if client.defer_background
                    && open_code
                    && msg["method"] == "session/update"
                    && msg.get("id").is_none()
                    && params["sessionId"] == session.session_id
                    && !current_update
                {
                    client.deferred.push_back(msg);
                    continue;
                }
                if current_update {
                    idle.update(params, open_code, &outstanding_prompts, host);
                }
                if current_update
                    && matches!(
                        update["sessionUpdate"].as_str(),
                        Some("tool_call" | "tool_call_update")
                    )
                {
                    host.live_tool(update);
                }
                if open_code && msg["method"] == "session/update" {
                    if msg["params"]["sessionId"] != session.session_id {
                        continue;
                    }
                    let update = &msg["params"]["update"];
                    if opencode::child_update(host, &mut child_tools, update)? {
                        continue;
                    }
                    if current_update && is_opencode_activity(update) {
                        usage.note_activity();
                    }
                    if current_update && let Some(retry) = opencode::retry(update) {
                        if retry.is_none() && retry_at.is_none() {
                            continue;
                        }
                        retry_at = retry.as_ref().map(|(at, _)| *at);
                        idle.restart(tokio::time::Instant::now(), host);
                        host.progress(crate::agent_progress::Update::ProviderNotice(None));
                        if let Some((_, note)) = retry {
                            retry_label = note.clone();
                            next_tick = tokio::time::Instant::now();
                            host.event(TranscriptEvent::tool_output(
                                Some("opencode/retry".into()),
                                Some("OpenCode".into()),
                                note,
                            ))?;
                        }
                        continue;
                    }
                }
                handle_compaction(
                    &msg,
                    &outstanding_prompts,
                    &turn,
                    &mut session,
                    &mut usage,
                    &mut result,
                    host,
                )
                .await?;
                usage.observe_message(&msg, &outstanding_prompts, &session);
                if current_update
                    && compaction_watcher
                        .is_update_boundary(&msg["params"]["update"], assistant_message.as_deref())
                {
                    drain_antigravity_compactions(
                        &mut compaction_watcher,
                        &turn,
                        &mut session,
                        &mut usage,
                        &mut result,
                        host,
                    )
                    .await?;
                    compaction_poll_at =
                        tokio::time::Instant::now() + antigravity_compaction::POLL_INTERVAL;
                }
                let Some(method) = msg["method"].as_str() else {
                    if steering_rpc
                        && let Some(reply_id) = msg["id"].as_u64()
                        && let Some(submission) = steers.remove(&reply_id)
                    {
                        idle.ordinary_activity(host);
                        let state = steering_delivery(&msg, true);
                        finish_steer(&mut workflow, host, submission, state).await?;
                        if workflow.is_none()
                            && state == Delivery::Queued
                            && msg["error"].is_object()
                        {
                            host.event(TranscriptEvent::tool_output(
                                Some("acp/steer".into()),
                                Some("Steer".into()),
                                format!(
                                    "Steering input was declined: {}",
                                    response(&msg, "_session/steering", provider).unwrap_err()
                                ),
                            ))?;
                        }
                        continue;
                    }
                    if let Some(reply_id) = msg["id"].as_u64()
                        && let Some(kind) = outstanding_prompts.remove(&reply_id)
                    {
                        if outstanding_prompts.is_empty()
                            && let Some(active) = workflow.as_mut()
                        {
                            active.close_input();
                        }
                        idle.prompt_done(reply_id, host);
                        if retry_at.take().is_some() {
                            host.progress(crate::agent_progress::Update::ProviderNotice(None));
                        }
                        let state = steering_delivery(&msg, false);
                        let steer_submission = steers.remove(&reply_id);
                        // Every `PromptKind::Steer` enters `steers` on dispatch; an
                        // absent entry here means real turn activity already confirmed it.
                        let already_confirmed =
                            kind == PromptKind::Steer && steer_submission.is_none();
                        if let Some(id) = steer_submission {
                            finish_steer(&mut workflow, host, id, state).await?;
                        } else if kind == PromptKind::Primary {
                            host.primary_response(state).await?;
                        }
                        let surviving_steer_active = post_completion_activity || already_confirmed;
                        let prompt_reply = response(&msg, "session/prompt", provider);
                        drain_antigravity_compactions(
                            &mut compaction_watcher,
                            &turn,
                            &mut session,
                            &mut usage,
                            &mut result,
                            host,
                        )
                        .await?;
                        compaction_poll_at =
                            tokio::time::Instant::now() + antigravity_compaction::POLL_INTERVAL;
                        if let Ok(done) = &prompt_reply
                            && host.is_compaction()
                            && result.usage.context_window_compactions == 0
                            && done["stopReason"] == "end_turn"
                        {
                            settle_antigravity_compaction(
                                &mut compaction_watcher,
                                &turn,
                                &mut session,
                                &mut usage,
                                &mut result,
                                host,
                            )
                            .await?;
                            compaction_poll_at =
                                tokio::time::Instant::now() + antigravity_compaction::POLL_INTERVAL;
                        }
                        let done = match prompt_reply {
                            Err(error) => {
                                usage
                                    .publish(&mut result, &turn, &mut session, host)
                                    .await?;
                                if kind != PromptKind::Steer
                                    || (outstanding_prompts.is_empty()
                                        && (surviving_steer_active
                                            || is_fatal_steer_error(&msg, &error)))
                                {
                                    return Err(error);
                                }
                                if workflow.is_none()
                                    && !already_confirmed
                                    && state == Delivery::Queued
                                {
                                    host.event(TranscriptEvent::tool_output(
                                        Some("acp/steer".into()),
                                        Some("Steer".into()),
                                        format!("Steering input was declined: {error}"),
                                    ))?;
                                }
                                continue;
                            }
                            Ok(done) => done,
                        };
                        usage
                            .publish(&mut result, &turn, &mut session, host)
                            .await?;
                        if done["stopReason"] == "end_turn" {
                            post_completion_activity = false;
                            if !outstanding_prompts.is_empty() {
                                complete_agent(
                                    &mut markdown,
                                    host,
                                    pending_text,
                                    &mut result.text,
                                    false,
                                )?;
                                markdown = AgentMessage::default();
                                reset_text_on_next_chunk = true;
                            }
                            continue;
                        }
                        if kind != PromptKind::Steer
                            || (outstanding_prompts.is_empty() && surviving_steer_active)
                        {
                            bail!("ACP prompt stopped: {}", done["stopReason"]);
                        }
                        continue;
                    }
                    continue;
                };
                let params = &msg["params"];
                if params["sessionId"] != session.session_id {
                    if msg.get("id").is_some() {
                        client.unsupported(&msg["id"]).await?;
                    }
                    continue;
                }
                if client.defer_background
                    && open_code
                    && msg.get("id").is_some()
                    && !(current_prompt_update(params, &outstanding_prompts)
                        && current_prompt_update(&params["toolCall"], &outstanding_prompts))
                {
                    // Provider requests from a background turn belong to the
                    // long-lived host, never to this foreground worker.
                    client.deferred.push_back(msg);
                    continue;
                }
                if msg.get("id").is_some() {
                    if method == "session/request_permission"
                        && !(open_code
                            && params["toolCall"]["_meta"]
                                .get("opencode/child-session")
                                .is_some())
                        && let Some(id) = params["toolCall"]["toolCallId"].as_str()
                    {
                        // Some providers only send arguments with the permission
                        // request. Keep it out of the transcript and tool-call tally.
                        let tool = &params["toolCall"];
                        if let Some(known) = calls.get(id) {
                            let mut action = known.clone();
                            merge_tool_update(&mut action, tool);
                            usage.observe_tool(tool, &outstanding_prompts, id, &action);
                            msg["params"]["toolCall"] = action;
                        } else {
                            usage.observe_tool(tool, &outstanding_prompts, id, tool);
                        }
                    }
                    if provider == Provider::Claude
                        && msg["method"] == "session/request_permission"
                        && msg["params"]["toolCall"]["kind"] == "execute"
                        && !matches!(client.claude_scope, Some("write" | "review"))
                    {
                        bail!("Claude Code requested shell access outside the authorized tool set");
                    }
                    match AcpDialog::new_for(
                        provider,
                        &msg,
                        approval.effective,
                        turn.read_only
                            || (provider == Provider::Claude
                                && client.claude_scope != Some("write")),
                        turn.cwd,
                    ) {
                        Ok(Some(mut dialog)) => {
                            if matches!(provider, Provider::OpenCode | Provider::Copilot) {
                                dialog.bind_form(
                                    turn.session_file,
                                    turn.cwd,
                                    &session.session_id,
                                    host.form_generation(),
                                )?;
                            }
                            if current_prompt_update(&msg["params"], &outstanding_prompts)
                                && current_prompt_update(
                                    &msg["params"]["toolCall"],
                                    &outstanding_prompts,
                                )
                            {
                                idle.question(&msg["id"], host);
                                let prompt_id = explicit_prompt_id(&[
                                    &msg["params"],
                                    &msg["params"]["toolCall"],
                                ]);
                                note_steer_activity(
                                    steering_rpc,
                                    &mut post_completion_activity,
                                    &mut steers,
                                    &outstanding_prompts,
                                    &mut workflow,
                                    host,
                                    prompt_id,
                                )
                                .await?;
                            }
                            let answer = if provider == Provider::Copilot
                                && turn.read_only
                                && msg["method"] == "session/request_permission"
                            {
                                Some(
                                    dialog
                                        .automatic
                                        .clone()
                                        .context("Missing restricted Copilot permission denial")?,
                                )
                            } else {
                                host.immediate_answer(&dialog)?
                            };
                            if let Some(value) = answer {
                                client
                                    .reply_dialog(&dialog, value, &mut result, host)
                                    .await?;
                            } else {
                                dialogs.push_back(dialog);
                            }
                        }
                        Ok(None) => client.unsupported(&msg["id"]).await?,
                        Err(_) => {
                            client.send(json!({"id":msg["id"],"error":{
                                "code":-32602,"message":"Invalid ACP form schema. Supply an object schema with local references."
                            }})).await?;
                        }
                    }
                } else if method == "session/update" {
                    let u = &params["update"];
                    let current = current_prompt_update(params, &outstanding_prompts)
                        && current_prompt_update(u, &outstanding_prompts);
                    if matches!(
                        u["sessionUpdate"].as_str(),
                        Some("current_mode_update" | "config_option_update")
                    ) && !current
                    {
                        continue;
                    }
                    if provider == Provider::Copilot && u["sessionUpdate"] == "config_option_update"
                    {
                        copilot::validate_update(&session.config, &u["configOptions"])?;
                        copilot::policy(
                            &u["configOptions"],
                            !turn.read_only && turn.options.full_access_requested(),
                        )?;
                    }
                    if let Some(mode) = modes::reported_mode(u) {
                        ensure!(
                            mode == approval.provider_setting.as_str(),
                            "{} changed permission mode during the turn. Inspect saved work before continuing",
                            provider.display_name()
                        );
                    }
                    if current {
                        if u["sessionUpdate"] == "usage_update"
                            && let Some(model) =
                                u["usage"]["model"].as_str().filter(|s| !s.is_empty())
                        {
                            if open_code {
                                if let Some(identity) = session.opencode_model_id_for_report(model)
                                    && progress_model.as_deref() != Some(identity.as_str())
                                {
                                    host.progress(crate::agent_progress::Update::Context(None));
                                    progress_model = Some(identity);
                                }
                            } else {
                                let label = session.option_label("model", model).unwrap_or(model);
                                if progress_model.as_deref().is_some_and(|old| old != label) {
                                    host.progress(crate::agent_progress::Update::Context(None));
                                }
                                progress_model = Some(label.to_owned());
                            }
                        }
                        if let Some(update) = crate::agent_progress::acp(u) {
                            host.progress(update);
                        }
                    }
                    match u["sessionUpdate"].as_str() {
                        Some("agent_thought_chunk") if current => {
                            if u["content"]["text"]
                                .as_str()
                                .is_some_and(|s| !s.trim().is_empty())
                                && current_prompt_update(&u["content"], &outstanding_prompts)
                            {
                                let prompt_id = explicit_prompt_id(&[&u["content"], u, params]);
                                note_steer_activity(
                                    steering_rpc,
                                    &mut post_completion_activity,
                                    &mut steers,
                                    &outstanding_prompts,
                                    &mut workflow,
                                    host,
                                    prompt_id,
                                )
                                .await?;
                            }
                        }
                        Some("plan") if current => {
                            if u["entries"].is_array() {
                                let prompt_id = explicit_prompt_id(&[u, params]);
                                note_steer_activity(
                                    steering_rpc,
                                    &mut post_completion_activity,
                                    &mut steers,
                                    &outstanding_prompts,
                                    &mut workflow,
                                    host,
                                    prompt_id,
                                )
                                .await?;
                            }
                        }
                        Some("agent_message_chunk") if current_update => {
                            let content = &u["content"];
                            let image = content["type"] == "image";
                            let text = content["text"].as_str().filter(|s| {
                                !s.is_empty()
                                    && matches!(content["type"].as_str(), None | Some("text"))
                            });
                            if (!image && text.is_none())
                                || [params, u, content].iter().any(|v| {
                                    v["_meta"].get("opencode/child-session").is_some()
                                        || v.get("sessionId")
                                            .is_some_and(|id| id != session.session_id.as_str())
                                })
                                || !current_prompt_update(content, &outstanding_prompts)
                            {
                                continue;
                            }
                            let non_whitespace =
                                image || text.is_some_and(|s| !s.trim().is_empty());
                            if reset_text_on_next_chunk && !non_whitespace {
                                if let Some(s) = text {
                                    host.event(TranscriptEvent::agent(s))?;
                                }
                                continue;
                            }
                            if reset_text_on_next_chunk {
                                result.text.clear();
                                markdown = AgentMessage::default();
                                assistant_message = None;
                                direct = Default::default();
                                reset_text_on_next_chunk = false;
                            }
                            if non_whitespace {
                                let prompt_id = explicit_prompt_id(&[content, u, params]);
                                note_steer_activity(
                                    steering_rpc,
                                    &mut post_completion_activity,
                                    &mut steers,
                                    &outstanding_prompts,
                                    &mut workflow,
                                    host,
                                    prompt_id,
                                )
                                .await?;
                            }
                            if let Some(id) = u["messageId"].as_str() {
                                if assistant_message.as_deref() != Some(id) {
                                    complete_agent(
                                        &mut markdown,
                                        host,
                                        pending_text,
                                        &mut result.text,
                                        false,
                                    )?;
                                    result.text.clear();
                                    markdown = AgentMessage::default();
                                }
                                assistant_message = Some(id.to_owned());
                            }
                            if image {
                                if let Some(store) = host.images() {
                                    // A block boundary also ends ordinary text. Keep
                                    // unfinished Markdown and credentials buffered.
                                    let offset = markdown.image_offset(
                                        &store,
                                        &result.text,
                                        pending_text,
                                        host.workflow_output(),
                                    );
                                    if crate::log_redaction::can_split_at_image(pending_text)
                                        && markdown.published.is_none()
                                    {
                                        flush_agent_text(host, pending_text)?;
                                    }
                                    if let Some(event) =
                                        direct.acp(&store, provider.display_name(), content, offset)
                                    {
                                        if let Some(id) =
                                            crate::tui::image_history::reference(&event)
                                        {
                                            markdown.direct.push((id, result.text.len(), offset));
                                        }
                                        host.event(event)?;
                                    }
                                }
                            } else if let Some(s) = text {
                                usage.observe_text(u, &outstanding_prompts, s);
                                result.text.push_str(s);
                                markdown.chunk(host, pending_text, &result.text, s)?;
                            }
                        }
                        Some("tool_call" | "tool_call_update") => {
                            if current {
                                let prompt_id = explicit_prompt_id(&[u, params]);
                                note_steer_activity(
                                    steering_rpc,
                                    &mut post_completion_activity,
                                    &mut steers,
                                    &outstanding_prompts,
                                    &mut workflow,
                                    host,
                                    prompt_id,
                                )
                                .await?;
                            }
                            if current && u["sessionUpdate"] == "tool_call" {
                                complete_agent(
                                    &mut markdown,
                                    host,
                                    pending_text,
                                    &mut result.text,
                                    false,
                                )?;
                                markdown = AgentMessage::default();
                                result.text.clear();
                                assistant_message = None;
                                if std::mem::take(&mut reset_text_on_next_chunk) {
                                    direct = Default::default();
                                }
                            }
                            if let Some(id) = u["toolCallId"].as_str() {
                                let state = calls.entry(id.to_owned()).or_insert_with(|| json!({}));
                                merge_tool_update(state, u);
                                if current
                                    && provider == Provider::Antigravity
                                    && let Some(checklist_update) =
                                        crate::agent_progress::antigravity_checklist(state, u)
                                {
                                    host.progress(checklist_update);
                                }
                                if current
                                    && let Some(update) = crate::agent_progress::acp_tool(
                                        id,
                                        state,
                                        launches.contains(id),
                                    )
                                {
                                    if launches.len() < 128 {
                                        launches.insert(id.to_owned());
                                    }
                                    host.progress(update);
                                }
                                usage.observe_tool(u, &outstanding_prompts, id, state);
                                host.event(tool_event(id, state))?;
                            }
                        }
                        Some("usage_update") => {
                            let mut context_changed = false;
                            let mut context_value = None;
                            if open_code
                                && usage.is_current_turn_update(u, &outstanding_prompts, false)
                                && let Some((changed, context)) =
                                    record_opencode_context(&mut session, u)
                            {
                                context_changed = changed;
                                context_value = Some(context);
                            }
                            if context_changed {
                                save_session(&turn, host, &session)?;
                            }
                            usage
                                .publish(&mut result, &turn, &mut session, host)
                                .await?;
                            if !current && let Some(context) = context_value {
                                host.progress(crate::agent_progress::Update::Context(Some(
                                    context,
                                )));
                            }
                        }
                        Some("available_commands_update") => {
                            session.commands = u["availableCommands"].clone();
                            save_session(&turn, host, &session)?;
                        }
                        Some("config_option_update") => {
                            let previous_model_id =
                                session.current_value("model").map(str::to_owned);
                            session.config = u["configOptions"].clone();
                            if open_code {
                                let next_model_id =
                                    session.current_value("model").map(str::to_owned);
                                if next_model_id != previous_model_id {
                                    let removed =
                                        session.opencode_context.as_ref().is_some_and(|context| {
                                            next_model_id.as_deref()
                                                != Some(context.model_id.as_str())
                                        }) && session.opencode_context.take().is_some();
                                    if progress_model.as_deref() != next_model_id.as_deref()
                                        || removed
                                    {
                                        progress_model = next_model_id;
                                        host.progress(crate::agent_progress::Update::Context(None));
                                    }
                                }
                            } else if current
                                && let Some(model) = session.model_label(None)
                                && progress_model.as_deref() != Some(model)
                            {
                                progress_model = Some(model.to_owned());
                                host.progress(crate::agent_progress::Update::Context(None));
                            }
                            usage.observe_model(u, &outstanding_prompts, &session);
                            save_session(&turn, host, &session)?;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    Primary,
    Steer,
    Recovery,
}

enum TurnEvent {
    Prompt(PromptKind, String, Option<(uuid::Uuid, Vec<Value>)>),
    SteeringTimeout,
    Cancel,
    Answer(DialogAnswer),
    Message(Value),
}

fn merge_tool_update(state: &mut Value, update: &Value) {
    for (k, v) in update.as_object().into_iter().flatten() {
        if k == "sessionUpdate"
            || v.is_null()
            || (k == "content" && v.as_array().is_some_and(Vec::is_empty))
        {
            continue;
        }
        state[k] = v.clone();
    }
}

fn tool_event(id: &str, state: &Value) -> TranscriptEvent {
    let mut body = String::new();
    for content in state["content"].as_array().into_iter().flatten() {
        if content["type"] == "diff" {
            use std::fmt::Write;
            let _ = writeln!(
                body,
                "--- {}\n+++ {}",
                content["path"].as_str().unwrap_or(""),
                content["path"].as_str().unwrap_or("")
            );
            for (prefix, field) in [('-', "oldText"), ('+', "newText")] {
                for line in content[field].as_str().unwrap_or("").lines() {
                    let _ = writeln!(body, "{prefix}{line}");
                }
            }
        } else if let Some(text) = content.pointer("/content/text").and_then(Value::as_str) {
            body.push_str(text);
        }
    }
    if body.is_empty() && !state["rawOutput"].is_null() {
        let mut output = state["rawOutput"].clone();
        crate::log_redaction::scrub_payload(&mut output, false);
        body = output.to_string();
    }
    TranscriptEvent::ToolOutput {
        method: Some("acp/tool".into()),
        name: state["title"]
            .as_str()
            .map(crate::log_redaction::redact_secrets),
        body: crate::log_redaction::redact_secrets(&body),
        item_id: Some(id.to_owned()),
        command: None,
        status: state["status"].as_str().map(str::to_owned),
    }
}

#[cfg(test)]
mod tests;
