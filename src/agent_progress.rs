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
    Reset,
    Context(Option<Context>),
    Checklist(Vec<Entry>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Progress {
    pub context: Option<Context>,
    pub entries: Vec<Entry>,
}

impl Progress {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Reset => *self = Self::default(),
            Update::Context(value) => self.context = value,
            Update::Checklist(entries) => self.entries = entries,
        }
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
        "turn/plan/updated" => checklist(&params["plan"], "step", "inProgress"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
