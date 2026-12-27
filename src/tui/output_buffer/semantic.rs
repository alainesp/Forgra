use crate::artifacts::TranscriptEvent;

pub(in crate::tui) const SEMANTIC_TRANSCRIPT_EVENT_LIMIT: usize = 10_000;
pub(in crate::tui) const SEMANTIC_TRANSCRIPT_BYTE_LIMIT: usize = 1024 * 1024;

pub(in crate::tui) const FORGRA_OVERFLOW_METHOD: &str = "forgra/visible-overflow";
pub(in crate::tui) const FORGRA_OVERFLOW_NAME: &str = "visible_overflow";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SemanticOverflowStats {
    pub(in crate::tui) dropped_events: usize,
    pub(in crate::tui) dropped_bytes: usize,
}

pub(in crate::tui) fn append_bounded_semantic_event(
    events: &mut Vec<TranscriptEvent>,
    event: TranscriptEvent,
    overflow: &mut SemanticOverflowStats,
    transcript_path: &str,
) {
    let prior = match &event {
        TranscriptEvent::ToolOutput { method: Some(method), item_id: Some(id), .. } if method == "acp/tool" || method == "forgra/steer" => {
            events.iter_mut().rev().take_while(|previous| crate::tui::transcript::native_prompt_text(previous).is_none()).find(|previous| matches!(previous, TranscriptEvent::ToolOutput { method: Some(m), item_id: Some(i), .. } if m == method && i == id))
        }
        _ => None,
    };
    if let Some(previous) = prior {
        *previous = event;
    } else if let Some(last) = events.last_mut()
        && semantic_overflow_marker_body(last).is_none()
        && last.coalesces_with(&event)
    {
        last.push_body(event.body());
    } else {
        events.push(event);
    }
    trim_bounded_semantic_events(events, overflow, transcript_path);
}

pub(in crate::tui) fn trim_bounded_semantic_events(
    events: &mut Vec<TranscriptEvent>,
    overflow: &mut SemanticOverflowStats,
    transcript_path: &str,
) {
    let mut byte_count = semantic_events_approx_bytes(events);
    while semantic_visible_event_count(events) > SEMANTIC_TRANSCRIPT_EVENT_LIMIT {
        let Some(drop_index) = semantic_event_drop_index(events) else {
            break;
        };
        let removed = events.remove(drop_index);
        overflow.dropped_events = overflow.dropped_events.saturating_add(1);
        overflow.dropped_bytes = overflow
            .dropped_bytes
            .saturating_add(semantic_event_approx_bytes(&removed));
        byte_count = semantic_events_approx_bytes(events);
    }

    while byte_count > SEMANTIC_TRANSCRIPT_BYTE_LIMIT {
        let excess = byte_count.saturating_sub(SEMANTIC_TRANSCRIPT_BYTE_LIMIT);
        let Some(trim_index) = semantic_event_body_trim_index(events) else {
            break;
        };
        // Exchange text lives in both the Markdown body and structured parameters.
        // Evict the pair as a unit so neither copy outlives the byte budget.
        if is_exchange(&events[trim_index]) {
            let removed = events.remove(trim_index);
            let dropped = semantic_event_approx_bytes(&removed);
            overflow.dropped_events += 1;
            overflow.dropped_bytes = overflow.dropped_bytes.saturating_add(dropped);
            byte_count = byte_count.saturating_sub(dropped);
            continue;
        }
        let dropped = trim_string_prefix_to_char_boundary(events[trim_index].body_mut(), excess);
        if dropped == 0 {
            break;
        }
        overflow.dropped_bytes = overflow.dropped_bytes.saturating_add(dropped);
        byte_count = byte_count.saturating_sub(dropped);
    }

    if overflow.dropped_events > 0 || overflow.dropped_bytes > 0 {
        upsert_semantic_overflow_marker(events, *overflow, transcript_path);
    }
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
                + params.to_string().len()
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

pub(in crate::tui) fn semantic_events_approx_bytes(events: &[TranscriptEvent]) -> usize {
    events.iter().map(semantic_event_approx_bytes).sum()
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

fn semantic_visible_event_count(events: &[TranscriptEvent]) -> usize {
    events
        .iter()
        .filter(|event| semantic_overflow_marker_body(event).is_none())
        .count()
}

fn semantic_event_drop_index(events: &[TranscriptEvent]) -> Option<usize> {
    events
        .iter()
        .position(|event| semantic_overflow_marker_body(event).is_none())
}

fn is_exchange(event: &TranscriptEvent) -> bool {
    matches!(event, TranscriptEvent::ToolCall { method, .. } if method == crate::user_questions::EXCHANGE)
}

fn semantic_event_body_trim_index(events: &[TranscriptEvent]) -> Option<usize> {
    events.iter().position(|event| {
        semantic_overflow_marker_body(event).is_none()
            && (!event.body().is_empty() || is_exchange(event))
    })
}

fn upsert_semantic_overflow_marker(
    events: &mut Vec<TranscriptEvent>,
    overflow: SemanticOverflowStats,
    transcript_path: &str,
) {
    let marker = semantic_overflow_marker_event(overflow, transcript_path);
    if events
        .first()
        .is_some_and(|event| semantic_overflow_marker_body(event).is_some())
    {
        events[0] = marker;
    } else {
        events.insert(0, marker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_buffer_keeps_tail_and_inserts_overflow_marker() {
        let mut events = Vec::new();
        let mut overflow = SemanticOverflowStats::default();
        for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
            append_bounded_semantic_event(
                &mut events,
                TranscriptEvent::tool_output(
                    Some(format!("method-{index}")),
                    Some(format!("name-{index}")),
                    format!("event-{index}"),
                ),
                &mut overflow,
                ".forgra/tasks/task/logs/transcript.log",
            );
        }

        assert_eq!(
            semantic_visible_event_count(&events),
            SEMANTIC_TRANSCRIPT_EVENT_LIMIT
        );
        assert!(semantic_overflow_marker_body(&events[0]).is_some());
        assert!(
            events
                .iter()
                .any(|event| event.body().contains("event-10004"))
        );
        assert!(!events.iter().any(|event| event.body() == "event-0"));
    }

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
}
