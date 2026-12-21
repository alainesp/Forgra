use serde_json::Value;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct LiveTools {
    active: HashSet<String>,
    finished: HashSet<String>,
}

impl LiveTools {
    pub(super) fn codex(
        &mut self,
        method: &str,
        params: &Value,
        thread_id: &str,
        turn_id: &str,
    ) -> Option<usize> {
        let event = crate::codex_semantic::tool_event(method, params, thread_id, turn_id)?;
        self.transition(event.id, event.phase)
    }

    pub(super) fn acp(&mut self, update: &Value) -> Option<usize> {
        let started = match update["sessionUpdate"].as_str()? {
            "tool_call" => true,
            "tool_call_update" => false,
            _ => return None,
        };
        let call = identifier(&update["toolCallId"])?;
        let child_key;
        let id = if let Some(child) = update["_meta"].get("opencode/child-session") {
            let session = identifier(&child["id"])?;
            child_key = format!("child/{session}/{call}");
            &child_key
        } else {
            call
        };
        self.update(id, &update["status"], started, false)
    }

    fn update(&mut self, id: &str, status: &Value, start: bool, end: bool) -> Option<usize> {
        self.transition(id, crate::codex_semantic::tool_phase(status, start, end))
    }

    fn transition(&mut self, id: &str, phase: crate::codex_semantic::ToolPhase) -> Option<usize> {
        use crate::codex_semantic::ToolPhase;
        if id.trim().is_empty() || self.finished.contains(id) {
            return None;
        }
        let changed = if phase == ToolPhase::Finished {
            self.finished.insert(id.to_owned());
            self.active.remove(id)
        } else if matches!(phase, ToolPhase::Pending | ToolPhase::Running) {
            self.active.insert(id.to_owned())
        } else {
            false
        };
        changed.then_some(self.active.len())
    }
}

fn identifier(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_tools_codex() {
        let mut tools = LiveTools::default();
        let mut observe = |method, params: &Value| tools.codex(method, params, "t", "u");
        for (i, kind) in ["commandExecution", "fileChange", "webSearch", "mcpToolCall"]
            .into_iter()
            .enumerate()
        {
            let p = json!({"threadId":"t","turnId":"u","item":{"id":kind,"type":kind}});
            assert_eq!(observe("item/started", &p), Some(i + 1));
            assert_eq!(observe("item/started", &p), None);
            assert_eq!(observe("item/fileChange/requestApproval", &p), None);
        }
        let p = json!({"threadId":"t","turnId":"u","item":{"id":"webSearch","type":"webSearch"}});
        assert_eq!(observe("item/completed", &p), Some(3));
        assert_eq!(observe("item/started", &p), None);
        let p = json!({
            "threadId":"t","turnId":"u",
            "item":{"id":"fileChange","type":"fileChange","status":"failed"}
        });
        assert_eq!(observe("item/updated", &p), Some(2));
        let missing = json!({"threadId":"t","turnId":"u","type":"fileChange"});
        assert_eq!(observe("item/started", &missing), None);
    }

    #[test]
    fn live_tools_codex_raw_requests_do_not_finish_execution() {
        for kind in ["function_call", "custom_tool_call"] {
            let mut tools = LiveTools::default();
            let mut raw = json!({"threadId":"t","turnId":"u","item":{"type":kind,"call_id":"a"}});
            let start = json!({
                "threadId":"t","turnId":"u","item":{"type":"commandExecution","id":"a"}
            });
            assert_eq!(
                tools.codex("rawResponseItem/completed", &raw, "t", "u"),
                None
            );
            assert_eq!(tools.codex("item/started", &start, "t", "u"), Some(1));
            assert_eq!(
                tools.codex("rawResponseItem/completed", &raw, "t", "u"),
                None
            );
            raw["item"]["type"] = json!(format!("{kind}_output"));
            assert_eq!(
                tools.codex("rawResponseItem/completed", &raw, "t", "u"),
                Some(0)
            );
            assert_eq!(tools.codex("item/started", &start, "t", "u"), None);
        }
    }

    #[test]
    fn live_tools_codex_requires_current_thread_and_turn() {
        let mut tools = LiveTools::default();
        let item = json!({"id":"a","type":"webSearch"});
        for mut params in [
            json!({}),
            json!({"threadId":"t"}),
            json!({"turnId":"u"}),
            json!({"threadId":"other","turnId":"u"}),
            json!({"threadId":"t","turnId":"old"}),
        ] {
            params["item"] = item.clone();
            assert_eq!(tools.codex("item/started", &params, "t", "u"), None);
            assert_eq!(tools.codex("item/completed", &params, "t", "u"), None);
        }
        let valid = json!({"thread_id":"t","turn_id":"u","item":item});
        assert_eq!(tools.codex("item/started", &valid, "t", "u"), Some(1));
    }

    #[test]
    fn live_tools_acp() {
        for terminal in ["failed", "completed", "cancelled", "interrupted"] {
            let mut tools = LiveTools::default();
            let mut u = json!({"sessionUpdate":"tool_call_update","toolCallId":"a"});
            assert_eq!(tools.acp(&u), None);
            u["status"] = json!("pending");
            assert_eq!(tools.acp(&u), Some(1));
            u["_meta"] = json!({"opencode/child-session":{"id":"s"}});
            assert_eq!(tools.acp(&u), Some(2));
            u["status"] = json!("in_progress");
            assert_eq!(tools.acp(&u), None);
            u["status"] = json!(terminal);
            assert_eq!(tools.acp(&u), Some(1));
            u["status"] = json!("running");
            assert_eq!(tools.acp(&u), None);
            u["toolCallId"] = json!("");
            assert_eq!(tools.acp(&u), None);
        }
    }
}
