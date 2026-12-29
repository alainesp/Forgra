use super::*;
use tokio::time::Instant;

const TOOL_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const WARNING_GRACE: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
struct Tool {
    prompt: Option<u64>,
    running: bool,
    finished: bool,
    content: Value,
    output: Value,
}

impl Tool {
    fn observe(&mut self, update: &Value, prompt: Option<u64>) -> bool {
        if self.finished {
            return false;
        }
        self.prompt = self.prompt.or(prompt);
        let mut changed = false;
        match update["status"].as_str() {
            Some(
                "completed" | "failed" | "cancelled" | "canceled" | "interrupted" | "declined",
            ) => {
                self.finished = true;
                self.running = false;
                self.content = Value::Null;
                self.output = Value::Null;
                return true;
            }
            Some("in_progress" | "inProgress" | "running" | "started") => {
                // A recovery may start a call announced by another prompt.
                changed = !self.running;
                if changed {
                    self.prompt = prompt.or(self.prompt);
                }
                self.running = true;
            }
            _ => {}
        }
        for (field, previous) in [
            ("content", &mut self.content),
            ("rawOutput", &mut self.output),
        ] {
            let value = &update[field];
            if nonempty(value) && value != previous {
                previous.clone_from(value);
                changed = true;
            }
        }
        changed
    }
}

fn nonempty(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => items.iter().any(nonempty),
        Value::Object(fields) => fields.iter().any(|(key, v)| key != "type" && nonempty(v)),
        _ => true,
    }
}

#[derive(Default)]
struct PromptState {
    // Only an explicitly tagged new prompt may reuse an earlier call ID.
    retired: BTreeSet<(Option<String>, String)>,
    tools: BTreeMap<(Option<String>, String), Tool>,
    running: usize,
    plans: BTreeMap<Option<String>, Value>,
    questions: BTreeSet<String>,
}

impl PromptState {
    fn running(&self) -> bool {
        self.running != 0
    }

    // None excludes stale updates from ordinary activity as well.
    fn observe(
        &mut self,
        params: &Value,
        open_code: bool,
        sole_prompt: Option<u64>,
    ) -> Option<bool> {
        let u = &params["update"];
        let child = match u["_meta"].get("opencode/child-session") {
            None => None,
            Some(child) if open_code => match child["id"].as_str() {
                Some(id) if !id.is_empty() => Some(id.to_owned()),
                _ => return None,
            },
            _ => return None,
        };
        Some(match u["sessionUpdate"].as_str() {
            Some("agent_message_chunk" | "agent_thought_chunk") => {
                u["content"]["text"].as_str().is_some_and(|s| !s.is_empty())
            }
            Some("plan") if u["entries"].is_array() => {
                let previous = self.plans.entry(child).or_default();
                if *previous == u["entries"] {
                    return Some(false);
                }
                previous.clone_from(&u["entries"]);
                true
            }
            Some("tool_call" | "tool_call_update") => {
                let id = u["toolCallId"].as_str().filter(|s| !s.is_empty())?;
                let key = (child, id.to_owned());
                let prompt = u["promptId"]
                    .as_u64()
                    .or_else(|| params["promptId"].as_u64());
                if prompt.is_some() {
                    self.retired.remove(&key);
                } else if self.retired.contains(&key) {
                    return None;
                }
                let tool = self.tools.entry(key).or_default();
                self.running -= usize::from(tool.running);
                let changed = tool.observe(u, prompt.or(sole_prompt));
                self.running += usize::from(tool.running);
                changed
            }
            _ => false,
        })
    }
}

pub(super) struct Idle {
    ordinary: Option<Duration>,
    last: Instant,
    warned: bool,
    consecutive: u32,
    state: PromptState,
}

impl Idle {
    pub(super) fn new(ordinary: Option<Duration>) -> Self {
        Self {
            ordinary,
            last: Instant::now(),
            warned: false,
            consecutive: 0,
            state: PromptState::default(),
        }
    }

    fn timeout(&self) -> Option<Duration> {
        self.ordinary.map(|ordinary| {
            if self.state.running() {
                TOOL_TIMEOUT
            } else {
                ordinary
            }
        })
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.last.checked_add(
            self.timeout()?
                + if self.warned {
                    WARNING_GRACE
                } else {
                    Duration::ZERO
                },
        )
    }

    pub(super) fn restart(&mut self, at: Instant, host: &mut impl Host) {
        self.last = at;
        if std::mem::take(&mut self.warned) {
            host.progress(crate::agent_progress::Update::ProviderNotice(None));
        }
    }

    pub(super) fn question(&mut self, id: &Value, host: &mut impl Host) {
        if self.ordinary.is_some() && self.state.questions.insert(id.to_string()) {
            self.consecutive = 0;
            self.restart(Instant::now(), host);
        }
    }

    pub(super) fn ordinary_activity(&mut self, host: &mut impl Host) {
        if !self.state.running() {
            self.restart(Instant::now(), host);
        }
    }

    pub(super) fn prompt(&mut self, kind: PromptKind, host: &mut impl Host) {
        match kind {
            PromptKind::Primary => {
                let previous = std::mem::take(&mut self.state);
                self.state.retired = previous.retired;
                self.state.retired.extend(previous.tools.into_keys());
                self.restart(Instant::now(), host);
            }
            // A continuation starts another interval without restoring the budget.
            PromptKind::Recovery => self.restart(Instant::now(), host),
            PromptKind::Steer => self.ordinary_activity(host),
        }
    }

    pub(super) fn update(
        &mut self,
        params: &Value,
        open_code: bool,
        prompts: &BTreeMap<u64, PromptKind>,
        host: &mut impl Host,
    ) {
        if self.ordinary.is_none() {
            return;
        }
        let update = &params["update"];
        let sole_prompt = (prompts.len() == 1).then(|| *prompts.first_key_value().unwrap().0);
        let child = update["_meta"].get("opencode/child-session").is_some();
        let running = self.state.running();
        let Some(changed) = self.state.observe(params, open_code, sole_prompt) else {
            return;
        };
        if changed && (!child || running || self.state.running()) {
            self.consecutive = 0;
            self.restart(Instant::now(), host);
        } else if !child
            && (is_opencode_activity(update) || update["sessionUpdate"] == "usage_update")
        {
            self.ordinary_activity(host);
        }
    }

    pub(super) fn prompt_done(&mut self, id: u64, host: &mut impl Host) {
        for tool in self
            .state
            .tools
            .values_mut()
            .filter(|tool| tool.prompt == Some(id))
        {
            self.state.running -= usize::from(tool.running);
            *tool = Tool {
                finished: true,
                ..Tool::default()
            };
        }
        self.ordinary_activity(host);
    }

    pub(super) fn recover(&mut self, host: &mut impl Host) -> Result<String> {
        let input = host.recover_idle(self.consecutive, self.timeout().expect("idle enabled"))?;
        self.consecutive += 1;
        Ok(input)
    }

    pub(super) fn warn_or_stall(&mut self, host: &mut impl Host) -> Result<Option<Stalled>> {
        let timeout = self.timeout().expect("idle enabled");
        let minutes = timeout.as_secs() / 60;
        let total = (timeout + WARNING_GRACE).as_secs() / 60;
        let provider = host.provider();
        let name = provider.display_name();
        if self.warned {
            return Ok(Some(Stalled {
                provider: name.to_owned(),
                minutes: total,
            }));
        }
        self.warned = true;
        let method = format!("{}/idle", provider.harness_kind().harness_id());
        host.progress(crate::agent_progress::Update::ProviderNotice(Some(
            format!("{name} inactive for {minutes} minutes"),
        )));
        let warning = format!(
            "No {name} activity for {minutes} minutes. This turn will stop after {total} minutes of inactivity."
        );
        host.event(TranscriptEvent::tool_output(
            Some(method),
            Some(name.into()),
            warning,
        ))?;
        Ok(None)
    }
}
