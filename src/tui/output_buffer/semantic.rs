use std::mem;
use std::ops::Deref;

use serde_json::{Number, Value};

use crate::artifacts::TranscriptEvent;
use crate::user_questions::EXCHANGE;

pub(in crate::tui) const SEMANTIC_TRANSCRIPT_EVENT_LIMIT: usize = 10_000;
pub(in crate::tui) const SEMANTIC_TRANSCRIPT_BYTE_LIMIT: usize = 1024 * 1024;

pub(in crate::tui) const FORGRA_OVERFLOW_METHOD: &str = "forgra/visible-overflow";
pub(in crate::tui) const FORGRA_OVERFLOW_NAME: &str = "visible_overflow";
const SESSION_PROMPT_METHOD: &str = "forgra/codex-session-prompt";

fn is_session_prompt_boundary(event: &TranscriptEvent) -> bool {
    matches!(
        event,
        TranscriptEvent::ToolOutput {
            method: Some(method),
            ..
        } if method == SESSION_PROMPT_METHOD
    )
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SemanticOverflowStats {
    pub(in crate::tui) dropped_events: usize,
    pub(in crate::tui) dropped_bytes: usize,
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct BoundedSemanticBuffer {
    events: Vec<TranscriptEvent>,
    sizes: Vec<usize>,
    head: usize,
    approx_bytes: usize,
    visible_count: usize,
}

impl Deref for BoundedSemanticBuffer {
    type Target = [TranscriptEvent];

    fn deref(&self) -> &Self::Target {
        self.events()
    }
}

impl BoundedSemanticBuffer {
    pub(in crate::tui) fn new() -> Self {
        Self::default()
    }

    pub(in crate::tui) fn from_vec(events: Vec<TranscriptEvent>) -> Self {
        let sizes = events
            .iter()
            .map(semantic_event_approx_bytes)
            .collect::<Vec<_>>();
        let approx_bytes = sizes.iter().copied().sum();
        let visible_count = events
            .iter()
            .filter(|event| semantic_overflow_marker_body(event).is_none())
            .count();
        Self {
            events,
            sizes,
            head: 0,
            approx_bytes,
            visible_count,
        }
    }

    pub(in crate::tui) fn into_vec(mut self) -> Vec<TranscriptEvent> {
        if self.head > 0 {
            self.events.drain(..self.head);
        }
        self.events
    }

    pub(in crate::tui) fn clone_vec(&self) -> Vec<TranscriptEvent> {
        self.events[self.head..].to_vec()
    }

    pub(in crate::tui) fn clear(&mut self) {
        self.events.clear();
        self.sizes.clear();
        self.head = 0;
        self.approx_bytes = 0;
        self.visible_count = 0;
    }

    pub(in crate::tui) fn is_empty(&self) -> bool {
        self.head >= self.events.len()
    }

    pub(in crate::tui) fn len(&self) -> usize {
        self.events.len().saturating_sub(self.head)
    }

    pub(in crate::tui) fn events(&self) -> &[TranscriptEvent] {
        &self.events[self.head..]
    }

    pub(in crate::tui) fn insert(&mut self, logical_index: usize, event: TranscriptEvent) {
        let size = semantic_event_approx_bytes(&event);
        let visible = semantic_overflow_marker_body(&event).is_none();
        let absolute_index = self
            .head
            .saturating_add(logical_index)
            .min(self.events.len());
        self.events.insert(absolute_index, event);
        self.sizes.insert(absolute_index, size);
        self.approx_bytes = self.approx_bytes.saturating_add(size);
        if visible {
            self.visible_count = self.visible_count.saturating_add(1);
        }
    }

    pub(in crate::tui) fn retain(&mut self, mut keep: impl FnMut(&TranscriptEvent) -> bool) {
        let mut new_events = Vec::with_capacity(self.len());
        let mut new_sizes = Vec::with_capacity(self.len());
        let mut approx_bytes = 0_usize;
        let mut visible_count = 0_usize;
        for (event, size) in self
            .events
            .drain(self.head..)
            .zip(self.sizes.drain(self.head..))
        {
            if keep(&event) {
                approx_bytes = approx_bytes.saturating_add(size);
                if semantic_overflow_marker_body(&event).is_none() {
                    visible_count = visible_count.saturating_add(1);
                }
                new_events.push(event);
                new_sizes.push(size);
            }
        }
        self.events = new_events;
        self.sizes = new_sizes;
        self.head = 0;
        self.approx_bytes = approx_bytes;
        self.visible_count = visible_count;
    }

    pub(in crate::tui) fn update_at(
        &mut self,
        logical_index: usize,
        update: impl FnOnce(&mut TranscriptEvent),
    ) -> bool {
        let Some(index) = self.head.checked_add(logical_index) else {
            return false;
        };
        if index >= self.events.len() {
            return false;
        }
        let old_size = self.sizes[index];
        let old_visible = semantic_overflow_marker_body(&self.events[index]).is_none();
        update(&mut self.events[index]);
        let new_size = semantic_event_approx_bytes(&self.events[index]);
        let new_visible = semantic_overflow_marker_body(&self.events[index]).is_none();
        self.sizes[index] = new_size;
        self.approx_bytes = self
            .approx_bytes
            .saturating_sub(old_size)
            .saturating_add(new_size);
        if old_visible != new_visible {
            if new_visible {
                self.visible_count = self.visible_count.saturating_add(1);
            } else {
                self.visible_count = self.visible_count.saturating_sub(1);
            }
        }
        true
    }

    pub(in crate::tui) fn update_rev_matching(
        &mut self,
        predicate: impl Fn(&TranscriptEvent) -> bool,
        update: impl FnOnce(&mut TranscriptEvent) -> bool,
    ) -> Option<bool> {
        let index = (self.head..self.events.len())
            .rev()
            .find(|&index| predicate(&self.events[index]))?;
        let old_size = self.sizes[index];
        let old_visible = semantic_overflow_marker_body(&self.events[index]).is_none();
        let changed = update(&mut self.events[index]);
        if changed {
            let new_size = semantic_event_approx_bytes(&self.events[index]);
            let new_visible = semantic_overflow_marker_body(&self.events[index]).is_none();
            self.sizes[index] = new_size;
            self.approx_bytes = self
                .approx_bytes
                .saturating_sub(old_size)
                .saturating_add(new_size);
            if old_visible != new_visible {
                if new_visible {
                    self.visible_count = self.visible_count.saturating_add(1);
                } else {
                    self.visible_count = self.visible_count.saturating_sub(1);
                }
            }
        }
        Some(changed)
    }

    pub(in crate::tui) fn update_matching(
        &mut self,
        predicate: impl Fn(&TranscriptEvent) -> bool,
        update: impl FnOnce(&mut TranscriptEvent),
    ) -> bool {
        let Some(index) =
            (self.head..self.events.len()).find(|&index| predicate(&self.events[index]))
        else {
            return false;
        };
        let logical = index - self.head;
        self.update_at(logical, update)
    }

    pub(in crate::tui) fn append(
        &mut self,
        event: TranscriptEvent,
        overflow: &mut SemanticOverflowStats,
        transcript_path: &str,
    ) {
        self.append_with_turn_boundary(
            event,
            overflow,
            transcript_path,
            is_session_prompt_boundary,
        );
    }

    pub(in crate::tui) fn append_with_turn_boundary(
        &mut self,
        event: TranscriptEvent,
        overflow: &mut SemanticOverflowStats,
        transcript_path: &str,
        is_turn_boundary: impl Fn(&TranscriptEvent) -> bool,
    ) {
        let prior = match &event {
            TranscriptEvent::ToolOutput {
                method: Some(method),
                item_id: Some(id),
                ..
            } if method == "acp/tool" || method == "forgra/steer" => self.events[self.head..]
                .iter()
                .rev()
                .take_while(|previous| !is_turn_boundary(previous))
                .position(|previous| {
                    matches!(previous, TranscriptEvent::ToolOutput { method: Some(m), item_id: Some(i), .. } if m == method && i == id)
                })
                .map(|offset| self.events.len() - 1 - offset),
            _ => None,
        };
        if let Some(index) = prior {
            self.replace_event_at(index, event);
        } else if let Some(last_index) = self.events.len().checked_sub(1)
            && last_index >= self.head
            && semantic_overflow_marker_body(&self.events[last_index]).is_none()
            && self.events[last_index].coalesces_with(&event)
        {
            let added = event.body().len();
            self.events[last_index].push_body(event.body());
            self.sizes[last_index] = self.sizes[last_index].saturating_add(added);
            self.approx_bytes = self.approx_bytes.saturating_add(added);
        } else {
            self.push_event(event);
        }
        self.trim(overflow, transcript_path);
    }

    pub(in crate::tui) fn trim(
        &mut self,
        overflow: &mut SemanticOverflowStats,
        transcript_path: &str,
    ) {
        while self.visible_count > SEMANTIC_TRANSCRIPT_EVENT_LIMIT {
            let Some(dropped) = self.remove_first_visible() else {
                break;
            };
            overflow.dropped_events = overflow.dropped_events.saturating_add(1);
            overflow.dropped_bytes = overflow.dropped_bytes.saturating_add(dropped);
        }

        while self.approx_bytes > SEMANTIC_TRANSCRIPT_BYTE_LIMIT {
            let excess = self
                .approx_bytes
                .saturating_sub(SEMANTIC_TRANSCRIPT_BYTE_LIMIT);
            let Some(index) = self.body_trim_index() else {
                break;
            };
            if is_exchange(&self.events[index]) {
                let dropped = self.remove_at(index);
                overflow.dropped_events = overflow.dropped_events.saturating_add(1);
                overflow.dropped_bytes = overflow.dropped_bytes.saturating_add(dropped);
                continue;
            }
            let dropped =
                trim_string_prefix_to_char_boundary(self.events[index].body_mut(), excess);
            if dropped == 0 {
                break;
            }
            self.sizes[index] = self.sizes[index].saturating_sub(dropped);
            self.approx_bytes = self.approx_bytes.saturating_sub(dropped);
            overflow.dropped_bytes = overflow.dropped_bytes.saturating_add(dropped);
        }

        if overflow.dropped_events > 0 || overflow.dropped_bytes > 0 {
            self.upsert_overflow_marker(*overflow, transcript_path);
        }
    }

    fn push_event(&mut self, event: TranscriptEvent) {
        let size = semantic_event_approx_bytes(&event);
        let visible = semantic_overflow_marker_body(&event).is_none();
        self.events.push(event);
        self.sizes.push(size);
        self.approx_bytes = self.approx_bytes.saturating_add(size);
        if visible {
            self.visible_count = self.visible_count.saturating_add(1);
        }
    }

    fn replace_event_at(&mut self, index: usize, event: TranscriptEvent) {
        let old_size = self.sizes[index];
        let old_visible = semantic_overflow_marker_body(&self.events[index]).is_none();
        let new_size = semantic_event_approx_bytes(&event);
        let new_visible = semantic_overflow_marker_body(&event).is_none();
        self.events[index] = event;
        self.sizes[index] = new_size;
        self.approx_bytes = self
            .approx_bytes
            .saturating_sub(old_size)
            .saturating_add(new_size);
        if old_visible != new_visible {
            if new_visible {
                self.visible_count = self.visible_count.saturating_add(1);
            } else {
                self.visible_count = self.visible_count.saturating_sub(1);
            }
        }
    }

    fn compact_if_needed(&mut self) {
        if self.head == 0 {
            return;
        }
        if self.head >= self.events.len()
            || (self.head >= 256 && self.head * 2 >= self.events.len())
        {
            self.events.drain(..self.head);
            self.sizes.drain(..self.head);
            self.head = 0;
        }
    }

    fn remove_first_visible(&mut self) -> Option<usize> {
        if self.head >= self.events.len() {
            return None;
        }
        let first_is_marker = semantic_overflow_marker_body(&self.events[self.head]).is_some();
        let index = if first_is_marker {
            self.head + 1
        } else {
            self.head
        };
        if index >= self.events.len() {
            return None;
        }
        Some(self.remove_at(index))
    }

    fn remove_at(&mut self, index: usize) -> usize {
        let size = self.sizes[index];
        let visible = semantic_overflow_marker_body(&self.events[index]).is_none();
        let first_is_marker =
            self.head < index && semantic_overflow_marker_body(&self.events[self.head]).is_some();
        if index == self.head {
            self.events[self.head] = TranscriptEvent::Agent {
                body: String::new(),
            };
            self.sizes[self.head] = 0;
            self.head += 1;
            self.approx_bytes = self.approx_bytes.saturating_sub(size);
        } else if first_is_marker && index == self.head + 1 {
            // Keep the single overflow marker at the logical front while
            // evicting the first visible event in O(1).
            let marker = mem::replace(
                &mut self.events[self.head],
                TranscriptEvent::Agent {
                    body: String::new(),
                },
            );
            let marker_size = self.sizes[self.head];
            self.sizes[self.head] = 0;
            self.head += 1;
            self.events[self.head] = marker;
            self.sizes[self.head] = marker_size;
            self.approx_bytes = self.approx_bytes.saturating_sub(size);
        } else {
            self.events.remove(index);
            self.sizes.remove(index);
            self.approx_bytes = self.approx_bytes.saturating_sub(size);
        }
        if visible {
            self.visible_count = self.visible_count.saturating_sub(1);
        }
        self.compact_if_needed();
        size
    }

    fn body_trim_index(&self) -> Option<usize> {
        (self.head..self.events.len()).find(|&index| {
            semantic_overflow_marker_body(&self.events[index]).is_none()
                && (!self.events[index].body().is_empty() || is_exchange(&self.events[index]))
        })
    }

    fn upsert_overflow_marker(&mut self, overflow: SemanticOverflowStats, transcript_path: &str) {
        let marker = semantic_overflow_marker_event(overflow, transcript_path);
        let marker_size = semantic_event_approx_bytes(&marker);
        if self.head < self.events.len()
            && semantic_overflow_marker_body(&self.events[self.head]).is_some()
        {
            let old_size = self.sizes[self.head];
            self.events[self.head] = marker;
            self.sizes[self.head] = marker_size;
            self.approx_bytes = self
                .approx_bytes
                .saturating_sub(old_size)
                .saturating_add(marker_size);
        } else if self.head > 0 {
            self.head -= 1;
            self.events[self.head] = marker;
            self.sizes[self.head] = marker_size;
            self.approx_bytes = self.approx_bytes.saturating_add(marker_size);
        } else {
            self.events.insert(0, marker);
            self.sizes.insert(0, marker_size);
            self.approx_bytes = self.approx_bytes.saturating_add(marker_size);
        }
    }
}

pub(in crate::tui) fn append_bounded_semantic_event(
    events: &mut Vec<TranscriptEvent>,
    event: TranscriptEvent,
    overflow: &mut SemanticOverflowStats,
    transcript_path: &str,
) {
    append_bounded_semantic_event_with_turn_boundary(
        events,
        event,
        overflow,
        transcript_path,
        is_session_prompt_boundary,
    );
}

pub(in crate::tui) fn append_bounded_semantic_event_with_turn_boundary(
    events: &mut Vec<TranscriptEvent>,
    event: TranscriptEvent,
    overflow: &mut SemanticOverflowStats,
    transcript_path: &str,
    is_turn_boundary: impl Fn(&TranscriptEvent) -> bool,
) {
    let mut buffer = BoundedSemanticBuffer::from_vec(mem::take(events));
    buffer.append_with_turn_boundary(event, overflow, transcript_path, is_turn_boundary);
    *events = buffer.into_vec();
}

#[cfg(test)]
pub(in crate::tui) fn trim_bounded_semantic_events(
    events: &mut Vec<TranscriptEvent>,
    overflow: &mut SemanticOverflowStats,
    transcript_path: &str,
) {
    let mut buffer = BoundedSemanticBuffer::from_vec(mem::take(events));
    buffer.trim(overflow, transcript_path);
    *events = buffer.into_vec();
}

pub(in crate::tui) fn semantic_overflow_marker_event(
    overflow: SemanticOverflowStats,
    transcript_path: &str,
) -> TranscriptEvent {
    TranscriptEvent::tool_output(
        Some(FORGRA_OVERFLOW_METHOD.to_owned()),
        Some(FORGRA_OVERFLOW_NAME.to_owned()),
        format!(
            "Forgra omitted older live transcript events from this view (about {} events / {} bytes dropped; full transcript: {}).",
            overflow.dropped_events, overflow.dropped_bytes, transcript_path
        ),
    )
}

pub(in crate::tui) fn semantic_overflow_marker_body(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method, name, body, ..
        } if method.as_deref() == Some(FORGRA_OVERFLOW_METHOD)
            && name.as_deref() == Some(FORGRA_OVERFLOW_NAME) =>
        {
            Some(body)
        }
        _ => None,
    }
}

fn json_number_approx_bytes(number: &Number) -> usize {
    fn decimal_digits(mut value: u64) -> usize {
        let mut digits = 1;
        while value >= 10 {
            value /= 10;
            digits += 1;
        }
        digits
    }
    if let Some(value) = number.as_u64() {
        decimal_digits(value)
    } else if let Some(value) = number.as_i64() {
        decimal_digits(value.unsigned_abs()).saturating_add(1)
    } else {
        8
    }
}

fn json_value_approx_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(number) => json_number_approx_bytes(number),
        Value::String(text) => text.len().saturating_add(2),
        Value::Array(items) => items
            .iter()
            .map(json_value_approx_bytes)
            .sum::<usize>()
            .saturating_add(items.len().saturating_add(1)),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                key.len()
                    .saturating_add(4)
                    .saturating_add(json_value_approx_bytes(value))
            })
            .sum::<usize>()
            .saturating_add(1),
    }
}

pub(in crate::tui) fn semantic_event_approx_bytes(event: &TranscriptEvent) -> usize {
    let metadata_bytes = match event {
        TranscriptEvent::Agent { .. } => 16,
        TranscriptEvent::ToolCall {
            method,
            name,
            item_id,
            command,
            status,
            params,
            ..
        } => {
            64 + method.len()
                + name.as_ref().map_or(0, String::len)
                + item_id.as_ref().map_or(0, String::len)
                + command.as_ref().map_or(0, String::len)
                + status.as_ref().map_or(0, String::len)
                + json_value_approx_bytes(params)
        }
        TranscriptEvent::ToolOutput {
            method,
            name,
            item_id,
            command,
            status,
            ..
        } => {
            64 + method.as_ref().map_or(0, String::len)
                + name.as_ref().map_or(0, String::len)
                + item_id.as_ref().map_or(0, String::len)
                + command.as_ref().map_or(0, String::len)
                + status.as_ref().map_or(0, String::len)
        }
    };
    metadata_bytes.saturating_add(event.body().len())
}

#[cfg(test)]
pub(in crate::tui) fn semantic_events_approx_bytes(events: &[TranscriptEvent]) -> usize {
    events.iter().map(semantic_event_approx_bytes).sum()
}

#[cfg(test)]
fn semantic_visible_event_count(events: &[TranscriptEvent]) -> usize {
    events
        .iter()
        .filter(|event| semantic_overflow_marker_body(event).is_none())
        .count()
}

pub(in crate::tui) fn trim_string_prefix_to_char_boundary(
    value: &mut String,
    bytes: usize,
) -> usize {
    if bytes == 0 || value.is_empty() {
        return 0;
    }
    let mut end = bytes.min(value.len());
    while end < value.len() && !value.is_char_boundary(end) {
        end = end.saturating_add(1);
    }
    value.drain(..end);
    end
}

fn is_exchange(event: &TranscriptEvent) -> bool {
    matches!(event, TranscriptEvent::ToolCall { method, .. } if method == EXCHANGE)
}

#[cfg(test)]
mod tests {
    use super::{
        BoundedSemanticBuffer, SEMANTIC_TRANSCRIPT_BYTE_LIMIT, SEMANTIC_TRANSCRIPT_EVENT_LIMIT,
        SemanticOverflowStats, TranscriptEvent, append_bounded_semantic_event,
        append_bounded_semantic_event_with_turn_boundary, semantic_events_approx_bytes,
        semantic_overflow_marker_body, semantic_visible_event_count, trim_bounded_semantic_events,
    };

    #[test]
    fn semantic_buffer_evicts_oversized_exchange_metadata_and_body_together() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let id = ExplainIdentity::new(false);
        let text = "x".repeat(SEMANTIC_TRANSCRIPT_BYTE_LIMIT + 1);
        for event in [
            exchange(&id, &text, None, false),
            exchange(&id, "Q?", Some(&text), false),
        ] {
            let mut events = vec![event, TranscriptEvent::agent("tail")];
            let mut overflow = SemanticOverflowStats::default();
            trim_bounded_semantic_events(&mut events, &mut overflow, "log");
            assert_eq!(overflow.dropped_events, 1);
            assert!(semantic_events_approx_bytes(&events) < SEMANTIC_TRANSCRIPT_BYTE_LIMIT);
            assert_eq!(events.last().unwrap().body(), "tail");
        }
    }

    #[test]
    fn semantic_buffer_trims_coalesced_event_body_for_byte_cap() {
        let mut events = Vec::new();
        let mut overflow = SemanticOverflowStats::default();
        let body = format!(
            "old semantic prefix{}newest semantic tail",
            "x".repeat(SEMANTIC_TRANSCRIPT_BYTE_LIMIT + 4096)
        );

        append_bounded_semantic_event(
            &mut events,
            TranscriptEvent::agent(body),
            &mut overflow,
            ".forgra/tasks/task/logs/transcript.log",
        );

        assert!(semantic_overflow_marker_body(&events[0]).is_some());
        assert_eq!(semantic_visible_event_count(&events), 1);
        assert!(
            events
                .iter()
                .any(|event| event.body().contains("newest semantic tail"))
        );
        assert!(
            !events
                .iter()
                .any(|event| event.body().starts_with("old semantic prefix"))
        );
    }

    #[test]
    fn bounded_semantic_buffer_evicts_updates_and_compacts_cleanly() {
        let mut buffer = BoundedSemanticBuffer::new();
        let mut overflow = SemanticOverflowStats::default();
        for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 300) {
            buffer.append(
                TranscriptEvent::ToolCall {
                    method: "tool/run".to_owned(),
                    name: Some(format!("tool-{index}")),
                    params: serde_json::Value::Null,
                    body: format!("event-{index}"),
                    item_id: Some(format!("item-{index}")),
                    command: None,
                    status: None,
                },
                &mut overflow,
                ".forgra/tasks/task/logs/transcript.log",
            );
        }
        assert!(overflow.dropped_events >= 300);
        assert!(semantic_overflow_marker_body(&buffer[0]).is_some());
        assert_eq!(
            semantic_visible_event_count(&buffer),
            SEMANTIC_TRANSCRIPT_EVENT_LIMIT
        );

        let before_len = buffer.len();
        buffer.insert(1, TranscriptEvent::agent("inserted".to_owned()));
        assert_eq!(buffer.len(), before_len + 1);
        assert_eq!(buffer[1].body(), "inserted");

        buffer.update_at(1, |event| {
            if let TranscriptEvent::Agent { body } = event {
                body.push_str("-updated");
            }
        });
        assert_eq!(buffer[1].body(), "inserted-updated");

        buffer.retain(|event| event.body() != "inserted-updated");
        assert_eq!(buffer.len(), before_len);

        let expected = buffer.clone_vec();
        let owned = buffer.into_vec();
        assert_eq!(owned, expected);
    }

    #[test]
    fn semantic_buffer_replaces_tool_snapshots_within_turn_but_stops_at_prompt_boundary() {
        let mut buffer = BoundedSemanticBuffer::new();
        let mut overflow = SemanticOverflowStats::default();
        let path = ".forgra/codex/session.md";

        let snapshot = |method: &str, item_id: &str, body: &str| TranscriptEvent::ToolOutput {
            method: Some(method.to_owned()),
            name: Some("snapshot".to_owned()),
            body: body.to_owned(),
            item_id: Some(item_id.to_owned()),
            command: None,
            status: None,
        };

        buffer.append(
            snapshot("acp/tool", "tool-1", "turn1-tool-v1"),
            &mut overflow,
            path,
        );
        buffer.append(
            snapshot("forgra/steer", "steer-1", "turn1-steer-v1"),
            &mut overflow,
            path,
        );
        buffer.append(
            snapshot("acp/tool", "tool-1", "turn1-tool-v2"),
            &mut overflow,
            path,
        );
        buffer.append(
            snapshot("forgra/steer", "steer-1", "turn1-steer-v2"),
            &mut overflow,
            path,
        );

        assert_eq!(buffer.len(), 2);
        assert_eq!(buffer[0].body(), "turn1-tool-v2");
        assert_eq!(buffer[1].body(), "turn1-steer-v2");

        buffer.append(
            TranscriptEvent::tool_output(
                Some("forgra/codex-session-prompt".to_owned()),
                Some("codex_prompt".to_owned()),
                "second turn prompt",
            ),
            &mut overflow,
            path,
        );

        buffer.append(
            snapshot("acp/tool", "tool-1", "turn2-tool-v1"),
            &mut overflow,
            path,
        );
        buffer.append(
            snapshot("forgra/steer", "steer-1", "turn2-steer-v1"),
            &mut overflow,
            path,
        );
        buffer.append(
            snapshot("acp/tool", "tool-1", "turn2-tool-v2"),
            &mut overflow,
            path,
        );

        assert_eq!(buffer.len(), 5);
        assert_eq!(buffer[0].body(), "turn1-tool-v2");
        assert_eq!(buffer[1].body(), "turn1-steer-v2");
        assert_eq!(buffer[2].body(), "second turn prompt");
        assert_eq!(buffer[3].body(), "turn2-tool-v2");
        assert_eq!(buffer[4].body(), "turn2-steer-v1");
    }

    #[test]
    fn semantic_buffer_supports_custom_turn_boundary_predicate() {
        let is_custom_boundary = |event: &TranscriptEvent| {
            matches!(
                event,
                TranscriptEvent::ToolOutput {
                    method: Some(method),
                    ..
                } if method == "custom/turn-boundary"
            )
        };
        let snapshot = |item_id: &str, body: &str| TranscriptEvent::ToolOutput {
            method: Some("acp/tool".to_owned()),
            name: Some("tool".to_owned()),
            body: body.to_owned(),
            item_id: Some(item_id.to_owned()),
            command: None,
            status: None,
        };
        let prompt_event = || {
            TranscriptEvent::tool_output(
                Some("forgra/codex-session-prompt".to_owned()),
                Some("codex_prompt".to_owned()),
                "not a custom boundary",
            )
        };
        let custom_boundary_event = || {
            TranscriptEvent::tool_output(
                Some("custom/turn-boundary".to_owned()),
                Some("boundary".to_owned()),
                "turn break",
            )
        };

        let path = ".forgra/session.md";
        let mut buffer = BoundedSemanticBuffer::new();
        let mut overflow = SemanticOverflowStats::default();
        buffer.append_with_turn_boundary(
            snapshot("id-1", "v1"),
            &mut overflow,
            path,
            is_custom_boundary,
        );
        buffer.append_with_turn_boundary(prompt_event(), &mut overflow, path, is_custom_boundary);
        buffer.append_with_turn_boundary(
            snapshot("id-1", "v2"),
            &mut overflow,
            path,
            is_custom_boundary,
        );
        assert_eq!(buffer.len(), 2);
        assert_eq!(buffer[0].body(), "v2");
        assert_eq!(buffer[1].body(), "not a custom boundary");

        buffer.append_with_turn_boundary(
            custom_boundary_event(),
            &mut overflow,
            path,
            is_custom_boundary,
        );
        buffer.append_with_turn_boundary(
            snapshot("id-1", "v3"),
            &mut overflow,
            path,
            is_custom_boundary,
        );
        assert_eq!(buffer.len(), 4);
        assert_eq!(buffer[0].body(), "v2");
        assert_eq!(buffer[2].body(), "turn break");
        assert_eq!(buffer[3].body(), "v3");

        let mut events = Vec::new();
        let mut vec_overflow = SemanticOverflowStats::default();
        append_bounded_semantic_event_with_turn_boundary(
            &mut events,
            snapshot("id-2", "first"),
            &mut vec_overflow,
            path,
            is_custom_boundary,
        );
        append_bounded_semantic_event_with_turn_boundary(
            &mut events,
            snapshot("id-2", "updated"),
            &mut vec_overflow,
            path,
            is_custom_boundary,
        );
        append_bounded_semantic_event_with_turn_boundary(
            &mut events,
            custom_boundary_event(),
            &mut vec_overflow,
            path,
            is_custom_boundary,
        );
        append_bounded_semantic_event_with_turn_boundary(
            &mut events,
            snapshot("id-2", "after-boundary"),
            &mut vec_overflow,
            path,
            is_custom_boundary,
        );

        assert_eq!(events.len(), 3);
        assert_eq!(events[0].body(), "updated");
        assert_eq!(events[1].body(), "turn break");
        assert_eq!(events[2].body(), "after-boundary");
    }
}
