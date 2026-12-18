use std::collections::BTreeMap;

use serde_json::Value;

use crate::command_display::{
    command_display_from_fields, json_value_display_text, normalize_codex_shell_wrapper_lines,
};

use super::deps::HarnessKind;

#[derive(Debug, Clone)]
pub(crate) struct CodexJsonlDisplayFormatter {
    enabled: bool,
    pending: String,
    pending_command: Option<DisplayCommandBlock>,
    // Text already returned to the caller cannot be replaced. Hold starts
    // until completion or EOF, and remember completed keys as None.
    reviews: BTreeMap<String, Option<String>>,
    last_agent_message: Option<String>,
}

impl CodexJsonlDisplayFormatter {
    pub(crate) fn for_harness(harness: HarnessKind) -> Self {
        Self::new(harness.real_kind() == HarnessKind::Codex)
    }

    pub(crate) fn enabled() -> Self {
        Self::new(true)
    }

    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            pending: String::new(),
            pending_command: None,
            reviews: BTreeMap::new(),
            last_agent_message: None,
        }
    }

    pub(crate) fn format_chunk(&mut self, chunk: &str) -> String {
        if !self.enabled || chunk.is_empty() {
            return chunk.to_owned();
        }

        self.pending.push_str(chunk);
        let mut output = String::new();

        while let Some(newline) = self.pending.find('\n') {
            let line = self.pending[..=newline].to_owned();
            self.pending.drain(..=newline);
            output.push_str(&self.format_line(&line));
        }

        if !self.pending.is_empty() && !self.pending.trim_start().starts_with('{') {
            let pending = std::mem::take(&mut self.pending);
            output.push_str(&self.render_raw(pending));
        }

        output
    }

    pub(crate) fn finish(&mut self) -> String {
        if !self.enabled {
            return String::new();
        }

        let mut output = if self.pending.is_empty() {
            String::new()
        } else {
            let pending = std::mem::take(&mut self.pending);
            self.format_line(&pending)
        };
        let command_output = self.flush_pending_command();
        if !command_output.is_empty() {
            self.last_agent_message = None;
        }
        output.push_str(&command_output);
        for pending in std::mem::take(&mut self.reviews).into_values().flatten() {
            output.push_str(&pending);
        }
        output
    }

    fn format_line(&mut self, line: &str) -> String {
        match classify_display_event(line) {
            DisplayEvent::Hidden => String::new(),
            DisplayEvent::AgentMessage {
                message,
                suppress_if_adjacent_duplicate,
            } => self.render_agent_message(message, suppress_if_adjacent_duplicate),
            DisplayEvent::Command(command) => self.render_command_event(command),
            DisplayEvent::Review {
                key,
                body,
                completed,
            } => {
                if completed {
                    if self.reviews.insert(key, None) == Some(None) {
                        return String::new();
                    }
                    self.render_raw(body)
                } else {
                    self.reviews.entry(key).or_insert(Some(body));
                    String::new()
                }
            }
            DisplayEvent::Raw(raw) => self.render_raw(raw),
        }
    }

    fn render_agent_message(
        &mut self,
        message: String,
        suppress_if_adjacent_duplicate: bool,
    ) -> String {
        let mut output = self.flush_pending_command();
        if !output.is_empty() {
            self.last_agent_message = None;
        }
        let message = normalize_codex_shell_wrapper_lines(&message);
        if suppress_if_adjacent_duplicate
            && self.last_agent_message.as_deref() == Some(message.as_str())
        {
            return output;
        }
        self.last_agent_message = Some(message.clone());
        output.push_str(&message);
        output
    }

    fn render_command_event(&mut self, command: DisplayCommandBlock) -> String {
        let output = self.push_command_event(command);
        if !output.is_empty() {
            self.last_agent_message = None;
        }
        output
    }

    fn render_raw(&mut self, raw: String) -> String {
        let mut output = self.flush_pending_command();
        output.push_str(&normalize_codex_shell_wrapper_lines(&raw));
        if !output.is_empty() {
            self.last_agent_message = None;
        }
        output
    }

    fn push_command_event(&mut self, command: DisplayCommandBlock) -> String {
        if command.completed {
            if let Some(mut pending) = self.pending_command.take() {
                if pending.matches(&command) {
                    pending.merge(command);
                    return pending.render();
                }
                let mut output = pending.render();
                output.push_str(&command.render());
                return output;
            }
            return command.render();
        }
        if let Some(pending) = self.pending_command.replace(command) {
            pending.render()
        } else {
            String::new()
        }
    }

    fn flush_pending_command(&mut self) -> String {
        self.pending_command
            .take()
            .map(|command| command.render())
            .unwrap_or_default()
    }
}

pub(crate) fn normalize_codex_jsonl_display_text(text: &str) -> Option<String> {
    let mut formatter = CodexJsonlDisplayFormatter::enabled();
    let mut normalized = formatter.format_chunk(text);
    normalized.push_str(&formatter.finish());
    (normalized != text).then_some(normalized)
}

#[derive(Debug, Clone)]
enum DisplayEvent {
    Hidden,
    AgentMessage {
        message: String,
        suppress_if_adjacent_duplicate: bool,
    },
    Command(DisplayCommandBlock),
    Review {
        key: String,
        body: String,
        completed: bool,
    },
    Raw(String),
}

fn classify_display_event(line: &str) -> DisplayEvent {
    let body = line.trim_end_matches(['\r', '\n']);
    let Ok(event) = serde_json::from_str::<Value>(body.trim()) else {
        return DisplayEvent::Raw(line.to_owned());
    };

    if let Some(method) = event["method"]
        .as_str()
        .filter(|m| m.starts_with("item/autoApprovalReview/"))
    {
        return crate::codex_semantic::codex_notification_transcript_event(
            method,
            &event["params"],
            "",
        )
        .and_then(|review| {
            Some(DisplayEvent::Review {
                key: review.item_id()?.to_owned(),
                body: with_trailing_newline(review.body()),
                completed: method.ends_with("/completed"),
            })
        })
        .unwrap_or(DisplayEvent::Hidden);
    }
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return DisplayEvent::Raw(line.to_owned());
    };

    match kind {
        "thread.started" | "turn.started" | "turn.completed" => DisplayEvent::Hidden,
        "agent_message" => format_agent_message(&event)
            .map(|message| DisplayEvent::AgentMessage {
                message,
                suppress_if_adjacent_duplicate: false,
            })
            .unwrap_or_else(|| DisplayEvent::Raw(line.to_owned())),
        "item.started" | "item.completed" => {
            if let Some(message) = format_agent_message(&event) {
                return DisplayEvent::AgentMessage {
                    message,
                    suppress_if_adjacent_duplicate: true,
                };
            }
            DisplayCommandBlock::from_event(kind, &event)
                .map(DisplayEvent::Command)
                .unwrap_or_else(|| DisplayEvent::Raw(line.to_owned()))
        }
        _ => DisplayEvent::Raw(line.to_owned()),
    }
}

fn format_agent_message(event: &Value) -> Option<String> {
    let item = event.get("item").unwrap_or(event);
    if item.get("type")?.as_str()? != "agent_message" {
        return None;
    }
    let text = item.get("text")?.as_str()?;
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        let pretty = serde_json::to_string_pretty(&value).ok()?;
        return Some(format!("Structured response:\n{pretty}\n"));
    }
    Some(with_trailing_newline(text.trim_end()))
}

fn is_command_item(item: &Value) -> bool {
    item.get("command").is_some()
        || item.get("cmd").is_some()
        || item.get("command_line").is_some()
        || item.get("aggregated_output").is_some()
        || item.get("exit_code").is_some()
        || item.get("exit_status").is_some()
        || item
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                let kind = kind.to_ascii_lowercase();
                kind.contains("command") || kind.contains("exec") || kind.contains("shell")
            })
}

#[derive(Debug, Clone)]
struct DisplayCommandBlock {
    id: Option<String>,
    command: Option<String>,
    output: String,
    status: Option<String>,
    error: Option<String>,
    completed: bool,
}

impl DisplayCommandBlock {
    fn from_event(kind: &str, event: &Value) -> Option<Self> {
        let item = event.get("item").unwrap_or(event);
        if !is_command_item(item) {
            return None;
        }
        let status = item
            .get("exit_status")
            .or_else(|| item.get("exit_code"))
            .or_else(|| item.get("status"))
            .and_then(json_value_display_text);
        let mut output = item
            .get("aggregated_output")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        Some(Self {
            id: item.get("id").and_then(Value::as_str).map(str::to_owned),
            command: command_text(item),
            output,
            status,
            error: item
                .get("error")
                .or_else(|| item.get("failure"))
                .and_then(json_value_display_text)
                .filter(|error| !error.trim().is_empty()),
            completed: kind == "item.completed",
        })
    }

    fn matches(&self, other: &Self) -> bool {
        match (&self.id, &other.id) {
            (Some(left), Some(right)) => left == right,
            _ => {
                self.command.is_none()
                    || other.command.is_none()
                    || self.command.as_deref() == other.command.as_deref()
            }
        }
    }

    fn merge(&mut self, other: Self) {
        if self.id.is_none() {
            self.id = other.id;
        }
        if self.command.is_none() {
            self.command = other.command;
        }
        if !other.output.is_empty() {
            self.output = other.output;
        }
        if other.status.is_some() {
            self.status = other.status;
        }
        if other.error.is_some() {
            self.error = other.error;
        }
        self.completed |= other.completed;
    }

    fn render(&self) -> String {
        let mut output = String::new();
        output.push_str("$ ");
        output.push_str(self.command.as_deref().unwrap_or("command"));
        let summary = command_output_summary(&self.output, self.status.as_deref());
        if !summary.is_empty() {
            output.push_str("  ");
            output.push_str(&summary);
        }
        output.push('\n');
        output.push_str(&normalize_codex_shell_wrapper_lines(&self.output));
        if let Some(error) = self.error.as_deref() {
            output.push_str("Error: ");
            output.push_str(error.trim());
            output.push('\n');
        }
        output
    }
}

fn command_output_summary(output: &str, status: Option<&str>) -> String {
    let mut summary = format!("{} lines, {} bytes", output.lines().count(), output.len());
    if let Some(status) = status.filter(|status| !status.trim().is_empty()) {
        summary.push_str(", exit/status ");
        summary.push_str(status);
    }
    summary
}

fn command_text(item: &Value) -> Option<String> {
    command_display_from_fields(item, &["command", "cmd", "command_line"])
}

fn with_trailing_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn codex_formatter_correlates_interleaved_reviews_across_chunks() {
        let event = |thread, turn, phase| {
            let params = json!({"threadId":thread,"turnId":turn,"reviewId":"r",
                "review":{"status":"denied","rationale":"API_KEY=secretvalue"},
                "action":{"command":"cargo test"}});
            format!(
                "{}\n",
                json!({"method":format!("item/autoApprovalReview/{phase}"),"params":params})
            )
        };
        let mut formatter = CodexJsonlDisplayFormatter::enabled();
        let mut output = String::new();
        for line in [
            event("a", "1", "started"),
            event("a", "2", "started"),
            event("b", "1", "started"),
            event("a", "1", "completed"),
            event("a", "1", "started"),
            event("a", "1", "completed"),
        ] {
            output.push_str(&formatter.format_chunk(&line[..10]));
            output.push_str(&formatter.format_chunk(&line[10..]));
        }
        output.push_str(&formatter.finish());
        assert_eq!(output.matches("Auto-review denied").count(), 1);
        assert_eq!(output.matches("Auto-review pending").count(), 2);
        assert!(!output.contains("secretvalue"));
    }

    #[test]
    fn codex_formatter_hides_lifecycle_and_pretty_prints_agent_json() {
        let mut formatter = CodexJsonlDisplayFormatter::enabled();
        let input = [
            json!({"type": "thread.started", "thread_id": "abc"}),
            json!({
                "type": "agent_message",
                "text": "{\"changed_files\":[\"src/lib.rs\"],\"validation_summary\":\"ok\"}"
            }),
            json!({"type": "turn.completed"}),
        ]
        .into_iter()
        .map(|value| serde_json::to_string(&value).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

        let mut output = formatter.format_chunk(&input);
        output.push_str(&formatter.finish());

        assert!(output.contains("Structured response:"));
        assert!(output.contains("\"changed_files\": ["));
        assert!(output.contains("\"src/lib.rs\""));
        assert!(!output.contains("thread.started"));
        assert!(!output.contains("item.completed"));
    }

    #[test]
    fn codex_formatter_formats_split_command_events_as_one_block() {
        let event = serde_json::to_string(&json!({
            "type": "item.completed",
            "item": {
                "type": "command_execution",
                "command": "cargo test",
                "aggregated_output": "running tests\nok\n",
                "exit_code": 0
            }
        }))
        .unwrap();
        let split = event.len() / 2;
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        assert_eq!(formatter.format_chunk(&event[..split]), "");
        let mut output = formatter.format_chunk(&event[split..]);
        output.push_str(&formatter.finish());

        assert!(output.contains("$ cargo test"));
        assert!(output.contains("running tests\nok\n"));
        assert!(output.contains("2 lines, 17 bytes, exit/status 0"));
        assert!(output.contains("exit/status 0"));
        assert!(!output.contains("Command started"));
        assert!(!output.contains("Command completed"));
        assert!(!output.contains("aggregated_output"));
    }

    #[test]
    fn codex_formatter_merges_started_and_completed_command_events() {
        let started = serde_json::to_string(&json!({
            "type": "item.started",
            "item": {
                "id": "cmd-1",
                "type": "command_execution",
                "command": "cargo test"
            }
        }))
        .unwrap();
        let completed = serde_json::to_string(&json!({
            "type": "item.completed",
            "item": {
                "id": "cmd-1",
                "type": "command_execution",
                "command": "cargo test",
                "aggregated_output": "ok\n",
                "exit_code": 0
            }
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        let mut output = formatter.format_chunk(&format!("{started}\n{completed}\n"));
        output.push_str(&formatter.finish());

        assert_eq!(output.matches("$ cargo test").count(), 1);
        assert!(output.contains("ok\n"));
        assert!(output.contains("1 lines, 3 bytes, exit/status 0"));
        assert!(!output.contains("Command started"));
        assert!(!output.contains("Command completed"));
    }

    #[test]
    fn codex_formatter_renders_incomplete_command_start_on_finish() {
        let started = serde_json::to_string(&json!({
            "type": "item.started",
            "item": {
                "id": "cmd-1",
                "type": "command_execution",
                "command": "cargo test"
            }
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        assert_eq!(formatter.format_chunk(&format!("{started}\n")), "");
        let output = formatter.finish();

        assert_eq!(output.matches("$ cargo test").count(), 1);
        assert!(output.contains("0 lines, 0 bytes"));
    }

    #[test]
    fn codex_formatter_renders_nested_agent_completion_when_not_duplicate() {
        let completed = serde_json::to_string(&json!({
            "type": "item.completed",
            "item": {
                "type": "agent_message",
                "text": "only payload"
            }
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        let mut output = formatter.format_chunk(&format!("{completed}\n"));
        output.push_str(&formatter.finish());

        assert_eq!(output, "only payload\n");
    }

    #[test]
    fn codex_formatter_suppresses_adjacent_completed_agent_echoes() {
        let shown = serde_json::to_string(&json!({
            "type": "agent_message",
            "text": "already shown"
        }))
        .unwrap();
        let hidden = serde_json::to_string(&json!({"type": "turn.completed"})).unwrap();
        let completed = serde_json::to_string(&json!({
            "type": "item.completed",
            "item": {
                "type": "agent_message",
                "text": "already shown"
            }
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        let mut output = formatter.format_chunk(&format!("{shown}\n{hidden}\n{completed}\n"));
        output.push_str(&formatter.finish());

        assert_eq!(output, "already shown\n");
    }

    #[test]
    fn codex_formatter_renders_duplicate_agent_messages_after_visible_output() {
        let shown = serde_json::to_string(&json!({
            "type": "agent_message",
            "text": "repeat payload"
        }))
        .unwrap();
        let completed = serde_json::to_string(&json!({
            "type": "item.completed",
            "item": {
                "type": "agent_message",
                "text": "repeat payload"
            }
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        let mut output =
            formatter.format_chunk(&format!("{shown}\nvisible raw output\n{completed}\n"));
        output.push_str(&formatter.finish());

        assert_eq!(
            output,
            "repeat payload\nvisible raw output\nrepeat payload\n"
        );
    }

    #[test]
    fn codex_formatter_preserves_non_json_and_unknown_json() {
        let mut formatter = CodexJsonlDisplayFormatter::enabled();
        assert_eq!(
            formatter.format_chunk("plain terminal text"),
            "plain terminal text"
        );
        assert_eq!(normalize_codex_jsonl_display_text("{\"ok\":true}\n"), None);
    }

    #[test]
    fn codex_formatter_normalizes_complete_powershell_wrapper_lines_only() {
        let wrapper = r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command "Get-ChildItem src""#;
        let event = serde_json::to_string(&json!({
            "type": "agent_message",
            "text": format!("  {wrapper}  \nmentions {wrapper}\n")
        }))
        .unwrap();
        let mut formatter = CodexJsonlDisplayFormatter::enabled();

        let mut output = formatter.format_chunk(&format!("{event}\n"));
        output.push_str(&formatter.finish());

        assert_eq!(
            output,
            format!("  Get-ChildItem src  \nmentions {wrapper}\n")
        );

        let raw_json = format!(
            "{{\"command\":{}}}\n",
            serde_json::to_string(wrapper).unwrap()
        );
        assert_eq!(
            normalize_codex_jsonl_display_text(&raw_json),
            None,
            "unknown raw JSONL remains evidence-faithful"
        );
    }

    #[test]
    fn non_codex_formatter_preserves_powershell_wrapper_lines() {
        let wrapper = r#"pwsh.exe -Command "Get-ChildItem src""#;
        let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Antigravity);

        assert_eq!(formatter.format_chunk(wrapper), wrapper);
        assert_eq!(formatter.finish(), "");
    }
}
