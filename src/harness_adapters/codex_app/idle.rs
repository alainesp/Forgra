use crate::agent_progress::{self, Progress, Update};
use crate::codex_semantic::{
    ToolPhase, codex_item_is_turn_progress, codex_notification_item, tool_event,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::time::Duration;
use tokio::time::Instant;

pub(super) struct Idle {
    last: Instant,
    pub grace: bool,
    running: HashSet<String>,
    finished: HashSet<String>,
    snapshots: HashMap<String, HashMap<&'static str, u64>>,
    requests: HashSet<Value>,
    children: Progress,
}

impl Idle {
    pub fn new() -> Self {
        Self {
            last: Instant::now(),
            grace: false,
            running: HashSet::new(),
            finished: HashSet::new(),
            snapshots: HashMap::new(),
            requests: HashSet::new(),
            children: Progress::default(),
        }
    }

    pub fn progress(&mut self) {
        self.last = Instant::now();
        self.grace = false;
    }

    pub fn elapsed(&self) -> Duration {
        self.last.elapsed()
    }

    pub fn remaining(&self, ordinary: Duration) -> Duration {
        let interval = if self.running.is_empty() {
            ordinary
        } else {
            Duration::from_secs(3600)
        };
        interval
            .saturating_mul(if self.grace { 2 } else { 1 })
            .saturating_sub(self.elapsed())
    }

    pub fn request(&mut self, id: &Value) -> bool {
        (id.is_number() || nonempty(id)) && self.requests.insert(id.clone())
    }

    fn changed(&mut self, id: &str, field: &'static str, value: &Value) -> bool {
        if !(nonempty(value)
            || value.as_array().is_some_and(|a| !a.is_empty())
            || value.as_object().is_some_and(|o| !o.is_empty()))
        {
            return false;
        }
        // Fingerprint the borrowed JSON without retaining another copy of the output.
        let fingerprint = self.snapshots.hasher().hash_one(value);
        self.snapshots
            .entry(id.to_owned())
            .or_default()
            .insert(field, fingerprint)
            != Some(fingerprint)
    }

    pub fn observe(&mut self, method: &str, p: &Value, thread: &str, turn: &str) -> bool {
        if turn.trim().is_empty()
            || p.get("turnId")
                .or_else(|| p.get("turn_id"))
                .is_none_or(|v| v != turn)
            || p.get("threadId")
                .or_else(|| p.get("thread_id"))
                .is_some_and(|v| v != thread)
        {
            return false;
        }
        let id = p["itemId"]
            .as_str()
            .or_else(|| p["item_id"].as_str())
            .unwrap_or_default();
        match method {
            "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/agentMessage/delta"
            | "item/plan/delta" => nonempty(&p["delta"]),
            "item/commandExecution/outputDelta"
            | "command/exec/outputDelta"
            | "process/outputDelta"
            | "item/fileChange/outputDelta" => {
                !self.finished.contains(id) && (nonempty(&p["delta"]) || nonempty(&p["output"]))
            }
            "item/mcpToolCall/progress" => {
                !self.finished.contains(id)
                    && nonempty(&p["message"])
                    && self.changed(id, "message", &p["message"])
            }
            "turn/plan/updated" => {
                p["plan"]
                    .as_array()
                    .is_some_and(|a| a.iter().all(|entry| nonempty(&entry["step"])))
                    && self.changed("", "plan", &p["plan"])
            }
            "turn/diff/updated" => nonempty(&p["diff"]) && self.changed("", "diff", &p["diff"]),
            "item/fileChange/patchUpdated" => {
                !self.finished.contains(id)
                    && p["changes"].is_array()
                    && self.changed(id, "changes", &p["changes"])
            }
            "item/started" | "item/updated" | "item/completed" | "rawResponseItem/completed" => {
                let Some(item) = codex_notification_item(p) else {
                    return false;
                };
                let mut changed = false;
                if let Some(update @ Update::Agents(_)) =
                    agent_progress::codex(method, p, thread, turn)
                {
                    let before = self.children.agents.clone();
                    self.children.apply(update);
                    changed = before.iter().map(|a| &a.status).ne(self
                        .children
                        .agents
                        .iter()
                        .map(|a| &a.status));
                }
                if let Some(event) = tool_event(method, p, thread, turn) {
                    if self.finished.contains(event.id) {
                        return changed;
                    }
                    match event.phase {
                        ToolPhase::Finished => {
                            self.running.remove(event.id);
                            self.finished.insert(event.id.into());
                            self.snapshots.remove(event.id);
                            return true;
                        }
                        ToolPhase::Running => changed |= self.running.insert(event.id.into()),
                        _ => {}
                    }
                    changed |= self.output(event.id, item);
                } else if codex_item_is_turn_progress(item) {
                    changed |= self.output(item["id"].as_str().unwrap_or(id), item);
                }
                changed
            }
            _ => false,
        }
    }

    fn output(&mut self, id: &str, item: &Value) -> bool {
        let aggregated = if nonempty(&item["aggregatedOutput"]) {
            &item["aggregatedOutput"]
        } else {
            &item["aggregated_output"]
        };
        let mut changed = self.changed(id, "aggregatedOutput", aggregated);
        for field in ["text", "summary", "content", "output", "result", "changes"] {
            changed |= self.changed(id, field, &item[field]);
        }
        changed
    }
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::time::advance;

    const NORMAL: Duration = Duration::from_secs(600);
    const TOOL: Duration = Duration::from_secs(3600);

    #[tokio::test(start_paused = true)]
    async fn codex_idle_deadlines_share_one_clock() {
        let mut idle = Idle::new();
        advance(NORMAL).await;
        idle.grace = true;
        advance(NORMAL).await;
        assert_eq!(idle.remaining(NORMAL), Duration::ZERO);
        let call = |id, status| json!({"threadId":"t","turnId":"u","item":{"type":"commandExecution","id":id,"status":status}});
        assert!(!idle.observe("item/started", &call("a", "pending"), "t", "u"));
        assert_eq!(idle.remaining(NORMAL), Duration::ZERO);
        for id in ["a", "b"] {
            let start = call(id, "inProgress");
            assert!(idle.observe("item/updated", &start, "t", "u"));
            idle.progress();
            assert!(!idle.observe("item/started", &start, "t", "u"));
            assert!(!idle.grace);
            assert_eq!(idle.remaining(NORMAL), TOOL);
            advance(TOOL).await;
        }
        idle.grace = true;
        assert_eq!(idle.remaining(NORMAL), TOOL);
        advance(TOOL).await;
        assert_eq!(idle.remaining(NORMAL), Duration::ZERO);
        assert!(idle.observe("item/updated", &call("a", "failed"), "t", "u"));
        idle.progress();
        assert_eq!(idle.remaining(NORMAL), TOOL);
        let raw = json!({"threadId":"t","turnId":"u","item":{"type":"function_call_output","call_id":"b","output":"done"}});
        assert!(idle.observe("rawResponseItem/completed", &raw, "t", "u"));
        idle.progress();
        assert!(!idle.observe("rawResponseItem/completed", &raw, "t", "u"));
        assert!(!idle.observe("item/updated", &call("a", "running"), "t", "u"));
        assert!(!idle.observe("item/started", &call("b", "running"), "t", "u"));
        assert_eq!(idle.remaining(NORMAL), NORMAL);
    }

    #[tokio::test(start_paused = true)]
    async fn codex_idle_filters_noise_and_snapshots() {
        let mut idle = Idle::new();
        for _ in 0..600 {
            advance(Duration::from_secs(1)).await;
            for method in [
                "thread/tokenUsage/updated",
                "error",
                "thread/status/changed",
                "thread/settings/updated",
                "warning",
            ] {
                assert!(!idle.observe(method,&json!({"turnId":"u","willRetry":true,"error":{"codexErrorInfo":{"http":{"httpStatusCode":429}}}}),"t","u"));
            }
        }
        assert_eq!(idle.remaining(NORMAL), Duration::ZERO);
        for method in [
            "item/agentMessage/delta",
            "item/commandExecution/outputDelta",
            "item/reasoning/textDelta",
            "item/plan/delta",
        ] {
            for p in [
                json!({"delta":"x"}),
                json!({"turnId":"old","delta":"x"}),
                json!({"turnId":"u","delta":""}),
            ] {
                assert!(!idle.observe(method, &p, "t", "u"));
            }
            for _ in 0..2 {
                assert!(idle.observe(method, &json!({"turnId":"u","delta":"x"}), "t", "u"));
            }
        }
        for (method, p) in [
            (
                "item/updated",
                json!({"turnId":"u","item":{"type":"agentMessage","text":"hello"}}),
            ),
            (
                "turn/plan/updated",
                json!({"turnId":"u","plan":[{"step":"write"}]}),
            ),
            ("turn/diff/updated", json!({"turnId":"u","diff":"diff"})),
            (
                "item/fileChange/patchUpdated",
                json!({"turnId":"u","changes":[{"path":"a","diff":"patch"}]}),
            ),
        ] {
            assert!(idle.observe(method, &p, "t", "u"));
            assert!(!idle.observe(method, &p, "t", "u"));
        }
        assert!(idle.request(&json!(4)));
        assert!(!idle.request(&json!(4)));
    }

    #[test]
    fn codex_idle_command_snapshots_share_aliases_and_end_with_the_tool() {
        let mut idle = Idle::new();
        let mut p = json!({"threadId":"t","turnId":"u","item":{
            "type":"commandExecution","id":"a","status":"inProgress","aggregated_output":"a"
        }});
        assert!(idle.observe("item/started", &p, "t", "u"));
        assert!(!idle.observe("item/updated", &p, "t", "u"));
        p["item"]["aggregated_output"] = json!("ab");
        assert!(idle.observe("item/updated", &p, "t", "u"));
        p["item"]["aggregated_output"] = Value::Null;
        p["item"]["aggregatedOutput"] = json!("ab");
        assert!(!idle.observe("item/updated", &p, "t", "u"));
        assert!(!idle.snapshots.is_empty());
        assert!(idle.observe("item/completed", &p, "t", "u"));
        assert!(idle.snapshots.is_empty());
        assert!(!idle.observe("item/updated", &p, "t", "u"));
        assert!(idle.snapshots.is_empty());
    }

    #[test]
    fn codex_idle_only_scoped_execution_extends_the_interval() {
        let mut idle = Idle::new();
        for status in ["running", "completed"] {
            let p = json!({"threadId":"t","turnId":"u","item":{"type":"subAgentActivity","agentThreadId":"c","status":status}});
            assert!(idle.observe("item/updated", &p, "t", "u"));
            assert!(!idle.observe("item/updated", &p, "t", "u"));
        }
        let mut p =
            json!({"turnId":"u","item":{"type":"collabAgentToolCall","id":"a","tool":"wait"}});
        assert!(!idle.observe("item/started", &p, "t", "u"));
        p["threadId"] = json!("t");
        assert!(!idle.observe("item/started", &p, "t", "old"));
        assert!(!idle.observe("item/started", &p, "other", "u"));
        p["item"]["id"] = json!(" ");
        assert!(!idle.observe("item/started", &p, "t", "u"));
        assert!(idle.running.is_empty());
        p["item"]["id"] = json!("a");
        assert!(idle.observe("item/started", &p, "t", "u"));
        assert_eq!(idle.running.len(), 1);
    }
}
