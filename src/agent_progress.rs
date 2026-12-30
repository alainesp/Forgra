//! Ephemeral provider telemetry. Never part of usage accounting or replay.
use serde_json::Value;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Context {
    pub used: u64,
    pub capacity: Option<u64>,
}

impl Context {
    pub fn percent(self) -> Option<u128> {
        (u128::from(self.used) * 100).checked_div(self.capacity?.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Pending,
    Active,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    pub text: String,
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    ProviderNotice(Option<String>),
    Agents(Vec<Agent>),
    AgentsGroup {
        group_id: String,
        status: String,
        batch_total: Option<usize>,
        launch_title: Option<String>,
    },
    Reset,
    AnswerContinuation,
    Context(Option<Context>),
    Checklist(Vec<Entry>),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Progress {
    pub notice: Option<String>,
    pub context: Option<Context>,
    pub agents: Vec<Agent>,
    pub entries: Vec<Entry>,
    // In-memory lifecycle counter, bumped on reset/continuation so
    // per-dialog view state can drop choices from a prior lifecycle.
    // Never persisted, not part of telemetry parsing, and excluded
    // from equality/hash so progress content comparisons are unchanged.
    pub(crate) generation: u64,
}

impl PartialEq for Progress {
    fn eq(&self, other: &Self) -> bool {
        self.notice == other.notice
            && self.context == other.context
            && self.agents == other.agents
            && self.entries == other.entries
    }
}

impl Eq for Progress {}

impl Hash for Progress {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.notice.hash(state);
        self.context.hash(state);
        self.agents.hash(state);
        self.entries.hash(state);
    }
}

impl Progress {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Agents(agents) => {
                for agent in agents {
                    self.upsert_agent(agent);
                }
            }
            Update::AgentsGroup {
                group_id,
                status,
                batch_total,
                launch_title,
            } => {
                self.update_agent_group(&group_id, &status, batch_total, launch_title.as_deref());
            }
            Update::AnswerContinuation => {
                self.entries.clear();
                self.agents.clear();
                self.generation = self.generation.saturating_add(1);
            }
            Update::ProviderNotice(value) => self.notice = value,
            Update::Reset => self.reset(),
            Update::Context(value) => self.context = value,
            Update::Checklist(entries) => self.entries = sanitize_checklist(entries),
        }
    }

    /// Clear progress as a new lifecycle while keeping the lifecycle
    /// generation monotonic for per-dialog view state.
    pub(crate) fn reset(&mut self) {
        let generation = self.generation.saturating_add(1);
        *self = Self::default();
        self.generation = generation;
    }

    fn upsert_agent(&mut self, mut a: Agent) {
        if let Some(old) = self.agents.iter_mut().find(|old| old.id == a.id) {
            if a.name.is_empty() {
                a.name.clone_from(&old.name);
            }
            if a.role.is_empty() {
                a.role.clone_from(&old.role);
            }
            if a.task.is_none() {
                a.task.clone_from(&old.task);
            }
            if a.model.is_none() {
                a.model.clone_from(&old.model);
            }
            if a.launch_title.is_none() {
                a.launch_title.clone_from(&old.launch_title);
            }
            if a.name.is_empty()
                && a.launch_snapshot
                && let Some(title) = &a.launch_title
            {
                a.name.clone_from(title);
            }
            if a.launch_group.is_none() {
                a.launch_group.clone_from(&old.launch_group);
            }
            if a.batch_position.is_none() {
                a.batch_position = old.batch_position;
            }
            if let Some(old_total) = old.batch_total {
                a.batch_total = Some(
                    a.batch_total
                        .map_or(old_total, |total| total.max(old_total)),
                );
            }
            // Delayed launch notifications can fill in identity, but
            // cannot undo a later child status.
            let terminal_hold = (a.spawn_snapshot && is_terminal_spawn_status(&old.status))
                || (a.launch_snapshot
                    && is_terminal_launch_status(&old.status)
                    && !is_terminal_launch_status(&a.status));
            if launch_phase(&a.status) < launch_phase(&old.status) || terminal_hold {
                a.status.clone_from(&old.status);
            }
            let group = a.launch_group.clone();
            let total = a.batch_total;
            *old = a;
            if let (Some(group), Some(total)) = (group, total) {
                self.reconcile_batch_total(&group, total);
            }
        } else if self.agents.len() < 128 {
            if a.name.is_empty()
                && a.launch_snapshot
                && let Some(title) = &a.launch_title
            {
                a.name.clone_from(title);
            }
            let group = a.launch_group.clone();
            let total = a.batch_total;
            self.agents.push(a);
            if let (Some(group), Some(total)) = (group, total) {
                self.reconcile_batch_total(&group, total);
            }
        }
    }

    fn update_agent_group(
        &mut self,
        group_id: &str,
        status: &str,
        batch_total: Option<usize>,
        launch_title: Option<&str>,
    ) {
        let status = clean(status);
        let launch_title = launch_title.map(clean).filter(|title| !title.is_empty());
        for member in self
            .agents
            .iter_mut()
            .filter(|member| member.launch_group.as_deref() == Some(group_id))
        {
            let hold = (is_terminal_launch_status(&member.status)
                && !is_terminal_launch_status(&status))
                || launch_phase(&status) < launch_phase(&member.status);
            if !hold && !status.is_empty() {
                member.status.clone_from(&status);
            }
            if let Some(title) = &launch_title {
                member.launch_title = Some(title.clone());
            }
        }
        if let Some(total) = batch_total {
            self.reconcile_batch_total(group_id, total);
        }
    }

    fn reconcile_batch_total(&mut self, group: &str, total: usize) {
        let total = self
            .agents
            .iter()
            .filter(|member| member.launch_group.as_deref() == Some(group))
            .filter_map(|member| member.batch_total)
            .fold(total, usize::max);
        for member in self
            .agents
            .iter_mut()
            .filter(|member| member.launch_group.as_deref() == Some(group))
        {
            member.batch_total = Some(total);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Agent {
    id: String,
    spawn_snapshot: bool,
    pub(crate) launch_snapshot: bool,
    pub name: String,
    pub role: String,
    pub status: String,
    pub(crate) task: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) launch_group: Option<String>,
    pub(crate) launch_title: Option<String>,
    pub(crate) batch_position: Option<usize>,
    pub(crate) batch_total: Option<usize>,
}

impl Agent {
    /// Stable identity for per-dialog view state. Read-only; telemetry
    /// parsing and ordering are unchanged.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

fn is_terminal_spawn_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled" | "shutdown")
}

fn is_terminal_launch_status(status: &str) -> bool {
    is_terminal_spawn_status(status) || matches!(status, "launched" | "launch failed")
}

pub(crate) fn opencode_child(id: &str, child: &serde_json::Value) -> Update {
    Update::Agents(vec![Agent {
        id: format!("opencode/{id}"),
        spawn_snapshot: child["status"].is_null(),
        launch_snapshot: false,
        name: clean(child["title"].as_str().unwrap_or(id)),
        role: format!(
            "depth {} · parent {}",
            child["depth"].as_u64().unwrap_or(1),
            clean(child["parentID"].as_str().unwrap_or("?"))
        ),
        status: clean(child["status"].as_str().unwrap_or("started")),
        task: None,
        model: None,
        launch_group: None,
        launch_title: None,
        batch_position: None,
        batch_total: None,
    }])
}

fn launch_phase(status: &str) -> u8 {
    match status {
        "pending" | "pendingInit" => 0,
        "launching" => 1,
        "launched" | "launch failed" => 2,
        "started" => 3,
        _ => 4,
    }
}

fn clean_bounded(s: &str, max: usize) -> String {
    let redacted = crate::log_redaction::redact_secrets(s);
    let filtered: String = redacted
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let trimmed = filtered.trim();
    let limited: String = trimmed.chars().take(max).collect();
    limited.trim_end().to_owned()
}

fn clean(s: &str) -> String {
    clean_bounded(s, 80)
}

fn clean_field(data: &Value, keys: &[&str], max: usize) -> Option<String> {
    keys.iter()
        .find_map(|k| data[*k].as_str())
        .map(|s| clean_bounded(s, max))
        .filter(|s| !s.is_empty())
}

fn clean_field_from(entry: &Value, top: &Value, keys: &[&str], max: usize) -> Option<String> {
    clean_field(entry, keys, max).or_else(|| clean_field(top, keys, max))
}

const AGENT_NAME_KEYS: &[&str] = &[
    "Role",
    "name",
    "Name",
    "agentNickname",
    "nickname",
    "agentName",
    "agentPath",
];
const AGENT_TYPE_KEYS: &[&str] = &[
    "TypeName",
    "typeName",
    "agentType",
    "type",
    "role",
    "agentRole",
];
const AGENT_TASK_KEYS: &[&str] = &[
    "Prompt",
    "prompt",
    "task",
    "Task",
    "description",
    "brief",
    "Brief",
    "text",
    "content",
];
const AGENT_MODEL_KEYS: &[&str] = &["Model", "model"];

fn agent(id: &str, data: &Value, status: &str) -> Option<Agent> {
    if id.len() > 256 || clean(id).is_empty() {
        return None;
    }
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| data[*k].as_str())
            .map(clean)
            .unwrap_or_default()
    };
    Some(Agent {
        id: id.into(),
        spawn_snapshot: false,
        launch_snapshot: false,
        name: field(&[
            "agentNickname",
            "nickname",
            "name",
            "agentName",
            "agentPath",
            "Name",
        ]),
        role: field(&["agentRole", "role", "agentType", "Role"]),
        status: clean(status),
        task: None,
        model: None,
        launch_group: None,
        launch_title: None,
        batch_position: None,
        batch_total: None,
    })
}

fn antigravity_child(
    parent_id: &str,
    ordinal: usize,
    entry: &Value,
    top: &Value,
    title_clean: &str,
    status: &str,
    batch_total: Option<usize>,
) -> Agent {
    let name = clean_field_from(entry, top, AGENT_NAME_KEYS, 80).unwrap_or_default();
    Agent {
        id: format!("{parent_id}/{ordinal}"),
        spawn_snapshot: false,
        launch_snapshot: true,
        name,
        role: clean_field_from(entry, top, AGENT_TYPE_KEYS, 80).unwrap_or_default(),
        status: clean(status),
        task: clean_field_from(entry, top, AGENT_TASK_KEYS, 512),
        model: clean_field_from(entry, top, AGENT_MODEL_KEYS, 80),
        launch_group: Some(parent_id.to_owned()),
        launch_title: (!title_clean.is_empty()).then(|| title_clean.to_owned()),
        batch_position: batch_total.map(|_| ordinal + 1),
        batch_total,
    }
}

fn swarm_task_text(task: &Value) -> Option<String> {
    if let Some(text) = task.as_str() {
        let cleaned = clean_bounded(text, 512);
        return (!cleaned.is_empty()).then_some(cleaned);
    }
    clean_field(
        task,
        &[
            "Prompt",
            "prompt",
            "task",
            "Task",
            "brief",
            "Brief",
            "description",
            "text",
            "content",
            "name",
            "Name",
        ],
        512,
    )
}

fn normalized_tool_name(state: &Value) -> String {
    let title = state["title"].as_str().unwrap_or_default();
    let swarm = &state["_meta"]["antigravity"]["swarm"];
    let tool = swarm["tool"]
        .as_str()
        .or_else(|| state["name"].as_str())
        .or_else(|| state["toolName"].as_str())
        .or_else(|| state.pointer("/_meta/toolName").and_then(Value::as_str))
        .unwrap_or(title)
        .chars()
        .take(128)
        .collect::<String>()
        .to_ascii_lowercase()
        .replace(['_', '-', ' '], "");
    tool.strip_prefix("running")
        .or_else(|| tool.strip_prefix("run"))
        .unwrap_or(&tool)
        .trim_end_matches('?')
        .to_owned()
}

pub(crate) fn acp_tool(id: &str, state: &Value, known: bool) -> Option<Update> {
    let input = &state["rawInput"];
    let title = state["title"].as_str().unwrap_or_default();
    let swarm = &state["_meta"]["antigravity"]["swarm"];
    let tool = normalized_tool_name(state);
    let tool = tool.as_str();
    let swarm_action = swarm["action"]
        .as_str()
        .or_else(|| input["action"].as_str());
    let swarm_add =
        tool == "swarm" && swarm_action.is_some_and(|s| s.trim().eq_ignore_ascii_case("add"));
    if tool == "swarm" && swarm_action.is_some_and(|s| !s.trim().eq_ignore_ascii_case("add")) {
        return None;
    }
    if !known
        && !swarm_add
        && ![
            "invokesubagent",
            "startsubagent",
            "launchsubagent",
            "spawnsubagent",
            "addtoswarm",
            "swarmadd",
            "addagenttoswarm",
            "addagentstoswarm",
            "addsubagenttoswarm",
            "addsubagentstoswarm",
            "addsubagent",
            "subagent",
        ]
        .iter()
        .any(|prefix| tool.starts_with(prefix))
    {
        return None;
    }
    if id.len() > 256 || clean(id).is_empty() {
        return None;
    }
    let status = match state["status"].as_str() {
        Some("completed") => "launched",
        Some("failed") => "failed",
        _ => "launching",
    };
    let title_clean = clean(title);
    let launch_title = (!title_clean.is_empty()).then(|| title_clean.clone());
    if swarm_add {
        let roster_present = [
            "name", "Name", "n", "tasks", "brief", "Brief", "model", "Model",
        ]
        .iter()
        .any(|key| !input[*key].is_null());
        if known && !roster_present {
            return Some(Update::AgentsGroup {
                group_id: id.to_owned(),
                status: clean(status),
                batch_total: None,
                launch_title,
            });
        }
        let shared_name = clean_field(
            input,
            &["name", "Name", "agentNickname", "nickname", "agentName"],
            80,
        )
        .unwrap_or_else(|| title_clean.clone());
        let brief = clean_field(
            input,
            &["brief", "Brief", "prompt", "Prompt", "task", "description"],
            512,
        );
        let model = clean_field(input, AGENT_MODEL_KEYS, 80);
        let task_texts: Vec<String> = input["tasks"]
            .as_array()
            .map(|tasks| tasks.iter().filter_map(swarm_task_text).collect::<Vec<_>>())
            .unwrap_or_default();
        let non_empty = task_texts.len() as u64;
        let reported = non_empty.max(input["n"].as_u64().unwrap_or(0)).max(1);
        let total = usize::try_from(reported).unwrap_or(usize::MAX);
        let generate = total.min(128);
        let children = (0..generate)
            .map(|ordinal| Agent {
                id: format!("{id}/{ordinal}"),
                spawn_snapshot: false,
                launch_snapshot: true,
                name: shared_name.clone(),
                role: "swarm worker".to_owned(),
                status: clean(status),
                task: task_texts.get(ordinal).cloned().or_else(|| brief.clone()),
                model: model.clone(),
                launch_group: Some(id.to_owned()),
                launch_title: launch_title.clone(),
                batch_position: (total > 1).then_some(ordinal + 1),
                batch_total: (total > 1).then_some(total),
            })
            .collect();
        return Some(Update::Agents(children));
    }
    let list = input["agents"]
        .as_array()
        .or_else(|| input["subagents"].as_array())
        .or_else(|| input["subAgents"].as_array())
        .or_else(|| input["Agents"].as_array())
        .or_else(|| input["Subagents"].as_array())
        .filter(|entries| !entries.is_empty());
    let has_top_fields = clean_field(input, AGENT_NAME_KEYS, 80).is_some()
        || clean_field(input, AGENT_TYPE_KEYS, 80).is_some()
        || clean_field(input, AGENT_TASK_KEYS, 512).is_some()
        || clean_field(input, AGENT_MODEL_KEYS, 80).is_some();
    if known && list.is_none() && !has_top_fields {
        return Some(Update::AgentsGroup {
            group_id: id.to_owned(),
            status: clean(status),
            batch_total: None,
            launch_title,
        });
    }
    if let Some(entries) = list {
        let total = entries.len();
        let batch_total = (total > 1).then_some(total);
        let children = entries
            .iter()
            .take(128)
            .enumerate()
            .map(|(ordinal, entry)| {
                antigravity_child(id, ordinal, entry, input, &title_clean, status, batch_total)
            })
            .collect();
        return Some(Update::Agents(children));
    }
    Some(Update::Agents(vec![antigravity_child(
        id,
        0,
        input,
        input,
        &title_clean,
        status,
        None,
    )]))
}

fn codex_agents(item: &Value) -> Option<Update> {
    match item["type"].as_str()? {
        "collabAgentToolCall" => {
            let agents: Vec<_> = item["receiverThreadIds"]
                .as_array()?
                .iter()
                .take(128)
                .filter_map(|id| {
                    let id = id.as_str()?;
                    let state = &item["agentsStates"][id];
                    let status = state["status"].as_str().or_else(|| {
                        (item["tool"] == "spawnAgent").then(|| match item["status"].as_str() {
                            Some("completed") => "launched",
                            Some("failed") => "launch failed",
                            _ => "pending",
                        })
                    })?;
                    let mut child = agent(id, state, status)?;
                    child.spawn_snapshot = item["tool"] == "spawnAgent";
                    Some(child)
                })
                .collect();
            (!agents.is_empty()).then_some(Update::Agents(agents))
        }
        "subAgentActivity" => {
            let id = item["agentThreadId"]
                .as_str()
                .or_else(|| item["childThreadId"].as_str())
                .or_else(|| item["threadId"].as_str())?;
            let status = item["status"].as_str().or_else(|| item["kind"].as_str())?;
            Some(Update::Agents(vec![agent(id, item, status)?]))
        }
        _ => None,
    }
}

fn context(used: &Value, size: &Value) -> Option<Update> {
    let capacity = match size {
        Value::Null => None,
        value => Some(value.as_u64()?).filter(|n| *n > 0),
    };
    Some(Update::Context(Some(Context {
        used: used.as_u64()?,
        capacity,
    })))
}

fn acp_plan_status(status: &str) -> Option<Status> {
    match status {
        "pending" => Some(Status::Pending),
        "completed" => Some(Status::Completed),
        "in_progress" => Some(Status::Active),
        _ => None,
    }
}

fn codex_plan_status(status: &str) -> Option<Status> {
    match status {
        "pending" => Some(Status::Pending),
        "completed" => Some(Status::Completed),
        "inProgress" => Some(Status::Active),
        _ => None,
    }
}

fn antigravity_step_status(status: &str) -> Option<Status> {
    match status {
        "pending" => Some(Status::Pending),
        "in_progress" => Some(Status::Active),
        "done" | "completed" => Some(Status::Completed),
        _ => None,
    }
}

/// Shared checklist sanitization for every provider: bounded item and
/// character counts, control/bidi stripping, and secret redaction.
fn sanitize_checklist(entries: Vec<Entry>) -> Vec<Entry> {
    entries
        .into_iter()
        .take(512)
        .filter_map(|entry| {
            let text: String = crate::log_redaction::redact_secrets(&entry.text)
                .chars()
                .take(512)
                .map(|c| {
                    if c.is_control()
                        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            let text = text.trim();
            (!text.is_empty()).then(|| Entry {
                text: text.into(),
                status: entry.status,
            })
        })
        .collect()
}

fn checklist(items: &Value, field: &str, status: fn(&str) -> Option<Status>) -> Option<Update> {
    let items = items.as_array()?;
    if items.len() > 512 {
        return None;
    }
    let entries = items
        .iter()
        .map(|item| {
            let status = status(item["status"].as_str()?)?;
            let text: String = item[field]
                .as_str()?
                .chars()
                .take(512)
                .map(|c| {
                    if c.is_control()
                        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            let text = text.trim();
            (!text.is_empty()).then(|| Entry {
                text: text.into(),
                status,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Update::Checklist(entries))
}

pub(crate) fn acp(update: &Value) -> Option<Update> {
    match update["sessionUpdate"].as_str()? {
        "usage_update" => context(&update["used"], &update["size"]),
        "plan" => checklist(&update["entries"], "content", acp_plan_status),
        _ => None,
    }
}

/// Antigravity reports its checklist as an `update_steps` tool call. Only the
/// steps carried by the incoming wire update count, so a later status-only
/// update for an older call cannot replay its stale checklist.
pub(crate) fn antigravity_checklist(state: &Value, update: &Value) -> Option<Update> {
    if normalized_tool_name(state) != "updatesteps" {
        return None;
    }
    let steps = update.pointer("/rawInput/steps")?;
    checklist(steps, "title", antigravity_step_status)
}

pub(crate) fn codex(method: &str, params: &Value, thread: &str, turn: &str) -> Option<Update> {
    if params["threadId"] != thread || params["turnId"] != turn {
        return None;
    }
    match method {
        "thread/tokenUsage/updated" => {
            let usage = &params["tokenUsage"];
            context(&usage["last"]["totalTokens"], &usage["modelContextWindow"])
        }
        "model/rerouted" => {
            let from = params["fromModel"].as_str()?.trim();
            let to = params["toModel"].as_str()?.trim();
            (!from.is_empty() && !to.is_empty() && from != to).then_some(Update::Context(None))
        }
        "item/started" | "item/updated" | "item/completed" => codex_agents(&params["item"]),
        "turn/plan/updated" => checklist(&params["plan"], "step", codex_plan_status),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn acp_tool(id: &str, state: &Value) -> Option<Update> {
        super::acp_tool(id, state, false)
    }

    #[test]
    fn provider_activity_is_ephemeral_and_idempotent() {
        let mut progress = Progress::default();
        let mut event = json!({"threadId":"p","turnId":"t","item":{"type":"collabAgentToolCall","receiverThreadIds":["c"],"tool":"spawnAgent","status":"completed"}});
        for _ in 0..2 {
            progress.apply(codex("item/completed", &event, "p", "t").unwrap());
        }
        assert_eq!(progress.agents[0].status, "launched");
        event["item"] = json!({"type":"subAgentActivity","agentThreadId":"c","agentPath":"child\nname","kind":"completed"});
        assert!(codex("item/completed", &event, "other", "t").is_none());
        progress.apply(codex("item/completed", &event, "p", "t").unwrap());
        assert_eq!(progress.agents.len(), 1);
        assert_eq!(progress.agents[0].name, "childname");
        assert_eq!(progress.agents[0].status, "completed");
        for kind in ["started", "pendingInit"] {
            event["item"]["kind"] = json!(kind);
            progress.apply(codex("item/started", &event, "p", "t").unwrap());
            assert_eq!(progress.agents[0].status, "completed");
        }
        for status in ["running", "failed", "running", "completed"] {
            event["item"]["kind"] = json!(status);
            progress.apply(codex("item/completed", &event, "p", "t").unwrap());
            assert_eq!(progress.agents[0].status, status);
        }
        let delayed = json!({"type":"collabAgentToolCall","receiverThreadIds":["c"],"tool":"spawnAgent","agentsStates":{"c":{"status":"running"}}});
        progress.apply(codex_agents(&delayed).unwrap());
        assert_eq!(progress.agents[0].status, "completed");
        for tool in ["wait", "sendInput", "interruptAgent"] {
            let item = json!({"type":"collabAgentToolCall","receiverThreadIds":["c"],"tool":tool,"status":"failed"});
            assert!(codex_agents(&item).is_none());
        }
        let batch =
            json!({"title":"add_to_swarm","rawInput":{"agents":[{},{}]},"status":"completed"});
        let mut starting = batch.clone();
        starting["status"] = json!("in_progress");
        progress.apply(acp_tool("batch", &starting).unwrap());
        assert_eq!(progress.agents[1].status, "launching");
        assert_eq!(progress.agents[2].status, "launching");
        for _ in 0..2 {
            progress.apply(acp_tool("batch", &batch).unwrap());
        }
        assert_eq!(progress.agents.len(), 3);
        progress.apply(acp_tool("batch", &starting).unwrap());
        assert_eq!(progress.agents[1].status, "launched");
        assert_eq!(progress.agents[2].status, "launched");
        assert_eq!(progress.agents[1].batch_position, Some(1));
        assert_eq!(progress.agents[2].batch_total, Some(2));
        assert!(acp_tool("", &batch).is_none());
        progress.apply(Update::Checklist(vec![Entry {
            status: Status::Active,
            text: "working".into(),
        }]));
        let context = Some(Context {
            used: 42,
            capacity: Some(100),
        });
        progress.apply(Update::Context(context));
        let generation = progress.generation;
        progress.apply(Update::AnswerContinuation);
        assert_eq!(progress.generation, generation + 1);
        assert_eq!(
            progress,
            Progress {
                context,
                ..Default::default()
            }
        );
        progress.apply(Update::Reset);
        assert_eq!(progress.generation, generation + 2);
        assert_eq!(progress, Progress::default());
        progress.reset();
        assert_eq!(progress.generation, generation + 3);
        assert_eq!(progress, Progress::default());
    }

    #[test]
    fn native_acp_launches() {
        let mut progress = Progress::default();
        for title in ["Running invoke_subagent", "Running start_subagent"] {
            progress.apply(acp_tool("call", &json!({"title":title,"rawInput":{"Subagents":[{"Role":"review"},{"Role":"test"}]}})).unwrap());
            assert_eq!(progress.agents.len(), 2);
            assert_eq!(progress.agents[0].name, "review");
            assert_eq!(progress.agents[1].name, "test");
            assert_eq!(progress.agents[0].id, "call/0");
            assert_eq!(progress.agents[1].id, "call/1");
            assert_eq!(progress.agents[0].batch_position, Some(1));
            assert_eq!(progress.agents[1].batch_position, Some(2));
            assert_eq!(progress.agents[1].batch_total, Some(2));
            assert_eq!(progress.agents[0].launch_group.as_deref(), Some("call"));
            assert_eq!(progress.agents[0].role, "");
        }
        let result = json!({"title":"Review requested","status":"completed"});
        progress.apply(super::acp_tool("call", &result, true).unwrap());
        assert_eq!(progress.agents[0].status, "launched");
        assert_eq!(progress.agents[1].status, "launched");
        assert_eq!(progress.agents[0].name, "review");
        assert_eq!(progress.agents[0].batch_total, Some(2));
        let mut swarm =
            json!({"title":"Running swarm","rawInput":{"action":"list","n":2,"name":"Crew"}});
        assert!(acp_tool("swarm", &swarm).is_none());
        swarm["rawInput"]["action"] = json!("add");
        progress.apply(acp_tool("swarm", &swarm).unwrap());
        assert_eq!(progress.agents.len(), 4);
        assert_eq!(progress.agents[2].name, "Crew");
        assert_eq!(progress.agents[2].role, "swarm worker");
        assert_eq!(progress.agents[3].batch_position, Some(2));
        assert_eq!(progress.agents[3].batch_total, Some(2));
    }

    #[test]
    fn invoke_subagent_single_uses_reported_fields() {
        let mut progress = Progress::default();
        let state = json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{"Role":"Researcher","TypeName":"explore","Prompt":"Find the bug","Model":"gemini-test","rawOutput":{"secret":"ignored"}}
        });
        progress.apply(acp_tool("call1", &state).unwrap());
        assert_eq!(progress.agents.len(), 1);
        let agent = &progress.agents[0];
        assert_eq!(agent.id, "call1/0");
        assert_eq!(agent.name, "Researcher");
        assert_eq!(agent.role, "explore");
        assert_eq!(agent.task.as_deref(), Some("Find the bug"));
        assert_eq!(agent.model.as_deref(), Some("gemini-test"));
        assert_eq!(agent.launch_title.as_deref(), Some("Run invoke_subagent"));
        assert_eq!(agent.launch_group.as_deref(), Some("call1"));
        assert_eq!(agent.batch_position, None);
        assert_eq!(agent.batch_total, None);
        assert_eq!(agent.status, "launching");
        // A later partial field update merges into the same child, filling
        // omitted fields from the old record.
        let mut updated = state.clone();
        updated["status"] = json!("completed");
        updated["rawInput"] = json!({"Prompt":"Find the other bug"});
        progress.apply(super::acp_tool("call1", &updated, true).unwrap());
        assert_eq!(progress.agents.len(), 1);
        assert_eq!(
            progress.agents[0].task.as_deref(),
            Some("Find the other bug")
        );
        assert_eq!(progress.agents[0].name, "Researcher");
        assert_eq!(progress.agents[0].role, "explore");
        assert_eq!(progress.agents[0].model.as_deref(), Some("gemini-test"));
        assert_eq!(progress.agents[0].status, "launched");
        // Omitted optional fields stay absent rather than invented.
        let bare = json!({"title":"Run invoke_subagent","rawInput":{"Role":"Solo"}});
        progress.apply(acp_tool("call2", &bare).unwrap());
        let solo = progress.agents.iter().find(|a| a.id == "call2/0").unwrap();
        assert_eq!(solo.role, "");
        assert_eq!(solo.task, None);
        assert_eq!(solo.model, None);
        // Without Role the sanitized launch title is the fallback name.
        let titled = json!({"title":"Run invoke_subagent","rawInput":{"TypeName":"review"}});
        progress.apply(acp_tool("call3", &titled).unwrap());
        let fallback = progress.agents.iter().find(|a| a.id == "call3/0").unwrap();
        assert_eq!(fallback.name, "Run invoke_subagent");
        assert_eq!(fallback.role, "review");
    }

    #[test]
    fn invoke_subagent_batch_inherits_top_level_fields() {
        let mut progress = Progress::default();
        let state = json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{
                "TypeName":"explore","Model":"shared-model","Prompt":"shared prompt",
                "Subagents":[
                    {"Role":"Alpha"},
                    {"Role":"Beta","Prompt":"own prompt","Model":"own-model"},
                    {"Role":"Alpha"}
                ]
            }
        });
        progress.apply(acp_tool("batch", &state).unwrap());
        assert_eq!(progress.agents.len(), 3);
        assert_eq!(progress.agents[0].task.as_deref(), Some("shared prompt"));
        assert_eq!(progress.agents[0].model.as_deref(), Some("shared-model"));
        assert_eq!(progress.agents[0].role, "explore");
        assert_eq!(progress.agents[1].task.as_deref(), Some("own prompt"));
        assert_eq!(progress.agents[1].model.as_deref(), Some("own-model"));
        // Duplicate display names still get distinct stable identities.
        assert_eq!(progress.agents[2].name, "Alpha");
        assert_ne!(progress.agents[0].id, progress.agents[2].id);
        assert!(progress.agents.iter().all(|a| a.batch_total == Some(3)));
        // Repeating the identical event is idempotent.
        progress.apply(acp_tool("batch", &state).unwrap());
        assert_eq!(progress.agents.len(), 3);
        // A shorter roster does not remove recorded children.
        let short = json!({"title":"Run invoke_subagent","status":"completed","rawInput":{"Subagents":[{"Role":"Alpha"}]}});
        progress.apply(acp_tool("batch", &short).unwrap());
        assert_eq!(progress.agents.len(), 3);
        assert_eq!(progress.agents[0].status, "launched");
        assert_eq!(progress.agents[0].batch_total, Some(3));
        // Completing the full roster launches every child...
        let mut completed = state.clone();
        completed["status"] = json!("completed");
        progress.apply(acp_tool("batch", &completed).unwrap());
        assert!(progress.agents.iter().all(|a| a.status == "launched"));
        // ...and a delayed launching snapshot cannot regress them.
        progress.apply(acp_tool("batch", &state).unwrap());
        assert!(progress.agents.iter().all(|a| a.status == "launched"));
        // Growing the roster reconciles every member's total.
        let grown = json!({"title":"Run invoke_subagent","status":"completed","rawInput":{"Subagents":[{"Role":"Alpha"},{"Role":"Beta"},{"Role":"Alpha"},{"Role":"Gamma"}]}});
        progress.apply(acp_tool("batch", &grown).unwrap());
        assert_eq!(progress.agents.len(), 4);
        assert!(progress.agents.iter().all(|a| a.batch_total == Some(4)));
        assert_eq!(progress.agents[3].batch_position, Some(4));
        // A roster-free known update advances the whole group only.
        let done = json!({"title":"Run invoke_subagent","status":"failed"});
        progress.apply(super::acp_tool("batch", &done, true).unwrap());
        assert!(progress.agents.iter().all(|a| a.status == "failed"));
        assert_eq!(progress.agents[0].name, "Alpha");
        assert_eq!(progress.agents[3].name, "Gamma");
        assert_eq!(progress.agents.len(), 4);
        // ...and a delayed launching group update cannot regress it.
        let delayed = json!({"title":"Run invoke_subagent","status":"in_progress"});
        progress.apply(super::acp_tool("batch", &delayed, true).unwrap());
        assert!(progress.agents.iter().all(|a| a.status == "failed"));
    }

    #[test]
    fn swarm_add_expands_tasks_n_and_single_worker() {
        let mut progress = Progress::default();
        let state = json!({
            "title":"Running swarm","status":"in_progress",
            "rawInput":{"action":"add","name":"Crew","brief":"base brief","tasks":["first task","second task"],"n":3,"model":"swarm-model"}
        });
        progress.apply(acp_tool("swarm", &state).unwrap());
        assert_eq!(progress.agents.len(), 3);
        assert_eq!(progress.agents[0].name, "Crew");
        assert_eq!(progress.agents[0].role, "swarm worker");
        assert_eq!(progress.agents[0].task.as_deref(), Some("first task"));
        assert_eq!(progress.agents[1].task.as_deref(), Some("second task"));
        assert_eq!(progress.agents[2].task.as_deref(), Some("base brief"));
        assert!(
            progress
                .agents
                .iter()
                .all(|a| a.model.as_deref() == Some("swarm-model"))
        );
        assert!(progress.agents.iter().all(|a| a.name == "Crew"));
        assert_eq!(progress.agents[2].batch_position, Some(3));
        assert_eq!(progress.agents[2].batch_total, Some(3));
        assert_eq!(
            progress.agents[0].launch_title.as_deref(),
            Some("Running swarm")
        );
        // The greater of the non-empty task count and n wins.
        let tasks_only = json!({"title":"Running swarm","rawInput":{"action":"add","name":"Crew","brief":"b","tasks":["one","",{"Prompt":"three"}]}});
        progress.apply(acp_tool("swarm2", &tasks_only).unwrap());
        let crew = progress
            .agents
            .iter()
            .filter(|a| a.launch_group.as_deref() == Some("swarm2"))
            .collect::<Vec<_>>();
        assert_eq!(crew.len(), 2);
        assert_eq!(crew[0].task.as_deref(), Some("one"));
        assert_eq!(crew[1].task.as_deref(), Some("three"));
        // A single worker has no batch membership.
        let single = json!({"title":"Running swarm","rawInput":{"action":"add","name":"Solo","brief":"only brief","n":1}});
        progress.apply(acp_tool("swarm3", &single).unwrap());
        let solo = progress
            .agents
            .iter()
            .find(|a| a.launch_group.as_deref() == Some("swarm3"))
            .unwrap();
        assert_eq!(solo.name, "Solo");
        assert_eq!(solo.task.as_deref(), Some("only brief"));
        assert_eq!(solo.batch_position, None);
        assert_eq!(solo.batch_total, None);
        // Other swarm actions are not launches.
        for action in ["list", "remove", "status"] {
            let other =
                json!({"title":"Running swarm","rawInput":{"action":action,"n":2,"name":"Crew"}});
            assert!(acp_tool("swarmx", &other).is_none(), "{action}");
        }
    }

    #[test]
    fn antigravity_fields_are_sanitized_and_capped() {
        let mut progress = Progress::default();
        let long_role = "R".repeat(200);
        let long_prompt = format!("Bearer abcdefghijk {}", "p\u{202e}rompt ".repeat(80));
        let state = json!({
            "title":"Run invoke_subagent","status":"in_progress",
            "rawInput":{
                "Role":"  Agent\u{2066} One\t",
                "TypeName":long_role,
                "Prompt":long_prompt,
                "Model":format!("model\u{202a} {}", "m".repeat(200))
            }
        });
        progress.apply(acp_tool("call", &state).unwrap());
        let agent = &progress.agents[0];
        assert_eq!(agent.name, "Agent One");
        assert_eq!(agent.role.chars().count(), 80);
        assert_eq!(agent.model.as_ref().unwrap().chars().count(), 80);
        let task = agent.task.as_ref().unwrap();
        assert!(task.chars().count() <= 512, "{}", task.chars().count());
        assert!(!task.contains("abcdefghijk"), "{task}");
        assert!(
            !task
                .chars()
                .any(|c| c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c))
        );
        assert!(task.starts_with("[REDACTED]") || !task.contains("Bearer abcdefghijk"));
        // Launch titles and status labels use the 80-character cap too.
        let titled = json!({"title":format!("Run invoke_subagent {}", "t".repeat(200)),"rawInput":{"Role":"Solo"}});
        progress.apply(acp_tool("call2", &titled).unwrap());
        let titled_agent = progress.agents.iter().find(|a| a.id == "call2/0").unwrap();
        assert_eq!(
            titled_agent.launch_title.as_ref().unwrap().chars().count(),
            80
        );
    }

    #[test]
    fn batch_totals_and_group_updates_merge_retained_children() {
        let mut progress = Progress::default();
        let three = json!({
            "title":"Run invoke_subagent",
            "rawInput":{"Subagents":[{"Role":"A"},{"Role":"B"},{"Role":"C"}]}
        });
        progress.apply(acp_tool("group", &three).unwrap());
        assert!(progress.agents.iter().all(|a| a.batch_total == Some(3)));
        // A shorter roster retains the removed child and its group total.
        let shorter = json!({
            "title":"Run invoke_subagent","status":"completed",
            "rawInput":{"Subagents":[{"Role":"A2"},{"Role":"B2"}]}
        });
        progress.apply(acp_tool("group", &shorter).unwrap());
        assert_eq!(progress.agents.len(), 3);
        assert_eq!(progress.agents[0].name, "A2");
        assert_eq!(progress.agents[1].name, "B2");
        assert_eq!(progress.agents[2].name, "C");
        assert!(
            progress.agents.iter().all(|a| a.batch_total == Some(3)),
            "{:?}",
            progress
                .agents
                .iter()
                .map(|a| a.batch_total)
                .collect::<Vec<_>>()
        );
        // Growing the roster reconciles every member's total and position.
        let four = json!({
            "title":"Run invoke_subagent","status":"completed",
            "rawInput":{"Subagents":[{"Role":"A"},{"Role":"B"},{"Role":"C"},{"Role":"D"}]}
        });
        progress.apply(acp_tool("group", &four).unwrap());
        assert_eq!(progress.agents.len(), 4);
        assert_eq!(
            progress
                .agents
                .iter()
                .map(|a| a.batch_position)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4)]
        );
        assert!(progress.agents.iter().all(|a| a.batch_total == Some(4)));
        // A launch-group update merges status, totals, and title by parent ID.
        progress.apply(Update::AgentsGroup {
            group_id: "group".into(),
            status: "failed".into(),
            batch_total: Some(6),
            launch_title: Some("Renamed launch".into()),
        });
        assert!(progress.agents.iter().all(|a| a.status == "failed"));
        assert!(progress.agents.iter().all(|a| a.batch_total == Some(6)));
        assert!(
            progress
                .agents
                .iter()
                .all(|a| a.launch_title.as_deref() == Some("Renamed launch"))
        );
        assert_eq!(progress.agents.len(), 4);
        // Updates for absent groups do not add placeholders.
        progress.apply(Update::AgentsGroup {
            group_id: "absent".into(),
            status: "launched".into(),
            batch_total: Some(2),
            launch_title: None,
        });
        assert_eq!(progress.agents.len(), 4);
        // A delayed launching group update cannot regress a terminal status.
        progress.apply(Update::AgentsGroup {
            group_id: "group".into(),
            status: "launching".into(),
            batch_total: None,
            launch_title: None,
        });
        assert!(progress.agents.iter().all(|a| a.status == "failed"));
    }

    #[test]
    fn swarm_fields_are_sanitized_and_capped() {
        let mut progress = Progress::default();
        let state = json!({
            "name":"swarm",
            "title":format!("Running swarm {}", "t".repeat(200)),
            "status":"in_progress",
            "rawInput":{
                "action":"add",
                "name":format!("Crew\u{2066} {}", "n".repeat(200)),
                "brief":format!("Bearer abcdefghijk {}", "b\u{202e}".repeat(300)),
                "tasks":[format!("task\u{202e} {}", "x".repeat(600)), "second"],
                "n":3,
                "model":format!("model\u{202a} {}", "m".repeat(200))
            }
        });
        progress.apply(acp_tool("swarm", &state).unwrap());
        assert_eq!(progress.agents.len(), 3);
        assert!(progress.agents.iter().all(|a| a.role == "swarm worker"));
        assert!(progress.agents.iter().all(|a| {
            let name = &a.name;
            name.starts_with("Crew")
                && name.chars().count() <= 80
                && !name.chars().any(|c| c.is_control() || c == '\u{2066}')
        }));
        assert!(progress.agents.iter().all(|a| {
            let model = a.model.as_ref().unwrap();
            model.chars().count() <= 80 && !model.chars().any(|c| c.is_control() || c == '\u{202a}')
        }));
        assert!(progress.agents.iter().all(|a| {
            let title = a.launch_title.as_ref().unwrap();
            title.chars().count() <= 80 && !title.chars().any(char::is_control)
        }));
        let first_task = progress.agents[0].task.as_ref().unwrap();
        assert!(first_task.starts_with("task"));
        assert!(first_task.chars().count() <= 512);
        assert!(!first_task.contains("abcdefghijk"));
        assert!(
            !first_task
                .chars()
                .any(|c| c.is_control() || c == '\u{202e}')
        );
        assert_eq!(progress.agents[1].task.as_deref(), Some("second"));
        let brief_task = progress.agents[2].task.as_ref().unwrap();
        assert!(brief_task.chars().count() <= 512);
        assert!(!brief_task.contains("abcdefghijk"));
        assert!(
            !brief_task
                .chars()
                .any(|c| c.is_control() || c == '\u{202e}')
        );
    }

    #[test]
    fn agent_cap_keeps_updates_to_retained_children() {
        let mut progress = Progress::default();
        let entries: Vec<Value> = (0..130).map(|i| json!({"Role":format!("r{i}")})).collect();
        let state = json!({"title":"Run invoke_subagent","rawInput":{"Subagents":entries}});
        progress.apply(acp_tool("big", &state).unwrap());
        assert_eq!(progress.agents.len(), 128);
        assert_eq!(progress.agents[0].batch_total, Some(130));
        // Updates to retained entries still land at the cap.
        let mut renamed = state.clone();
        renamed["rawInput"]["Subagents"][0]["Role"] = json!("renamed");
        progress.apply(acp_tool("big", &renamed).unwrap());
        assert_eq!(progress.agents.len(), 128);
        assert_eq!(progress.agents[0].name, "renamed");
    }

    #[test]
    fn codex_progress_reroute_clears_only_current_context() {
        let mut params = json!({"threadId":"a","turnId":"b","fromModel":"x","toModel":"y"});
        let method = "model/rerouted";
        assert_eq!(
            codex(method, &params, "a", "b"),
            Some(Update::Context(None))
        );
        assert_eq!(codex(method, &params, "a", "old"), None);
        params["toModel"] = Value::Null;
        assert_eq!(codex(method, &params, "a", "b"), None);
    }

    #[test]
    fn codex_progress_is_turn_scoped_and_independent_of_billing() {
        let mut p = Progress::default();
        let mut params = json!({"threadId":"a", "turnId":"b", "tokenUsage":{
            "total":{"totalTokens":900000}, "last":{"totalTokens":169240},
            "modelContextWindow":272000
        }});
        let usage = "thread/tokenUsage/updated";
        assert!(codex(usage, &params, "old", "b").is_none());
        assert!(codex(usage, &params, "a", "old").is_none());
        p.apply(codex(usage, &params, "a", "b").unwrap());
        assert_eq!(p.context.unwrap().percent(), Some(62));
        params["plan"] = json!([{"step":"Test\nsuite","status":"inProgress"}]);
        for _ in 0..2 {
            p.apply(codex("turn/plan/updated", &params, "a", "b").unwrap());
        }
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.entries[0].text, "Test suite");
        assert_eq!(p.context.unwrap().used, 169240);
        params["tokenUsage"]["last"] = Value::Null;
        assert!(codex(usage, &params, "a", "b").is_none());
        p.apply(Update::Context(None));
        assert_eq!(p.entries.len(), 1);
        params["plan"] = json!([]);
        p.apply(codex("turn/plan/updated", &params, "a", "b").unwrap());
        assert_eq!(p, Progress::default());
    }

    #[test]
    fn acp_replaces_only_complete_valid_updates() {
        let mut p = Progress::default();
        let plan = |entries| acp(&json!({"sessionUpdate":"plan","entries":entries}));
        let entry = json!({"status":"in_progress","content":"x".repeat(900)});
        p.apply(plan(json!([entry])).unwrap());
        assert_eq!(p.entries[0].text.len(), 512);
        assert!(plan(json!([entry, {}])).is_none());
        assert!(plan(json!([{"status":"completed","content":" "}])).is_none());
        for size in [Value::Null, json!(0)] {
            p.apply(acp(&json!({"sessionUpdate":"usage_update","used":0,"size":size})).unwrap());
            assert_eq!(p.context.unwrap().percent(), None);
        }
        assert!(acp(&json!({"sessionUpdate":"usage_update","size":20})).is_none());
        assert!(acp(&json!({"sessionUpdate":"usage_update","used":2,"size":-1})).is_none());
        p.apply(acp(&json!({"sessionUpdate":"usage_update","used":0,"size":100})).unwrap());
        assert_eq!(p.context.unwrap().percent(), Some(0));
        assert_eq!(p.entries[0].status, Status::Active);
        p.apply(plan(json!([])).unwrap());
        assert!(p.entries.is_empty());
        assert!(p.context.is_some());
        p.apply(Update::Reset);
        assert_eq!(p, Progress::default());
    }

    fn update_steps(title: &str, steps: Value) -> Option<Update> {
        let call = json!({"title": title, "rawInput": {"steps": steps}});
        antigravity_checklist(&call, &call)
    }

    fn step(title: &str, status: &str) -> Value {
        json!({"title": title, "status": status})
    }

    #[test]
    fn antigravity_update_steps_recognition_and_status_mapping() {
        let steps = json!([
            step("First", "pending"),
            step("Second", "in_progress"),
            step("Third", "done"),
            step("Fourth", "completed"),
        ]);
        let expected = Some(Update::Checklist(vec![
            Entry {
                text: "First".into(),
                status: Status::Pending,
            },
            Entry {
                text: "Second".into(),
                status: Status::Active,
            },
            Entry {
                text: "Third".into(),
                status: Status::Completed,
            },
            Entry {
                text: "Fourth".into(),
                status: Status::Completed,
            },
        ]));
        for title in [
            "Run update_steps",
            "Running update_steps",
            "update_steps",
            "update-steps",
            "Update Steps",
        ] {
            assert_eq!(update_steps(title, steps.clone()), expected, "{title}");
        }
        for call in [
            json!({"name": "update_steps", "rawInput": {"steps": steps}}),
            json!({"toolName": "update_steps", "rawInput": {"steps": steps}}),
            json!({"_meta": {"toolName": "update_steps"}, "rawInput": {"steps": steps}}),
        ] {
            assert_eq!(antigravity_checklist(&call, &call), expected, "{call}");
        }
        let call = json!({
            "_meta": {"antigravity": {"swarm": {"tool": "update_steps"}}},
            "title": "something else",
            "rawInput": {"steps": steps},
        });
        assert_eq!(antigravity_checklist(&call, &call), expected);
        for title in ["update_plan", "update_steps_extra", "swarm"] {
            assert_eq!(update_steps(title, steps.clone()), None, "{title}");
        }
    }

    #[test]
    fn antigravity_update_steps_rejects_unsupported_statuses() {
        for status in ["failed", "skipped", "cancelled", "inProgress", "DONE", ""] {
            assert_eq!(
                update_steps("update_steps", json!([step("Task", status)])),
                None,
                "{status}"
            );
        }
        // Antigravity-only aliases stay out of the ACP plan and Codex paths.
        assert!(
            acp(&json!({"sessionUpdate": "plan", "entries": [
                {"content": "Task", "status": "done"}
            ]}))
            .is_none()
        );
        assert!(
            codex(
                "turn/plan/updated",
                &json!({"threadId": "a", "turnId": "b", "plan": [
                    {"step": "Task", "status": "done"}
                ]}),
                "a",
                "b",
            )
            .is_none()
        );
        assert!(
            acp(&json!({"sessionUpdate": "plan", "entries": [
                {"content": "Task", "status": "inProgress"}
            ]}))
            .is_none()
        );
        assert!(
            codex(
                "turn/plan/updated",
                &json!({"threadId": "a", "turnId": "b", "plan": [
                    {"step": "Task", "status": "in_progress"}
                ]}),
                "a",
                "b",
            )
            .is_none()
        );
    }

    #[test]
    fn antigravity_update_steps_sanitizes_labels_and_enforces_limits() {
        let long =
            update_steps("update_steps", json!([step(&"x".repeat(900), "pending")])).unwrap();
        let Update::Checklist(entries) = long else {
            panic!("expected checklist");
        };
        assert_eq!(entries[0].text.len(), 512);

        let messy = update_steps(
            "update_steps",
            json!([step("  a\u{202e}b\tc\u{2066}d  ", "pending")]),
        )
        .unwrap();
        let Update::Checklist(entries) = messy else {
            panic!("expected checklist");
        };
        assert_eq!(entries[0].text, "a b c d");

        for label in ["", "   ", "\t\n"] {
            assert_eq!(
                update_steps("update_steps", json!([step(label, "pending")])),
                None,
                "{label:?}"
            );
        }

        let max: Vec<Value> = (0..512).map(|_| step("Task", "pending")).collect();
        assert!(update_steps("update_steps", Value::Array(max)).is_some());
        let over: Vec<Value> = (0..513).map(|_| step("Task", "pending")).collect();
        assert_eq!(update_steps("update_steps", Value::Array(over)), None);
    }

    #[test]
    fn antigravity_update_steps_rejects_malformed_payloads() {
        let state = json!({"title": "Run update_steps"});
        for update in [
            json!({"title": "Run update_steps"}),
            json!({"title": "Run update_steps", "rawInput": "steps"}),
            json!({"title": "Run update_steps", "rawInput": {}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": {}}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": "x"}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": ["Task"]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [42]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [null]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [{"status": "pending"}]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [{"title": 7, "status": "pending"}]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [{"title": "Task"}]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [{"title": "Task", "status": 1}]}}),
            json!({"title": "Run update_steps", "rawInput": {"steps": [
                {"title": "Good", "status": "pending"},
                {"title": "Bad", "status": "failed"},
            ]}}),
        ] {
            assert_eq!(antigravity_checklist(&state, &update), None, "{update}");
        }
    }

    #[test]
    fn antigravity_update_steps_replaces_clears_and_never_replays() {
        let mut progress = Progress::default();
        let initial: Vec<Value> = (1..=9)
            .map(|i| step(&format!("Initial {i}"), "pending"))
            .collect();
        progress.apply(update_steps("Run update_steps", json!(initial)).unwrap());
        assert_eq!(progress.entries.len(), 9);

        let replacement = json!([
            step("Replacement 1", "done"),
            step("Replacement 2", "done"),
            step("Replacement 3", "completed"),
        ]);
        progress.apply(update_steps("update_steps", replacement).unwrap());
        assert_eq!(progress.entries.len(), 3);
        assert_eq!(progress.entries[0].text, "Replacement 1");
        assert!(
            progress
                .entries
                .iter()
                .all(|e| e.status == Status::Completed)
        );

        // An invalid list leaves the previous checklist intact.
        assert_eq!(
            update_steps("update_steps", json!([step("Bad", "skipped")])),
            None
        );
        assert_eq!(progress.entries.len(), 3);
        assert_eq!(progress.entries[0].text, "Replacement 1");

        // An explicitly empty list clears the checklist.
        assert_eq!(
            update_steps("update_steps", json!([])),
            Some(Update::Checklist(vec![]))
        );
        progress.apply(update_steps("update_steps", json!([])).unwrap());
        assert!(progress.entries.is_empty());

        // A status-only update returns nothing even when the accumulated
        // state still carries the earlier steps payload.
        let state = json!({
            "title": "Run update_steps",
            "rawInput": {"steps": [step("Stale", "pending")]},
        });
        let late = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "old",
            "status": "completed",
        });
        assert_eq!(antigravity_checklist(&state, &late), None);
        let late_with_other_input = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "old",
            "rawInput": {"other": true},
        });
        assert_eq!(antigravity_checklist(&state, &late_with_other_input), None);

        // update_steps is a checklist, never a subagent launch.
        assert_eq!(acp_tool("call", &state), None);
    }
}
