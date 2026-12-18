//! Ephemeral provider telemetry. Never part of usage accounting or replay.
use serde_json::Value;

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
    Reset,
    AnswerContinuation,
    Context(Option<Context>),
    Checklist(Vec<Entry>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Progress {
    pub notice: Option<String>,
    pub context: Option<Context>,
    pub agents: Vec<Agent>,
    pub entries: Vec<Entry>,
}

impl Progress {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Agents(agents) => {
                for mut a in agents {
                    if let Some(old) = self.agents.iter_mut().find(|old| old.id == a.id) {
                        if a.name.is_empty() {
                            a.name.clone_from(&old.name);
                        }
                        if a.role.is_empty() {
                            a.role.clone_from(&old.role);
                        }
                        // Delayed launch notifications can fill in identity, but
                        // cannot undo a later child status.
                        if launch_phase(&a.status) < launch_phase(&old.status)
                            || (a.spawn_snapshot
                                && matches!(
                                    old.status.as_str(),
                                    "completed" | "failed" | "cancelled" | "shutdown"
                                ))
                        {
                            a.status.clone_from(&old.status);
                        }
                        *old = a;
                    } else if self.agents.len() < 128 {
                        self.agents.push(a);
                    }
                }
            }
            Update::AnswerContinuation => {
                self.entries.clear();
                self.agents.clear();
            }
            Update::ProviderNotice(value) => self.notice = value,
            Update::Reset => *self = Self::default(),
            Update::Context(value) => self.context = value,
            Update::Checklist(entries) => self.entries = entries,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Agent {
    id: String,
    spawn_snapshot: bool,
    pub name: String,
    pub role: String,
    pub status: String,
}

pub(crate) fn opencode_child(id: &str, child: &serde_json::Value) -> Update {
    Update::Agents(vec![Agent {
        id: format!("opencode/{id}"),
        spawn_snapshot: child["status"].is_null(),
        name: clean(child["title"].as_str().unwrap_or(id)),
        role: format!(
            "depth {} · parent {}",
            child["depth"].as_u64().unwrap_or(1),
            clean(child["parentID"].as_str().unwrap_or("?"))
        ),
        status: clean(child["status"].as_str().unwrap_or("started")),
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

fn clean(s: &str) -> String {
    crate::log_redaction::redact_secrets(s)
        .chars()
        .take(80)
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .collect::<String>()
        .trim()
        .to_owned()
}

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
    })
}

pub(crate) fn acp_tool(id: &str, state: &Value, known: bool) -> Option<Update> {
    let input = &state["rawInput"];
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
    let tool = tool
        .strip_prefix("running")
        .or_else(|| tool.strip_prefix("run"))
        .unwrap_or(&tool)
        .trim_end_matches('?');
    let swarm_add = tool == "swarm"
        && swarm["action"]
            .as_str()
            .or_else(|| input["action"].as_str())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("add"));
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
    let status = match state["status"].as_str() {
        Some("completed") => "launched",
        Some("failed") => "failed",
        _ => "launching",
    };
    let mut a = agent(id, input, status)?;
    if !known && a.name.is_empty() {
        a.name = clean(title);
    }
    if swarm_add {
        let count = input["n"].as_u64().unwrap_or_default().max(
            input["tasks"]
                .as_array()
                .map_or(0, |tasks| tasks.len() as u64),
        );
        if count > 1 {
            a.role = format!("batch of {count} {}", a.role);
        }
    } else if let Some(list) = input["agents"]
        .as_array()
        .or_else(|| input["subagents"].as_array())
        .or_else(|| input["subAgents"].as_array())
        .or_else(|| input["Agents"].as_array())
        .or_else(|| input["Subagents"].as_array())
    {
        let names = list
            .iter()
            .take(5)
            .filter_map(|entry| {
                entry["name"]
                    .as_str()
                    .or_else(|| entry["role"].as_str())
                    .or_else(|| entry["Role"].as_str())
            })
            .map(clean)
            .collect::<Vec<_>>()
            .join(", ");
        a.role = format!("batch of {} {}", list.len(), clean(&names));
    }
    Some(Update::Agents(vec![a]))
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

fn checklist(items: &Value, field: &str, active: &str) -> Option<Update> {
    let items = items.as_array()?;
    if items.len() > 512 {
        return None;
    }
    let entries = items
        .iter()
        .map(|item| {
            let status = match item["status"].as_str()? {
                "pending" => Status::Pending,
                "completed" => Status::Completed,
                s if s == active => Status::Active,
                _ => return None,
            };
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
        "plan" => checklist(&update["entries"], "content", "in_progress"),
        _ => None,
    }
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
        "turn/plan/updated" => checklist(&params["plan"], "step", "inProgress"),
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
        for _ in 0..2 {
            progress.apply(acp_tool("batch", &batch).unwrap());
        }
        assert_eq!(progress.agents.len(), 2);
        progress.apply(acp_tool("batch", &starting).unwrap());
        assert_eq!(progress.agents[1].status, "launched");
        assert!(progress.agents[1].role.contains("batch of 2"));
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
        progress.apply(Update::AnswerContinuation);
        assert_eq!(
            progress,
            Progress {
                context,
                ..Default::default()
            }
        );
        progress.apply(Update::Reset);
        assert_eq!(progress, Progress::default());
    }

    #[test]
    fn native_acp_launches() {
        let mut progress = Progress::default();
        for title in ["Running invoke_subagent", "Running start_subagent"] {
            progress.apply(acp_tool("call", &json!({"title":title,"rawInput":{"Subagents":[{"Role":"review"},{"Role":"test"}]}})).unwrap());
            assert_eq!(progress.agents[0].role, "batch of 2 review, test");
        }
        let result = json!({"title":"Review requested","status":"completed"});
        progress.apply(super::acp_tool("call", &result, true).unwrap());
        assert_eq!(progress.agents[0].status, "launched");
        assert_eq!(progress.agents[0].role, "batch of 2 review, test");
        let mut swarm =
            json!({"title":"Running swarm","rawInput":{"action":"list","n":2,"role":"worker"}});
        assert!(acp_tool("swarm", &swarm).is_none());
        swarm["rawInput"]["action"] = json!("add");
        progress.apply(acp_tool("swarm", &swarm).unwrap());
        assert_eq!(progress.agents[1].role, "batch of 2 worker");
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
}
