//! Shared history classification for Muse chats.
//!
//! One classifier serves attach-time recovery and live reconciliation
//! on a persistent host. It consumes an ordered history window, the
//! last committed checkpoint, the saved user turn, records of prompts
//! Forgra itself sent (steered into automatic turns), and the
//! authoritative attached snapshot. It returns only benign
//! advancement, completed background replies to import, or a blocking
//! condition. Unknown events, unknown user messages, changed saved
//! replies, gaps, and incomplete messages are conflicts.

use super::run::{
    BACKGROUND_LABEL, background_turns, catch_up_key, is_message_item, joined_messages, same_items,
    truncated_message,
};
use crate::artifacts::TranscriptEvent;
use crate::log_redaction::redact_secrets;
use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Observed final-answer items grouped by background turn:
/// turn ID -> (item ID, revision, text) entries.
type ObservedTurns = Vec<(String, Vec<(String, u64, String)>)>;

/// One completed background final answer awaiting durable import.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Import {
    /// Stable `muse-background:<session>:<turn>:<itemId>@<revision>` key.
    pub key: String,
    pub turn: String,
    pub items: Vec<(String, u64, String)>,
}

impl Import {
    pub(crate) fn joined(&self) -> String {
        joined_messages(&self.items)
    }

    pub(crate) fn max_revision(&self) -> u64 {
        self.items.iter().map(|(_, rev, _)| *rev).max().unwrap_or(0)
    }
}

/// Build the durable transcript events for one import. The caller
/// persists the whole batch (and flushes) before advancing the
/// checkpoint, so a crash in between re-derives the same stable key.
pub(crate) fn import_events(
    import: &Import,
    captured_text: &str,
    references: Vec<TranscriptEvent>,
) -> Vec<TranscriptEvent> {
    let body = format!(
        "**{BACKGROUND_LABEL}**\n\n{}",
        redact_secrets(captured_text)
    );
    let main = TranscriptEvent::tool_output(
        Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
        None,
        body,
    )
    .with_item_id(Some(import.key.clone()))
    .with_status(Some(import.max_revision().to_string()));
    let mut events = vec![main];
    events.extend(references);
    events
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockedReason {
    /// An automatic turn is still running at the authoritative head.
    ActiveTurn,
    /// A provider request from background work is unresolved.
    WaitingForInput,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Classification {
    /// The window is fully accounted for. Persist `imports` first,
    /// then advance the checkpoint to `head`.
    Advance { head: String, imports: Vec<Import> },
    /// Never advance across this condition; keep collecting live
    /// events and classify again at the next safe point.
    Blocked(BlockedReason),
    /// The window cannot be reconciled. Prompts stay blocked until
    /// the user starts a fresh conversation.
    Conflict(String),
}

/// Records of prompts Forgra itself sent into automatic turns.
/// A user message matching either identity is Forgra's own steered
/// prompt, not foreign input.
#[derive(Debug, Default, Clone)]
pub(crate) struct ForgraPrompts {
    pub commands: HashSet<String>,
    pub text_hashes: HashSet<String>,
}

impl ForgraPrompts {
    pub(crate) fn forgives_user_message(&self, item: &Value) -> bool {
        let command = item["commandId"].as_str().unwrap_or_default();
        if command.is_empty() || !self.commands.contains(command) {
            return false;
        }
        if self.text_hashes.is_empty() {
            return true;
        }
        item["text"].as_str().is_some_and(|text| {
            self.text_hashes
                .contains(&crate::trust_store::sha256_hex(text.as_bytes()))
        })
    }
}

/// Ordered delta events plus the authoritative snapshot at `head`.
pub(crate) struct LiveWindow<'a> {
    pub delta: &'a [Value],
    pub snapshot: &'a Value,
    pub items: &'a [Value],
}

const LIFECYCLE_METHODS: &[&str] = &[
    "session/branchChanged",
    "session/statusChanged",
    "session/approvalModeChanged",
    "session/modelChanged",
    "session/reasoningEffortChanged",
    "session/tokenUsage",
    "session/contextUsage",
    "session/todoListChanged",
    "session/goalChanged",
    "session/nameChanged",
    "session/started",
    "session/viewHealthChanged",
    "session/leaveCompleted",
    "session/listChanged",
    "usage/changed",
    "approval/requested",
    "approval/resolved",
    "approval/reviewing",
    "approval/updated",
    "userInput/requested",
    "userInput/engaged",
    "userInput/settled",
    "monitor/inboxItemAdmitted",
    "monitor/inboxItemDrained",
    "monitor/inboxItemVoided",
    "plugin/changed",
    "plugin/marketplaceChanged",
    "skill/changed",
    "computerUseSetup/changed",
    "recap/completed",
    "model/completed",
    "turn/foregroundCompleted",
    "turn/modelAttemptStarted",
    "turn/modelRetryScheduled",
    "turn/retryScheduled",
    "turn/unqueued",
];

/// Notification methods the persistent router accepts. Unknown live
/// frames fail the host instead of being silently discarded.
pub(super) fn is_known_notification(method: &str) -> bool {
    matches!(
        method,
        "view/gap"
            | "approval/request"
            | "userInput/request"
            | "session/closed"
            | "session/modelRouteUnserved"
            | "turn/queued"
            | "turn/retracted"
            | "turn/started"
            | "turn/completed"
            | "item/completed"
            | "item/started"
            | "item/updated"
            | "item/delta"
    ) || LIFECYCLE_METHODS.contains(&method)
}

fn conflict(message: &str) -> Classification {
    Classification::Conflict(format!("{message}. Retry explicitly or use /fresh."))
}

/// Classify one ordered window against the recorded prompts
/// Forgra itself steered into automatic turns.
#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_live(
    session: &str,
    saved_turn: Option<&str>,
    _checkpoint: &str,
    head: &str,
    window: &LiveWindow<'_>,
    forgra_prompts: &ForgraPrompts,
    has_transcript: &dyn Fn(&str) -> Result<bool>,
) -> Classification {
    let snapshot = window.snapshot;
    let items = window.items;
    // The authoritative snapshot decides blocking: never advance
    // across a saved turn that is still running, an unresolved
    // provider request, or a running automatic turn.
    let session_view = &snapshot["session"];
    let running = session_view["status"] == "running";
    let active = session_view["activeTurnId"]
        .as_str()
        .filter(|turn| !turn.trim().is_empty());
    if running {
        match active {
            Some(active) if Some(active) == saved_turn => {
                return conflict("Muse saved turn is still running");
            }
            Some(_) => {}
            None => return conflict("Muse background turn is malformed"),
        }
    }
    if snapshot["pendingRequests"]
        .as_array()
        .is_some_and(|pending| !pending.is_empty())
    {
        return Classification::Blocked(BlockedReason::WaitingForInput);
    }
    if running {
        return Classification::Blocked(BlockedReason::ActiveTurn);
    }
    let Some(saved_turn) = saved_turn else {
        // No saved turn anchors the window yet. Final answers with no
        // anchor cannot be attributed safely once the history window
        // has moved; an unchanged head may still retain an old session
        // snapshot that a fresh session never owned.
        let orphan = _checkpoint != head
            && items.iter().any(|item| {
                item["kind"] == "agentMessage"
                    && item["messagePhase"] == "finalAnswer"
                    && item["status"] == "completed"
            });
        if orphan {
            return conflict("Muse background reply has no saved turn");
        }
        return Classification::Advance {
            head: head.to_owned(),
            imports: Vec::new(),
        };
    };
    let snapshot_turns = match background_turns(items, saved_turn, &|item| {
        forgra_prompts.forgives_user_message(item)
    }) {
        Ok(turns) => turns,
        Err(error) => return Classification::Conflict(error.to_string()),
    };
    let mut observed: ObservedTurns = Vec::new();
    let mut seen_turns: HashSet<String> = HashSet::new();
    let mut terminal: HashMap<String, String> = HashMap::new();
    for event in window.delta {
        let method = match event["method"].as_str().filter(|s| !s.is_empty()) {
            Some(method) => method,
            None => return conflict("Muse history event is malformed"),
        };
        let p = &event["params"];
        if p["sessionId"].as_str() != Some(session) {
            return conflict("Foreign Muse history");
        }
        match method {
            "view/gap" => return conflict("Muse history has a gap"),
            // A request in the delta is blocking only while the
            // snapshot still lists it; a settled request is benign.
            "approval/request" | "userInput/request" => {}
            "session/closed" | "session/modelRouteUnserved" => {
                return conflict("Muse session closed");
            }
            "turn/queued" => return conflict("Muse has queued input from elsewhere"),
            "turn/retracted" => return conflict("Muse history was retracted"),
            "turn/started" => {
                let Some(turn) = p["turnId"].as_str().filter(|s| !s.trim().is_empty()) else {
                    return conflict("Muse background turn is malformed");
                };
                seen_turns.insert(turn.to_owned());
            }
            "turn/completed" => {
                let Some(turn) = p["turnId"].as_str().filter(|s| !s.trim().is_empty()) else {
                    return conflict("Muse background turn is malformed");
                };
                let Some(state) = p["terminal"].as_str().filter(|s| !s.trim().is_empty()) else {
                    return conflict("Muse background turn is malformed");
                };
                if saved_turn == turn {
                    if state != "completed" {
                        return conflict("Muse saved turn was changed");
                    }
                } else {
                    seen_turns.insert(turn.to_owned());
                    if let Some(previous) = terminal.insert(turn.to_owned(), state.to_owned())
                        && previous != state
                    {
                        return conflict("Conflicting Muse turn completion");
                    }
                }
            }
            "item/completed" | "item/started" | "item/updated" => {
                if !p["item"].is_object() {
                    return conflict("Muse background item is malformed");
                }
                let item = &p["item"];
                if truncated_message(item) {
                    return conflict("Muse history is incomplete");
                }
                let kind = item["kind"].as_str().unwrap_or_default();
                let Some(turn) = item["turnId"].as_str().filter(|s| !s.trim().is_empty()) else {
                    return conflict("Muse background item is malformed");
                };
                if kind == "userMessage" {
                    if turn == saved_turn {
                        continue;
                    }
                    if forgra_prompts.forgives_user_message(item) {
                        seen_turns.insert(turn.to_owned());
                        continue;
                    }
                    return conflict("Muse has a new user message");
                }
                if turn == saved_turn {
                    if is_message_item(item) {
                        return conflict("Muse saved turn was changed");
                    }
                    // Late lifecycle of a tool the saved turn
                    // backgrounded stays silent and benign.
                    continue;
                }
                seen_turns.insert(turn.to_owned());
                if kind != "agentMessage"
                    || item["messagePhase"] != "finalAnswer"
                    || method != "item/completed"
                    || item["status"] != "completed"
                {
                    continue;
                }
                let (Some(id), Some(rev), Some(text)) = (
                    item["itemId"].as_str().filter(|s| !s.trim().is_empty()),
                    item["revision"].as_u64(),
                    item["text"].as_str(),
                ) else {
                    return conflict("Muse background item is malformed");
                };
                let slot = match observed.iter().position(|(t, _)| t == turn) {
                    Some(index) => index,
                    None => {
                        observed.push((turn.to_owned(), Vec::new()));
                        observed.len() - 1
                    }
                };
                let texts = &mut observed[slot].1;
                if let Some(existing) = texts.iter_mut().find(|(seen, _, _)| seen == id) {
                    if rev == existing.1 && text != existing.2 {
                        return conflict("Conflicting Muse background revision");
                    }
                    if rev > existing.1 {
                        existing.1 = rev;
                        existing.2 = text.to_owned();
                    }
                } else {
                    texts.push((id.to_owned(), rev, text.to_owned()));
                }
            }
            "item/delta" => {}
            _ if LIFECYCLE_METHODS.contains(&method) => {
                if let Some(turn) = p["turnId"].as_str().filter(|s| !s.trim().is_empty()) {
                    seen_turns.insert(turn.to_owned());
                }
            }
            _ => return conflict("Muse history contains an unaccounted event"),
        }
    }
    let _ = (seen_turns, _checkpoint);
    // Observed final answers must still be present in the snapshot.
    for (turn, texts) in &observed {
        if snapshot_turns.iter().any(|(t, _)| t == turn) {
            continue;
        }
        match terminal.get(turn).map(String::as_str) {
            Some("completed") => {
                if !joined_messages(texts).trim().is_empty() {
                    return conflict("Muse background reply is missing from snapshot");
                }
            }
            Some(_) => {}
            None => return conflict("Muse background turn is incomplete"),
        }
    }
    let mut imports = Vec::new();
    for (turn, texts) in &snapshot_turns {
        let joined = joined_messages(texts);
        if joined.trim().is_empty() {
            if let Some((_, delta_items)) = observed.iter().find(|(t, _)| t == turn)
                && !delta_items
                    .iter()
                    .all(|(_, _, text)| text.trim().is_empty())
            {
                return conflict("Muse background reply changed");
            }
            continue;
        }
        let key = catch_up_key(session, turn, texts);
        // Identities already durable in the transcript are skipped;
        // the checkpoint still advances past them. A reply without
        // that transcript proof must still be present in the ordered
        // delta, even when the checkpoint already claims the head.
        match has_transcript(&key) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(_) => return conflict("Muse saved transcript is unavailable"),
        }
        let Some((_, delta_items)) = observed.iter().find(|(t, _)| t == turn) else {
            return conflict("Muse background reply is missing from history");
        };
        match terminal.get(turn).map(String::as_str) {
            Some("completed") => {}
            Some(_) => continue,
            None => return conflict("Muse background turn is incomplete"),
        }
        if !same_items(texts, delta_items) {
            return conflict("Muse background reply changed");
        }
        imports.push(Import {
            key,
            turn: turn.clone(),
            items: texts.clone(),
        });
    }
    Classification::Advance {
        head: head.to_owned(),
        imports,
    }
}

/// In-memory background activity: automatic turns, provider waits,
/// and managed background commands without an observed terminal
/// result. Never backed by a disk check.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundTracker {
    auto_turn: Option<String>,
    waiting: bool,
    /// Tool item ID -> terminal observed.
    commands: HashMap<String, bool>,
}

impl BackgroundTracker {
    pub(crate) fn observe_event(&mut self, event: &Value, saved_turn: Option<&str>) {
        let method = event["method"].as_str().unwrap_or_default();
        let p = &event["params"];
        match method {
            "turn/started" => {
                if let Some(turn) = p["turnId"].as_str().filter(|s| !s.trim().is_empty())
                    && Some(turn) != saved_turn
                {
                    self.auto_turn = Some(turn.to_owned());
                }
            }
            "turn/completed" => {
                if self.auto_turn.as_deref() == p["turnId"].as_str() {
                    self.auto_turn = None;
                    self.waiting = false;
                }
            }
            "approval/request" | "userInput/request" => {
                let turn = p["turnId"].as_str().filter(|turn| !turn.trim().is_empty());
                if turn.is_none() || turn != saved_turn {
                    if self.auto_turn.is_none() {
                        self.auto_turn = turn.map(str::to_owned);
                    }
                    self.waiting = true;
                }
            }
            "approval/resolved" | "userInput/settled" => {
                self.waiting = false;
            }
            "item/started" | "item/updated" | "item/completed" => {
                let item = &p["item"];
                if item["kind"] != "toolCall" {
                    return;
                }
                let Some(id) = item["itemId"].as_str() else {
                    return;
                };
                let terminal = method == "item/completed"
                    || matches!(
                        item["status"].as_str(),
                        Some("completed" | "failed" | "cancelled")
                    );
                self.commands.insert(id.to_owned(), terminal);
            }
            _ => {}
        }
    }

    /// Refresh from an authoritative snapshot. Snapshot tool states
    /// settle commands whose terminal event was never pumped live.
    pub(crate) fn observe_snapshot(
        &mut self,
        view: &Value,
        items: &[Value],
        saved_turn: Option<&str>,
    ) {
        let session = &view["session"];
        self.waiting = view["pendingRequests"]
            .as_array()
            .is_some_and(|pending| !pending.is_empty());
        self.auto_turn = None;
        if session["status"] == "running"
            && let Some(active) = session["activeTurnId"].as_str()
            && Some(active) != saved_turn
        {
            self.auto_turn = Some(active.to_owned());
        }
        let mut observed = HashSet::new();
        for item in items {
            if item["kind"] != "toolCall" {
                continue;
            }
            if let Some(id) = item["itemId"].as_str() {
                observed.insert(id.to_owned());
                let terminal = matches!(
                    item["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                );
                self.commands.insert(id.to_owned(), terminal);
            }
        }
        if matches!(session["status"].as_str(), Some("idle" | "notLoaded")) {
            // A command whose item is no longer in the authoritative
            // snapshot is no longer an observed background command.
            self.commands.retain(|id, _| observed.contains(id));
        }
    }

    pub(crate) fn auto_turn(&self) -> Option<&str> {
        self.auto_turn.as_deref()
    }

    pub(crate) fn waiting_for_input(&self) -> bool {
        self.waiting
    }

    pub(crate) fn set_waiting(&mut self, waiting: bool) {
        self.waiting = waiting;
    }

    pub(crate) fn has_detached_commands(&self) -> bool {
        self.commands.values().any(|terminal| !terminal)
    }

    pub(crate) fn detached_command_count(&self) -> usize {
        self.commands
            .values()
            .filter(|terminal| !**terminal)
            .count()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.auto_turn.is_some() || self.waiting || self.has_detached_commands()
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(turn: &str, id: &str, kind: &str, status: &str, text: &str) -> Value {
        json!({"turnId":turn,"itemId":id,"kind":kind,"status":status,"messagePhase":"finalAnswer","revision":2,"text":text})
    }

    fn window<'a>(delta: &'a [Value], snapshot: Value, items: &'a [Value]) -> LiveWindow<'a> {
        LiveWindow {
            delta,
            snapshot: Box::leak(Box::new(snapshot)),
            items,
        }
    }

    fn idle_snapshot(items: &[Value]) -> Value {
        json!({
            "session":{"sessionId":"s","status":"idle","activeTurnId":null},
            "pendingRequests":[],
            "lastTurn":{"turnId":"saved","terminal":"completed"},
            "viewCursor":"head2",
            "history":{"mode":"inline","items":items},
        })
    }

    #[test]
    fn classifier_imports_only_completed_background_final() {
        let saved = item("saved", "a1", "agentMessage", "completed", "mine");
        let bg = item("bg1", "b1", "agentMessage", "completed", "background hello");
        let items = vec![saved, bg];
        let snapshot = idle_snapshot(&items);
        let delta = vec![
            json!({"method":"turn/started","params":{"sessionId":"s","turnId":"bg1","viewCursor":"c1"}}),
            json!({"method":"item/completed","params":{"sessionId":"s","item":items[1],"viewCursor":"c2"}}),
            json!({"method":"turn/completed","params":{"sessionId":"s","turnId":"bg1","terminal":"completed","viewCursor":"c3"}}),
        ];
        let w = window(&delta, snapshot, &items);
        let result = classify_live(
            "s",
            Some("saved"),
            "c0",
            "head2",
            &w,
            &ForgraPrompts::default(),
            &|_| Ok(false),
        );
        match result {
            Classification::Advance { head, imports } => {
                assert_eq!(head, "head2");
                assert_eq!(imports.len(), 1);
                assert_eq!(imports[0].key, "muse-background:s:bg1:b1@2");
                assert_eq!(imports[0].joined(), "background hello");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn classifier_blocks_active_and_waiting_never_advances() {
        let items: Vec<Value> = vec![];
        let running = json!({
            "session":{"sessionId":"s","status":"running","activeTurnId":"bg1"},
            "pendingRequests":[],"viewCursor":"h",
        });
        let w = window(&[], running, &items);
        assert_eq!(
            classify_live(
                "s",
                Some("saved"),
                "c0",
                "h",
                &w,
                &ForgraPrompts::default(),
                &|_| Ok(false)
            ),
            Classification::Blocked(BlockedReason::ActiveTurn)
        );
        let waiting = json!({
            "session":{"sessionId":"s","status":"running","activeTurnId":"bg1"},
            "pendingRequests":[{"kind":"approval","approvalId":"ap1"}],
            "viewCursor":"h",
        });
        let w = window(&[], waiting, &items);
        // Pending requests are reported after the running check only
        // when idle; a running turn waiting on input still blocks.
        assert!(matches!(
            classify_live(
                "s",
                Some("saved"),
                "c0",
                "h",
                &w,
                &ForgraPrompts::default(),
                &|_| Ok(false)
            ),
            Classification::Blocked(_)
        ));
    }

    #[test]
    fn classifier_benign_late_tool_lifecycle_and_saved_reply_preserved() {
        let saved = item("saved", "a1", "agentMessage", "completed", "mine");
        let tool_done = json!({"turnId":"saved","itemId":"tool1","kind":"toolCall","status":"cancelled","revision":3});
        let items = vec![
            saved.clone(),
            json!({"turnId":"saved","itemId":"tool1","kind":"toolCall","status":"inProgress","revision":2}),
        ];
        let snapshot = idle_snapshot(&items);
        let delta = vec![
            json!({"method":"item/updated","params":{"sessionId":"s","item":tool_done,"viewCursor":"c1"}}),
            json!({"method":"session/tokenUsage","params":{"sessionId":"s","viewCursor":"c2"}}),
        ];
        let w = window(&delta, snapshot, &items);
        assert_eq!(
            classify_live(
                "s",
                Some("saved"),
                "c0",
                "head2",
                &w,
                &ForgraPrompts::default(),
                &|_| Ok(false)
            ),
            Classification::Advance {
                head: "head2".into(),
                imports: vec![]
            }
        );
    }

    #[test]
    fn classifier_conflicts_gap_unknown_and_foreign_user_message() {
        let items = vec![item("saved", "a1", "agentMessage", "completed", "mine")];
        for delta in [
            vec![json!({"method":"view/gap","params":{"sessionId":"s","viewCursor":"c1"}})],
            vec![json!({"method":"mystery/event","params":{"sessionId":"s","viewCursor":"c1"}})],
            vec![
                json!({"method":"item/completed","params":{"sessionId":"s","item":item("other","u1","userMessage","completed","hello from elsewhere"),"viewCursor":"c1"}}),
            ],
        ] {
            let snapshot = idle_snapshot(&items);
            let w = window(&delta, snapshot, &items);
            assert!(
                matches!(
                    classify_live(
                        "s",
                        Some("saved"),
                        "c0",
                        "head2",
                        &w,
                        &ForgraPrompts::default(),
                        &|_| Ok(false)
                    ),
                    Classification::Conflict(_)
                ),
                "{delta:?}"
            );
        }
    }

    #[test]
    fn classifier_forgives_forgra_steered_user_message() {
        let saved = item("saved", "a1", "agentMessage", "completed", "mine");
        let steered = json!({"turnId":"bg1","itemId":"u1","kind":"userMessage","status":"completed","commandId":"cmd-1","text":"please check"});
        let bg = item("bg1", "b1", "agentMessage", "completed", "done checking");
        let items = vec![saved, bg.clone()];
        let snapshot = idle_snapshot(&items);
        let delta = vec![
            json!({"method":"turn/started","params":{"sessionId":"s","turnId":"bg1","viewCursor":"c1"}}),
            json!({"method":"item/completed","params":{"sessionId":"s","item":steered,"viewCursor":"c2"}}),
            json!({"method":"item/completed","params":{"sessionId":"s","item":bg,"viewCursor":"c3"}}),
            json!({"method":"turn/completed","params":{"sessionId":"s","turnId":"bg1","terminal":"completed","viewCursor":"c4"}}),
        ];
        let w = window(&delta, snapshot, &items);
        let commands = ForgraPrompts {
            commands: ["cmd-1".to_owned()].into_iter().collect(),
            text_hashes: HashSet::new(),
        };
        match classify_live("s", Some("saved"), "c0", "head2", &w, &commands, &|_| {
            Ok(false)
        }) {
            Classification::Advance { imports, .. } => assert_eq!(imports.len(), 1),
            other => panic!("unexpected {other:?}"),
        }
        // Without the recorded command the same message conflicts.
        let snapshot = idle_snapshot(&items);
        let w = window(&delta, snapshot, &items);
        assert!(matches!(
            classify_live(
                "s",
                Some("saved"),
                "c0",
                "head2",
                &w,
                &ForgraPrompts::default(),
                &|_| Ok(false)
            ),
            Classification::Conflict(_)
        ));
    }

    #[test]
    fn classifier_skips_transcript_proven_import_but_advances() {
        let saved = item("saved", "a1", "agentMessage", "completed", "mine");
        let bg = item("bg1", "b1", "agentMessage", "completed", "already stored");
        let items = vec![saved, bg.clone()];
        let snapshot = idle_snapshot(&items);
        let delta = vec![
            json!({"method":"turn/started","params":{"sessionId":"s","turnId":"bg1","viewCursor":"c1"}}),
            json!({"method":"item/completed","params":{"sessionId":"s","item":bg,"viewCursor":"c2"}}),
            json!({"method":"turn/completed","params":{"sessionId":"s","turnId":"bg1","terminal":"completed","viewCursor":"c3"}}),
        ];
        let w = window(&delta, snapshot, &items);
        match classify_live(
            "s",
            Some("saved"),
            "c0",
            "head2",
            &w,
            &ForgraPrompts::default(),
            &|key| Ok(key == "muse-background:s:bg1:b1@2"),
        ) {
            Classification::Advance { imports, .. } => assert!(imports.is_empty()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn tracker_counts_detached_until_terminal_and_clears_on_host_close() {
        let mut tracker = BackgroundTracker::default();
        tracker.observe_event(
            &json!({"method":"item/started","params":{"sessionId":"s","item":{"turnId":"saved","itemId":"t1","kind":"toolCall","status":"inProgress"}}}),
            Some("saved"),
        );
        assert!(tracker.is_active());
        tracker.observe_event(
            &json!({"method":"item/updated","params":{"sessionId":"s","item":{"turnId":"saved","itemId":"t1","kind":"toolCall","status":"cancelled"}}}),
            Some("saved"),
        );
        assert!(!tracker.is_active());
        tracker.observe_event(
            &json!({"method":"turn/started","params":{"sessionId":"s","turnId":"bg9"}}),
            Some("saved"),
        );
        assert_eq!(tracker.auto_turn(), Some("bg9"));
        tracker.reset();
        assert!(!tracker.is_active());
    }
    #[test]
    fn classifier_requires_transcript_proof_behind_committed_checkpoint() {
        let saved = item("saved", "a1", "agentMessage", "completed", "mine");
        let bg = item("bg1", "b1", "agentMessage", "completed", "missing proof");
        let items = vec![saved, bg];
        let snapshot = idle_snapshot(&items);
        let delta = Vec::new();
        let w = window(&delta, snapshot, &items);
        let result = classify_live(
            "s",
            Some("saved"),
            "head2",
            "head2",
            &w,
            &ForgraPrompts::default(),
            &|_| Ok(false),
        );
        assert!(matches!(result, Classification::Conflict(_)), "{result:?}");
        let snapshot = idle_snapshot(&items);
        let w = window(&delta, snapshot, &items);
        let result = classify_live(
            "s",
            Some("saved"),
            "head2",
            "head2",
            &w,
            &ForgraPrompts::default(),
            &|key| Ok(key == "muse-background:s:bg1:b1@2"),
        );
        assert_eq!(
            result,
            Classification::Advance {
                head: "head2".into(),
                imports: vec![]
            }
        );
    }

    #[test]
    fn classifier_rejects_changed_command_identity_for_recorded_prompt() {
        let prompt = json!({"turnId":"bg","itemId":"u","kind":"userMessage","status":"completed","text":"hello","commandId":"other"});
        let prompts = ForgraPrompts {
            commands: ["mine".to_owned()].into_iter().collect(),
            text_hashes: [crate::trust_store::sha256_hex(b"hello")]
                .into_iter()
                .collect(),
        };
        assert!(!prompts.forgives_user_message(&prompt));
    }
}
