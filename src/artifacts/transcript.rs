use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harness_output::BoundedTextTail;

use super::TaskTranscriptFormat;

pub(crate) fn transcript_stdout_for_harness_response(
    stdout: &str,
    output: Option<&serde_json::Value>,
    markdown_output: Option<&str>,
) -> String {
    let filtered =
        strip_harness_protocol_from_stream(stdout, output).unwrap_or_else(|| stdout.to_owned());
    if output.is_some() {
        filtered
    } else {
        transcript_stdout_with_markdown_output(&filtered, markdown_output)
    }
}

pub(crate) const TRANSCRIPT_STDOUT_MARKER: &str = "<!-- forgra:transcript stdout -->";
pub(crate) const TRANSCRIPT_STDERR_MARKER: &str = "<!-- forgra:transcript stderr -->";
pub(crate) const TRANSCRIPT_V2_MARKER_PREFIX: &str = "<!-- forgra:transcript-v2 ";
pub(crate) const TRANSCRIPT_V3_MARKER_PREFIX: &str = "<!-- forgra:transcript-v3 ";
pub(crate) const TRANSCRIPT_END_MARKER: &str = "<!-- /forgra:transcript -->";
pub(crate) const TRANSCRIPT_CONTEXT_COMPACTION_METHOD: &str = "context_compaction";
pub(crate) const TRANSCRIPT_CONTEXT_COMPACTION_NAME: &str = "context_compaction";
pub(crate) const TRANSCRIPT_CONTEXT_COMPACTION_BODY: &str = "Context compacted\n";
pub(crate) const TRANSCRIPT_HARNESS_ANSWER_METHOD: &str = "forgra/harness-answer";
pub(crate) const TRANSCRIPT_HARNESS_ANSWER_NAME: &str = "harness_answer";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TranscriptStreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEvent {
    Agent {
        body: String,
    },
    ToolCall {
        method: String,
        name: Option<String>,
        params: Value,
        body: String,
        item_id: Option<String>,
        command: Option<String>,
        status: Option<String>,
    },
    ToolOutput {
        method: Option<String>,
        name: Option<String>,
        body: String,
        item_id: Option<String>,
        command: Option<String>,
        status: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptEventKind {
    Agent,
    ToolCall,
    ToolOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptBodyEncoding {
    Hex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEventMetadata {
    #[serde(rename = "type")]
    pub kind: TranscriptEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_encoding: Option<TranscriptBodyEncoding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl TranscriptEvent {
    pub fn agent(body: impl Into<String>) -> Self {
        Self::Agent { body: body.into() }
    }

    pub fn tool_call(
        method: impl Into<String>,
        name: Option<String>,
        params: Value,
        body: impl Into<String>,
    ) -> Self {
        Self::ToolCall {
            method: method.into(),
            name,
            params,
            body: body.into(),
            item_id: None,
            command: None,
            status: None,
        }
    }

    pub fn tool_output(
        method: Option<String>,
        name: Option<String>,
        body: impl Into<String>,
    ) -> Self {
        Self::ToolOutput {
            method,
            name,
            body: body.into(),
            item_id: None,
            command: None,
            status: None,
        }
    }

    pub fn kind(&self) -> TranscriptEventKind {
        match self {
            Self::Agent { .. } => TranscriptEventKind::Agent,
            Self::ToolCall { .. } => TranscriptEventKind::ToolCall,
            Self::ToolOutput { .. } => TranscriptEventKind::ToolOutput,
        }
    }

    pub fn body(&self) -> &str {
        match self {
            Self::Agent { body } | Self::ToolCall { body, .. } | Self::ToolOutput { body, .. } => {
                body
            }
        }
    }

    pub fn body_mut(&mut self) -> &mut String {
        match self {
            Self::Agent { body } | Self::ToolCall { body, .. } | Self::ToolOutput { body, .. } => {
                body
            }
        }
    }

    pub fn item_id(&self) -> Option<&str> {
        match self {
            Self::Agent { .. } => None,
            Self::ToolCall { item_id, .. } | Self::ToolOutput { item_id, .. } => item_id.as_deref(),
        }
    }

    pub fn command(&self) -> Option<&str> {
        match self {
            Self::Agent { .. } => None,
            Self::ToolCall { command, .. } | Self::ToolOutput { command, .. } => command.as_deref(),
        }
    }

    pub fn status(&self) -> Option<&str> {
        match self {
            Self::Agent { .. } => None,
            Self::ToolCall { status, .. } | Self::ToolOutput { status, .. } => status.as_deref(),
        }
    }

    pub fn with_item_id(mut self, item_id: Option<String>) -> Self {
        match &mut self {
            Self::Agent { .. } => {}
            Self::ToolCall {
                item_id: target, ..
            }
            | Self::ToolOutput {
                item_id: target, ..
            } => *target = item_id,
        }
        self
    }

    pub fn with_command(mut self, command: Option<String>) -> Self {
        match &mut self {
            Self::Agent { .. } => {}
            Self::ToolCall {
                command: target, ..
            }
            | Self::ToolOutput {
                command: target, ..
            } => *target = command,
        }
        self
    }

    pub fn with_status(mut self, status: Option<String>) -> Self {
        match &mut self {
            Self::Agent { .. } => {}
            Self::ToolCall { status: target, .. } | Self::ToolOutput { status: target, .. } => {
                *target = status
            }
        }
        self
    }

    pub fn has_command_metadata(&self) -> bool {
        self.command().is_some() || self.item_id().is_some() || self.status().is_some()
    }

    pub fn metadata(&self) -> TranscriptEventMetadata {
        match self {
            Self::Agent { .. } => TranscriptEventMetadata {
                kind: TranscriptEventKind::Agent,
                method: None,
                name: None,
                params: None,
                body_encoding: None,
                body_bytes: None,
                item_id: None,
                command: None,
                status: None,
            },
            Self::ToolCall {
                method,
                name,
                params,
                item_id,
                command,
                status,
                ..
            } => TranscriptEventMetadata {
                kind: TranscriptEventKind::ToolCall,
                method: Some(method.clone()),
                name: name.clone(),
                params: Some(params.clone()),
                body_encoding: None,
                body_bytes: None,
                item_id: item_id.clone(),
                command: command.clone(),
                status: status.clone(),
            },
            Self::ToolOutput {
                method,
                name,
                item_id,
                command,
                status,
                ..
            } => TranscriptEventMetadata {
                kind: TranscriptEventKind::ToolOutput,
                method: method.clone(),
                name: name.clone(),
                params: None,
                body_encoding: None,
                body_bytes: None,
                item_id: item_id.clone(),
                command: command.clone(),
                status: status.clone(),
            },
        }
    }

    pub fn coalesces_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Agent { .. }, Self::Agent { .. }) => true,
            (
                Self::ToolOutput {
                    method: left_method,
                    name: left_name,
                    item_id: left_item_id,
                    command: left_command,
                    status: left_status,
                    ..
                },
                Self::ToolOutput {
                    method: right_method,
                    name: right_name,
                    item_id: right_item_id,
                    command: right_command,
                    status: right_status,
                    ..
                },
            ) => {
                left_method == right_method
                    && left_name == right_name
                    && left_item_id == right_item_id
                    && left_command == right_command
                    && left_status == right_status
            }
            _ => false,
        }
    }

    pub fn push_body(&mut self, body: &str) {
        self.body_mut().push_str(body);
    }
}

impl TranscriptEventMetadata {
    fn into_event(self, body: String) -> TranscriptEvent {
        match self.kind {
            TranscriptEventKind::Agent => TranscriptEvent::Agent { body },
            TranscriptEventKind::ToolCall => TranscriptEvent::ToolCall {
                method: self.method.unwrap_or_default(),
                name: self.name,
                params: self.params.unwrap_or(Value::Null),
                body,
                item_id: self.item_id,
                command: self.command,
                status: self.status,
            },
            TranscriptEventKind::ToolOutput => TranscriptEvent::ToolOutput {
                method: self.method,
                name: self.name,
                body,
                item_id: self.item_id,
                command: self.command,
                status: self.status,
            },
        }
    }
}

impl TranscriptStreamKind {
    pub(crate) fn marker(self) -> &'static str {
        match self {
            Self::Stdout => TRANSCRIPT_STDOUT_MARKER,
            Self::Stderr => TRANSCRIPT_STDERR_MARKER,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TranscriptStreamCapture {
    stdout: BoundedTextTail,
    stderr: BoundedTextTail,
    semantic_seen: bool,
    semantic_stream_seen: bool,
}

impl TranscriptStreamCapture {
    pub(crate) fn mark_semantic_seen(&mut self) {
        self.semantic_seen = true;
        self.semantic_stream_seen = true;
    }

    pub(crate) fn mark_semantic_transcript_seen(&mut self) {
        self.semantic_seen = true;
    }

    pub(crate) fn has_semantic(&self) -> bool {
        self.semantic_seen
    }

    pub(crate) fn has_semantic_stream(&self) -> bool {
        self.semantic_stream_seen
    }

    pub(crate) fn push(&mut self, kind: TranscriptStreamKind, text: &str) {
        match kind {
            TranscriptStreamKind::Stdout => self.stdout.push(text),
            TranscriptStreamKind::Stderr => self.stderr.push(text),
        }
    }

    pub(crate) fn unstreamed_text(&self, kind: TranscriptStreamKind, text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        let stream = self.stream(kind);
        if stream.is_empty() {
            return text.to_owned();
        }
        let trimmed = text.trim_end();
        if stream.contains(trimmed) {
            return String::new();
        }
        if let Some(remainder) = text.strip_prefix(stream) {
            return remainder.to_owned();
        }
        text[longest_suffix_prefix_overlap(stream, text)..].to_owned()
    }

    fn stream(&self, kind: TranscriptStreamKind) -> &str {
        match kind {
            TranscriptStreamKind::Stdout => self.stdout.as_str(),
            TranscriptStreamKind::Stderr => self.stderr.as_str(),
        }
    }
}

fn longest_suffix_prefix_overlap(left: &str, right: &str) -> usize {
    // KMP only needs the prefix that fits in the captured stream tail.
    let len = left.len().min(right.len());
    let pattern = &right.as_bytes()[..len];
    let tail = &left.as_bytes()[left.len() - len..];
    fn advance(pattern: &[u8], prefix: &[usize], mut matched: usize, byte: u8) -> usize {
        while matched > 0 && pattern[matched] != byte {
            matched = prefix[matched - 1];
        }
        matched + usize::from(pattern[matched] == byte)
    }

    let mut prefix = vec![0; len];
    for i in 1..len {
        prefix[i] = advance(pattern, &prefix, prefix[i - 1], pattern[i]);
    }
    // The two slices have equal length, so a full match can only occur at the
    // last byte. A matching UTF-8 suffix always ends on a character boundary.
    tail.iter()
        .fold(0, |matched, &byte| advance(pattern, &prefix, matched, byte))
}

pub(crate) fn transcript_source_has_markers(source: &str) -> bool {
    transcript_source_has_legacy_markers(source) || transcript_source_has_semantic_markers(source)
}

pub(crate) fn transcript_source_has_legacy_markers(source: &str) -> bool {
    source.contains(TRANSCRIPT_STDOUT_MARKER)
        || source.contains(TRANSCRIPT_STDERR_MARKER)
        || source.contains(TRANSCRIPT_END_MARKER)
}

pub(crate) fn transcript_source_has_semantic_markers(source: &str) -> bool {
    first_semantic_marker(source).is_some()
}

pub(crate) fn first_semantic_marker(source: &str) -> Option<usize> {
    next_semantic_transcript_marker(source, 0).map(|marker| marker.start)
}

// Walk record boundaries so literal markers in a body cannot change the format.
// The bounds are absolute file offsets, even when the body extends past the probe.
pub(crate) fn transcript_probe_body_range(probe: &str) -> Option<std::ops::Range<usize>> {
    let mut position = 0;
    while let Some(marker) = next_semantic_transcript_marker(probe, position) {
        position = marker.start + 1;
        match marker.format {
            TaskTranscriptFormat::LegacyV2 => {
                if let Ok(block) = marker.decode_block(probe) {
                    position = block.range.end;
                }
            }
            TaskTranscriptFormat::ReadableV3 => {
                if let Ok((_, body)) = decode_v3_body_range(probe, marker.start) {
                    if body.end >= probe.len() {
                        return Some(body);
                    }
                    position = body.end;
                }
            }
        }
    }
    None
}

pub fn encode_transcript_event(event: &TranscriptEvent) -> Result<String> {
    encode_transcript_event_for_format(event, TaskTranscriptFormat::ReadableV3)
}

pub(crate) fn encode_transcript_event_for_format(
    event: &TranscriptEvent,
    format: TaskTranscriptFormat,
) -> Result<String> {
    match format {
        TaskTranscriptFormat::LegacyV2 => encode_transcript_event_v2(event),
        TaskTranscriptFormat::ReadableV3 => encode_transcript_event_v3(event),
    }
}

fn encode_transcript_event_v2(event: &TranscriptEvent) -> Result<String> {
    let mut metadata = event.metadata();
    metadata.body_encoding = Some(TranscriptBodyEncoding::Hex);
    let body = hex_encode(event.body().as_bytes());
    let metadata = serde_json::to_vec(&metadata)?;
    let mut encoded = format!(
        "{}{} -->\n",
        TRANSCRIPT_V2_MARKER_PREFIX,
        hex_encode(&metadata)
    );
    encoded.push_str(&body);
    if !encoded.ends_with('\n') {
        encoded.push('\n');
    }
    encoded.push_str(TRANSCRIPT_END_MARKER);
    encoded.push('\n');
    Ok(encoded)
}

fn encode_transcript_event_v3(event: &TranscriptEvent) -> Result<String> {
    let mut metadata = event.metadata();
    metadata.body_bytes = Some(event.body().len());
    let metadata = serde_json::to_string(&metadata)?.replace("--", "\\u002d\\u002d");
    let mut encoded = format!("{TRANSCRIPT_V3_MARKER_PREFIX}{metadata} -->\n");
    encoded.push_str(event.body());
    if !event.body().is_empty() && !event.body().ends_with('\n') {
        encoded.push('\n');
    }
    Ok(encoded)
}

pub fn decode_transcript_events(source: &str) -> Result<Option<Vec<TranscriptEvent>>> {
    Ok(decode_transcript_event_blocks(source)?
        .map(|blocks| blocks.into_iter().map(|block| block.event).collect()))
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedTranscriptEventBlock {
    pub(crate) event: TranscriptEvent,
    pub(crate) range: std::ops::Range<usize>,
    pub(crate) lossless_body: bool,
}

#[derive(Debug, Default)]
pub(crate) struct LossyDecodedTranscript {
    pub(crate) events: Vec<TranscriptEvent>,
    // One byte offset per event, pointing at the first fragment after coalescing.
    pub(crate) event_offsets: Vec<usize>,
    pub(crate) had_omissions: bool,
}

#[derive(Debug, Clone, Copy)]
struct TranscriptRecordMarker {
    start: usize,
    format: TaskTranscriptFormat,
}

impl TranscriptRecordMarker {
    fn decode_block(self, source: &str) -> Result<DecodedTranscriptEventBlock> {
        match self.format {
            TaskTranscriptFormat::LegacyV2 => decode_v2_transcript_block(source, self.start),
            TaskTranscriptFormat::ReadableV3 => decode_v3_transcript_block(source, self.start),
        }
    }
}

pub(crate) fn decode_transcript_event_blocks(
    source: &str,
) -> Result<Option<Vec<DecodedTranscriptEventBlock>>> {
    let mut blocks = Vec::new();
    let mut position = 0;
    while let Some(marker) = next_semantic_transcript_marker(source, position) {
        let block = marker.decode_block(source)?;
        position = block.range.end;
        blocks.push(block);
    }
    Ok((!blocks.is_empty()).then_some(blocks))
}

pub(crate) fn decode_transcript_events_lossy(source: &str) -> Option<LossyDecodedTranscript> {
    let mut marker = next_semantic_transcript_marker(source, 0)?;
    let mut decoded = LossyDecodedTranscript::default();
    let mut coalesce_with_previous = true;
    loop {
        let next = match marker.decode_block(source) {
            Ok(block) => {
                decoded.append(block.event, marker.start, coalesce_with_previous);
                coalesce_with_previous = true;
                next_semantic_transcript_marker(source, block.range.end)
            }
            Err(_) => {
                decoded.had_omissions = true;
                let next = next_semantic_transcript_marker(source, marker.start + 1);
                let end = next.map_or(source.len(), |marker| marker.start);
                if marker.format == TaskTranscriptFormat::ReadableV3
                    && let Some(recovered) = recover_readable_v3_body(&source[marker.start..end])
                {
                    decoded.append(recovered.event, marker.start, coalesce_with_previous);
                    coalesce_with_previous = !recovered.skipped_text;
                } else {
                    coalesce_with_previous = false;
                }
                next
            }
        };
        let Some(next) = next else { break };
        marker = next;
    }
    Some(decoded)
}

fn next_semantic_transcript_marker(
    source: &str,
    position: usize,
) -> Option<TranscriptRecordMarker> {
    // Scan once, even when the rest of the file contains only one format.
    source
        .get(position..)?
        .match_indices("<!--")
        .find_map(|(offset, _)| {
            let start = position + offset;
            let record = &source[start..];
            let format = if record.starts_with(TRANSCRIPT_V3_MARKER_PREFIX) {
                TaskTranscriptFormat::ReadableV3
            } else if record.starts_with(TRANSCRIPT_V2_MARKER_PREFIX) {
                TaskTranscriptFormat::LegacyV2
            } else {
                return None;
            };
            Some(TranscriptRecordMarker { start, format })
        })
}

fn decode_v2_transcript_block(
    source: &str,
    marker_start: usize,
) -> Result<DecodedTranscriptEventBlock> {
    let metadata_start = marker_start + TRANSCRIPT_V2_MARKER_PREFIX.len();
    let marker_end = source[metadata_start..]
        .find(" -->")
        .map(|offset| metadata_start + offset)
        .ok_or_else(|| anyhow!("malformed transcript-v2 marker: missing marker close"))?;
    let metadata_hex = &source[metadata_start..marker_end];
    let metadata_bytes = hex_decode(metadata_hex)
        .with_context(|| "malformed transcript-v2 marker: metadata is not hex")?;
    let metadata: TranscriptEventMetadata = serde_json::from_slice(&metadata_bytes)
        .with_context(|| "malformed transcript-v2 marker: metadata is not valid JSON")?;
    let body_start = marker_end + " -->".len();
    let body_start = source[body_start..]
        .strip_prefix('\n')
        .map_or(body_start, |_| body_start + 1);
    let end_offset = source[body_start..]
        .find(TRANSCRIPT_END_MARKER)
        .ok_or_else(|| anyhow!("malformed transcript-v2 marker: missing end marker"))?;
    let body_end = body_start + end_offset;
    let raw_body = &source[body_start..body_end];
    let unencoded_body_ended_with_newline = raw_body.ends_with('\n');
    let mut body = raw_body.to_owned();
    if body.ends_with('\n') {
        body.pop();
    }
    let body_encoding = metadata.body_encoding;
    let lossless_body = match body_encoding {
        Some(TranscriptBodyEncoding::Hex) => true,
        None => !unencoded_body_ended_with_newline,
    };
    let body = match body_encoding {
        Some(TranscriptBodyEncoding::Hex) => {
            let bytes = hex_decode(&body)
                .with_context(|| "malformed transcript-v2 marker: body is not hex")?;
            String::from_utf8(bytes)
                .with_context(|| "malformed transcript-v2 marker: body is not UTF-8")?
        }
        None => body,
    };
    let record_end = body_end + TRANSCRIPT_END_MARKER.len();
    Ok(DecodedTranscriptEventBlock {
        event: metadata.into_event(body),
        range: marker_start..record_end,
        lossless_body,
    })
}

fn decode_v3_transcript_block(
    source: &str,
    marker_start: usize,
) -> Result<DecodedTranscriptEventBlock> {
    let (metadata, range) = decode_v3_body_range(source, marker_start)?;
    let mut record_end = range.end;
    let body = source
        .get(range)
        .ok_or_else(|| anyhow!("malformed transcript-v3 marker: truncated body"))?;
    if !body.is_empty() && !body.ends_with('\n') {
        if source.as_bytes().get(record_end) != Some(&b'\n') {
            bail!("malformed transcript-v3 marker: missing framing newline");
        }
        record_end += 1;
    }
    Ok(DecodedTranscriptEventBlock {
        event: metadata.into_event(body.to_owned()),
        range: marker_start..record_end,
        lossless_body: true,
    })
}

fn decode_v3_body_range(
    source: &str,
    marker_start: usize,
) -> Result<(TranscriptEventMetadata, std::ops::Range<usize>)> {
    let metadata_start = marker_start + TRANSCRIPT_V3_MARKER_PREFIX.len();
    let marker_end = source[metadata_start..]
        .find(" -->")
        .map(|offset| metadata_start + offset)
        .ok_or_else(|| anyhow!("malformed transcript-v3 marker: missing marker close"))?;
    let metadata: TranscriptEventMetadata =
        serde_json::from_str(&source[metadata_start..marker_end])
            .with_context(|| "malformed transcript-v3 marker: metadata is not valid JSON")?;
    let body_start = marker_end + " -->".len();
    if source.as_bytes().get(body_start) != Some(&b'\n') {
        bail!("malformed transcript-v3 marker: missing header newline");
    }
    if metadata.body_encoding.is_some() {
        bail!("malformed transcript-v3 marker: body encoding is not supported");
    }
    let body_bytes = metadata
        .body_bytes
        .ok_or_else(|| anyhow!("malformed transcript-v3 marker: missing body_bytes"))?;
    let body_start = body_start + 1;
    let body_end = body_start
        .checked_add(body_bytes)
        .ok_or_else(|| anyhow!("malformed transcript-v3 marker: body length overflow"))?;
    Ok((metadata, body_start..body_end))
}

struct ReadableV3Recovery {
    event: TranscriptEvent,
    skipped_text: bool,
}

fn recover_readable_v3_body(record: &str) -> Option<ReadableV3Recovery> {
    let (metadata, body) = decode_v3_body_range(record, 0).ok()?;
    let end = record.floor_char_boundary(body.end);
    (end > body.start).then(|| ReadableV3Recovery {
        event: metadata.into_event(record[body.start..end].to_owned()),
        skipped_text: end < record.len(),
    })
}

impl LossyDecodedTranscript {
    fn append(&mut self, event: TranscriptEvent, start: usize, coalesce: bool) {
        if coalesce
            && let Some(previous) = self.events.last_mut()
            && previous.coalesces_with(&event)
        {
            previous.push_body(event.body());
        } else {
            self.events.push(event);
            self.event_offsets.push(start);
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn hex_decode(source: &str) -> Result<Vec<u8>> {
    if !source.len().is_multiple_of(2) {
        bail!("hex length must be even");
    }
    let mut bytes = Vec::with_capacity(source.len() / 2);
    let raw = source.as_bytes();
    for index in (0..raw.len()).step_by(2) {
        let high = hex_value(raw[index]).ok_or_else(|| anyhow!("invalid hex digit"))?;
        let low = hex_value(raw[index + 1]).ok_or_else(|| anyhow!("invalid hex digit"))?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn visible_transcript_text(source: &str) -> String {
    let mut visible = String::new();
    for_each_visible_transcript_segment(source, |_, text| visible.push_str(text));
    visible
}

#[cfg(test)]
pub(crate) fn visible_transcript_stream_text(source: &str, kind: TranscriptStreamKind) -> String {
    let mut visible = String::new();
    for_each_visible_transcript_segment(source, |segment_kind, text| {
        if segment_kind == Some(kind) {
            visible.push_str(text);
        }
    });
    visible
}

pub(crate) fn for_each_visible_transcript_segment(
    source: &str,
    mut visit: impl FnMut(Option<TranscriptStreamKind>, &str),
) {
    let mut position = 0;
    let mut stream_kind = None;
    while let Some(marker) = next_transcript_marker(source, position) {
        if marker.start > position {
            visit(stream_kind, &source[position..marker.start]);
        }
        stream_kind = marker.kind;
        position = marker.end;
    }
    if position < source.len() {
        visit(stream_kind, &source[position..]);
    }
}

#[derive(Debug, Clone, Copy)]
struct TranscriptMarkerMatch {
    start: usize,
    end: usize,
    kind: Option<TranscriptStreamKind>,
}

fn next_transcript_marker(source: &str, position: usize) -> Option<TranscriptMarkerMatch> {
    let rest = &source[position..];
    [
        (TRANSCRIPT_STDOUT_MARKER, Some(TranscriptStreamKind::Stdout)),
        (TRANSCRIPT_STDERR_MARKER, Some(TranscriptStreamKind::Stderr)),
        (TRANSCRIPT_END_MARKER, None),
    ]
    .into_iter()
    .filter_map(|(marker, kind)| {
        rest.find(marker).map(|offset| TranscriptMarkerMatch {
            start: position + offset,
            end: position + offset + marker.len(),
            kind,
        })
    })
    .min_by_key(|marker| marker.start)
}

pub(crate) fn transcript_stderr_for_harness_response(
    stderr: &str,
    output: Option<&serde_json::Value>,
) -> String {
    strip_harness_protocol_from_stream(stderr, output).unwrap_or_else(|| stderr.to_owned())
}

fn transcript_stdout_with_markdown_output(stdout: &str, markdown_output: Option<&str>) -> String {
    let Some(markdown_output) = markdown_output else {
        return stdout.to_owned();
    };
    if stdout.is_empty() {
        return markdown_output.to_owned();
    }
    if markdown_output.is_empty() || stdout.contains(markdown_output) {
        return stdout.to_owned();
    }

    let mut transcript = stdout.to_owned();
    if !transcript.ends_with('\n') {
        transcript.push('\n');
    }
    transcript.push_str(markdown_output);
    transcript
}

fn strip_harness_protocol_from_stream(
    stream: &str,
    output: Option<&serde_json::Value>,
) -> Option<String> {
    let trimmed = stream.trim();
    if !trimmed.is_empty()
        && serde_json::from_str::<serde_json::Value>(trimmed)
            .is_ok_and(|value| should_strip_harness_value(&value, output))
    {
        return Some(String::new());
    }

    let mut filtered = String::with_capacity(stream.len());
    let mut stripped = false;
    for segment in stream.split_inclusive('\n') {
        let text = segment.trim();
        if text.is_empty() {
            filtered.push_str(segment);
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            filtered.push_str(segment);
            continue;
        };
        if should_strip_harness_value(&value, output) {
            stripped = true;
        } else {
            filtered.push_str(segment);
        }
    }

    stripped.then_some(filtered)
}

fn should_strip_harness_value(
    value: &serde_json::Value,
    output: Option<&serde_json::Value>,
) -> bool {
    is_codex_json_event(value)
        || is_codex_json_rpc_message(value)
        || output.is_some_and(|output| json_value_contains(value, output))
}

fn json_value_contains(value: &serde_json::Value, expected: &serde_json::Value) -> bool {
    if value == expected {
        return true;
    }
    match value {
        serde_json::Value::Array(values) => values
            .iter()
            .any(|value| json_value_contains(value, expected)),
        serde_json::Value::Object(values) => values
            .values()
            .any(|value| json_value_contains(value, expected)),
        serde_json::Value::String(value) => {
            serde_json::from_str(value).is_ok_and(|value| json_value_contains(&value, expected))
        }
        _ => false,
    }
}

fn is_codex_json_event(value: &serde_json::Value) -> bool {
    value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|kind| {
            matches!(
                kind,
                "thread.started"
                    | "turn.started"
                    | "turn.completed"
                    | "turn.failed"
                    | "item.started"
                    | "item.completed"
                    | "error"
                    | "agent_message"
            )
        })
}

fn is_codex_json_rpc_message(value: &serde_json::Value) -> bool {
    if value.get("jsonrpc").and_then(serde_json::Value::as_str) == Some("2.0") {
        return true;
    }
    value
        .get("method")
        .and_then(serde_json::Value::as_str)
        .is_some_and(is_codex_app_server_method)
}

fn is_codex_app_server_method(method: &str) -> bool {
    method.contains('/')
        || matches!(
            method,
            "initialized" | "warning" | "guardianWarning" | "configWarning" | "deprecationNotice"
        )
}
#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::harness_output::HARNESS_OUTPUT_TAIL_CAP;

    use super::*;
    #[test]
    fn transcript_v3_marker_round_trips_readable_semantic_events() {
        let event = TranscriptEvent::tool_call(
            "item/commandExecution/requestApproval",
            Some("command_approval".to_owned()),
            json!({ "command": "cargo test" }),
            "approval requested",
        );

        let encoded = encode_transcript_event(&event).unwrap();

        assert!(encoded.contains(TRANSCRIPT_V3_MARKER_PREFIX));
        assert!(encoded.contains("\"command\""));
        assert!(encoded.contains("approval requested"));
        assert!(!encoded.contains("body_encoding"));
        assert!(!encoded.contains("617070726f76616c20726571756573746564"));
        assert_eq!(
            decode_transcript_events(&encoded).unwrap(),
            Some(vec![event])
        );
    }

    #[test]
    fn transcript_v3_round_trips_exact_utf8_bodies_and_marker_like_content() {
        for body in [
            "",
            "multibyte 🦀 text",
            "one trailing newline\n",
            "two trailing newlines\n\n",
            "<!-- forgra:transcript-v3 {\"type\":\"agent\",\"body_bytes\":999} -->\nbody",
            "<!-- /forgra:transcript -->",
        ] {
            let event = TranscriptEvent::agent(body);
            let encoded = encode_transcript_event(&event).unwrap();
            assert!(encoded.contains(body));
            assert_eq!(
                decode_transcript_events(&encoded).unwrap(),
                Some(vec![event]),
                "body {body:?}"
            );
        }
    }

    #[test]
    fn transcript_v3_escapes_comment_unsafe_metadata_without_changing_it() {
        let event = TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("command--with--hyphens".to_owned()),
            "readable body",
        );

        let encoded = encode_transcript_event(&event).unwrap();
        let header = encoded.lines().next().unwrap();
        let metadata = header
            .strip_prefix(TRANSCRIPT_V3_MARKER_PREFIX)
            .unwrap()
            .strip_suffix(" -->")
            .unwrap();

        assert!(!metadata.contains("--"));
        assert!(metadata.contains("\\u002d\\u002d"));
        assert_eq!(
            decode_transcript_events(&encoded).unwrap(),
            Some(vec![event])
        );
    }

    #[test]
    fn transcript_strict_decode_reports_malformed_v2_and_v3_markers() {
        let malformed_v2 =
            "<!-- forgra:transcript-v2 not-hex -->\nbody\n<!-- /forgra:transcript -->";
        let malformed_v3 =
            "<!-- forgra:transcript-v3 {\"type\":\"agent\",\"body_bytes\":5} -->\nbody";

        assert!(decode_transcript_events(malformed_v2).is_err());
        assert!(decode_transcript_events(malformed_v3).is_err());
        assert!(transcript_source_has_semantic_markers(malformed_v2));
        assert!(transcript_source_has_semantic_markers(malformed_v3));
    }

    #[test]
    fn transcript_strict_decode_accepts_adjacent_v2_and_v3_records() {
        let legacy = encode_transcript_event_for_format(
            &TranscriptEvent::agent("legacy\n"),
            TaskTranscriptFormat::LegacyV2,
        )
        .unwrap();
        let readable = encode_transcript_event(&TranscriptEvent::agent("readable")).unwrap();

        assert_eq!(
            decode_transcript_events(&format!("{legacy}{readable}")).unwrap(),
            Some(vec![
                TranscriptEvent::agent("legacy\n"),
                TranscriptEvent::agent("readable")
            ])
        );
    }

    #[test]
    fn lossy_transcript_decode_keeps_valid_records_and_readable_truncated_v3_body() {
        let valid_v2 = encode_transcript_event_for_format(
            &TranscriptEvent::tool_output(None, Some("legacy".to_owned()), "decoded legacy"),
            TaskTranscriptFormat::LegacyV2,
        )
        .unwrap();
        let valid_v3 =
            encode_transcript_event(&TranscriptEvent::agent("decoded readable")).unwrap();
        let source =
            format!("{valid_v2}<!-- forgra:transcript-v2 not-hex -->\nhex fragment\n{valid_v3}");
        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert!(decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![
                TranscriptEvent::tool_output(None, Some("legacy".to_owned()), "decoded legacy"),
                TranscriptEvent::agent("decoded readable")
            ]
        );

        let truncated =
            "<!-- forgra:transcript-v3 {\"type\":\"agent\",\"body_bytes\":20} -->\nreadable tail";
        let decoded = decode_transcript_events_lossy(truncated).unwrap();
        assert!(decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![TranscriptEvent::agent("readable tail")]
        );
    }

    #[test]
    fn lossy_transcript_decode_resynchronizes_to_v2_or_v3_after_overdeclared_v3_body() {
        for format in [
            TaskTranscriptFormat::LegacyV2,
            TaskTranscriptFormat::ReadableV3,
        ] {
            let valid = TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("cargo test".to_owned()),
                "valid tool output",
            );
            let source = format!(
                "<!-- forgra:transcript-v3 {{\"type\":\"agent\",\"body_bytes\":10000}} -->\nmalformed readable body\n{}",
                encode_transcript_event_for_format(&valid, format).unwrap()
            );

            let decoded = decode_transcript_events_lossy(&source).unwrap();

            assert!(decoded.had_omissions);
            assert_eq!(
                decoded.events,
                vec![TranscriptEvent::agent("malformed readable body\n"), valid]
            );
            assert!(decoded.events.iter().all(|event| {
                !event.body().contains(TRANSCRIPT_V2_MARKER_PREFIX)
                    && !event.body().contains(TRANSCRIPT_V3_MARKER_PREFIX)
            }));
        }
    }

    #[test]
    fn lossy_transcript_decode_coalesces_ambiguous_plain_v2_blocks() {
        fn legacy_plain_transcript_event(event: &TranscriptEvent) -> String {
            let metadata = serde_json::to_vec(&event.metadata()).unwrap();
            let mut encoded = format!(
                "{}{} -->\n{}",
                TRANSCRIPT_V2_MARKER_PREFIX,
                hex_encode(&metadata),
                event.body()
            );
            if !encoded.ends_with('\n') {
                encoded.push('\n');
            }
            encoded.push_str(TRANSCRIPT_END_MARKER);
            encoded.push('\n');
            encoded
        }

        let source = [
            legacy_plain_transcript_event(&TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 1\n",
            )),
            legacy_plain_transcript_event(&TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 2",
            )),
        ]
        .join("");

        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert!(!decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 1line 2",
            )]
        );
    }

    #[test]
    fn lossy_transcript_decode_coalesces_lossless_v2_newline_boundaries() {
        let source = [
            encode_transcript_event_for_format(
                &TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "line 1\n",
                ),
                TaskTranscriptFormat::LegacyV2,
            )
            .unwrap(),
            encode_transcript_event_for_format(
                &TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "line 2",
                ),
                TaskTranscriptFormat::LegacyV2,
            )
            .unwrap(),
        ]
        .join("");

        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert_eq!(
            decoded.events,
            vec![TranscriptEvent::tool_output(
                Some("process/outputDelta".to_owned()),
                Some("process".to_owned()),
                "line 1\nline 2",
            )]
        );
    }

    #[test]
    fn lossy_transcript_decode_coalesces_present_recovered_v3_text() {
        let source = format!(
            "{}<!-- forgra:transcript-v3 {{\"type\":\"agent\",\"body_bytes\":10000}} -->\nrecovered {}",
            encode_transcript_event(&TranscriptEvent::agent("before ")).unwrap(),
            encode_transcript_event(&TranscriptEvent::agent("after")).unwrap(),
        );

        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert!(decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![TranscriptEvent::agent("before recovered after")]
        );
        assert_eq!(decoded.event_offsets, [0]);
    }

    #[test]
    fn lossy_v3_recovery_keeps_tool_identity_and_metadata() {
        for event in [
            TranscriptEvent::tool_call(
                "tool/request",
                Some("shell".into()),
                json!({"command": "cargo test"}),
                "partial",
            ),
            TranscriptEvent::tool_output(
                Some("tool/result".into()),
                Some("shell".into()),
                "partial",
            ),
        ] {
            let event = event
                .with_item_id(Some("item-1".into()))
                .with_command(Some("cargo test".into()))
                .with_status(Some("running".into()));
            let mut complete = event.clone();
            complete.push_body(" missing");
            let before = encode_transcript_event(&TranscriptEvent::agent("answer")).unwrap();
            let encoded = encode_transcript_event(&complete).unwrap();
            let source = format!("{before}{}", encoded.strip_suffix(" missing\n").unwrap());

            assert!(decode_transcript_events(&source).is_err());
            let decoded = decode_transcript_events_lossy(&source).unwrap();
            assert!(decoded.had_omissions);
            assert_eq!(decoded.events, [TranscriptEvent::agent("answer"), event]);
            assert_eq!(decoded.event_offsets, [0, before.len()]);
        }
    }

    #[test]
    fn lossy_v3_recovery_caps_bytes_at_complete_characters_and_preserves_gaps() {
        let before = encode_transcript_event(&TranscriptEvent::agent("before ")).unwrap();
        let after = encode_transcript_event(&TranscriptEvent::agent("after")).unwrap();
        for (len, body) in [(2, "okEXTRA"), (3, "ok🦀")] {
            let damaged = format!(
                "{before}{TRANSCRIPT_V3_MARKER_PREFIX}{{\"type\":\"agent\",\"body_bytes\":{len}}} -->\n{body}"
            );
            let at_eof = decode_transcript_events_lossy(&damaged).unwrap();
            assert!(at_eof.had_omissions);
            assert_eq!(at_eof.events, [TranscriptEvent::agent("before ok")]);

            let source = format!("{damaged}{after}");
            assert!(decode_transcript_events(&source).is_err());
            let decoded = decode_transcript_events_lossy(&source).unwrap();
            assert!(decoded.had_omissions);
            assert_eq!(
                decoded.events,
                [
                    TranscriptEvent::agent("before ok"),
                    TranscriptEvent::agent("after"),
                ]
            );
            assert_eq!(decoded.event_offsets, [0, damaged.len()]);
        }
    }

    #[test]
    fn lossy_v3_recovery_omits_encoded_and_unreadable_bodies_before_legacy_records() {
        let before = encode_transcript_event(&TranscriptEvent::agent("before")).unwrap();
        let after = encode_transcript_event_v2(&TranscriptEvent::agent("after")).unwrap();
        for record in [
            "{\"type\":\"agent\",\"body_bytes\":6,\"body_encoding\":\"hex\"} -->\n616263\n",
            "{\"type\":\"agent\",\"body_bytes\":1} -->\n🦀",
            "{\"type\":\"agent\"} -->\nno length",
        ] {
            let damaged = format!("{before}{TRANSCRIPT_V3_MARKER_PREFIX}{record}");
            let source = format!("{damaged}{after}");
            assert!(decode_transcript_events(&source).is_err());
            let decoded = decode_transcript_events_lossy(&source).unwrap();
            assert!(decoded.had_omissions);
            assert_eq!(
                decoded.events,
                [
                    TranscriptEvent::agent("before"),
                    TranscriptEvent::agent("after"),
                ]
            );
            assert_eq!(decoded.event_offsets, [0, damaged.len()]);
        }
    }

    #[test]
    fn lossy_transcript_decode_does_not_coalesce_across_bodyless_omission() {
        let source = format!(
            "{}<!-- forgra:transcript-v2 not-hex -->{}",
            encode_transcript_event(&TranscriptEvent::agent("before")).unwrap(),
            encode_transcript_event(&TranscriptEvent::agent("after")).unwrap(),
        );

        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert!(decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![
                TranscriptEvent::agent("before"),
                TranscriptEvent::agent("after")
            ]
        );
    }

    #[test]
    fn lossy_v3_recovery_surfaces_nested_bodyless_omission_as_barrier() {
        let source = format!(
            "{}<!-- forgra:transcript-v3 {{\"type\":\"agent\",\"body_bytes\":10000}} -->\nrecovered <!-- forgra:transcript-v2 not-hex -->{}",
            encode_transcript_event(&TranscriptEvent::agent("before ")).unwrap(),
            encode_transcript_event(&TranscriptEvent::agent("after")).unwrap(),
        );

        let decoded = decode_transcript_events_lossy(&source).unwrap();

        assert!(decoded.had_omissions);
        assert_eq!(
            decoded.events,
            vec![
                TranscriptEvent::agent("before recovered "),
                TranscriptEvent::agent("after")
            ]
        );
        assert!(
            decoded
                .events
                .iter()
                .all(|event| !event.body().contains(TRANSCRIPT_V2_MARKER_PREFIX))
        );
    }

    #[test]
    fn transcript_without_v2_markers_uses_legacy_visibility() {
        let legacy = format!(
            "{}out{}{}err{}",
            TRANSCRIPT_STDOUT_MARKER,
            TRANSCRIPT_END_MARKER,
            TRANSCRIPT_STDERR_MARKER,
            TRANSCRIPT_END_MARKER
        );

        assert_eq!(decode_transcript_events(&legacy).unwrap(), None);
        assert_eq!(visible_transcript_text(&legacy), "outerr");
    }

    #[test]
    fn transcript_streams_share_protocol_and_structured_output_filtering() {
        let output = json!({
            "changed_files": [],
            "validation_summary": "ok"
        });
        let output_text = serde_json::to_string(&output).unwrap();
        let json_rpc = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {
                "turn": {
                    "items": [{
                        "type": "agentMessage",
                        "text": output_text
                    }]
                }
            }
        }))
        .unwrap();
        let embedded_output = serde_json::to_string(&json!({ "nested": output })).unwrap();
        let stream = format!(
            "Codex app-server initialized: codex-test\n\
             {{\"type\":\"agent_message\",\"text\":{}}}\n\
             {json_rpc}\n\
             {output_text}\n\
             {embedded_output}\n\
             {{\"unrelated\":true}}\n\
             human warning\n",
            serde_json::to_string(&serde_json::to_string(&output).unwrap()).unwrap()
        );

        for filtered in [
            transcript_stdout_for_harness_response(&stream, Some(&output), None),
            transcript_stderr_for_harness_response(&stream, Some(&output)),
        ] {
            assert!(filtered.contains("Codex app-server initialized"));
            assert!(filtered.contains("human warning"));
            assert!(filtered.contains("{\"unrelated\":true}"));
            assert!(!filtered.contains("\"type\":\"agent_message\""));
            assert!(!filtered.contains("\"jsonrpc\":\"2.0\""));
            assert!(!filtered.contains("\"validation_summary\":\"ok\""));
        }

        assert_eq!(
            transcript_stdout_for_harness_response(&output_text, Some(&output), None),
            ""
        );
        assert_eq!(
            transcript_stderr_for_harness_response(&output_text, Some(&output)),
            ""
        );
    }

    #[test]
    fn transcript_stdout_appends_markdown_after_protocol_filtering() {
        let stdout = "{\"type\":\"turn.started\"}\nrunning command\nupdated src/main.rs\n";
        let filtered =
            transcript_stdout_for_harness_response(stdout, None, Some("final markdown response"));

        assert_eq!(
            filtered,
            "running command\nupdated src/main.rs\nfinal markdown response"
        );
    }

    #[test]
    fn transcript_stdout_uses_markdown_response_when_stdout_absent() {
        let filtered = transcript_stdout_for_harness_response("", None, Some("final response"));

        assert_eq!(filtered, "final response");
    }

    #[test]
    fn transcript_stdout_does_not_duplicate_markdown_response() {
        let stdout = "running command\nfinal markdown response\n";
        let filtered =
            transcript_stdout_for_harness_response(stdout, None, Some("final markdown response"));

        assert_eq!(filtered, stdout);
    }

    #[test]
    fn stream_overlap_matches_utf8_suffixes_and_prefixes() {
        let samples = [
            "", "a", "aaa", "abab", "baba", "ababa", "é", "é🦀", "🦀a", "a🦀a", "\n",
        ];
        for left in samples {
            for right in samples {
                let expected = (0..=right.len())
                    .rev()
                    .find(|&len| {
                        right
                            .get(..len)
                            .is_some_and(|prefix| left.ends_with(prefix))
                    })
                    .unwrap();
                assert_eq!(
                    longest_suffix_prefix_overlap(left, right),
                    expected,
                    "{left:?} {right:?}"
                );
            }
        }
    }

    #[test]
    fn transcript_stream_capture_matches_repetitive_output_at_the_tail_limit() {
        let mut capture = TranscriptStreamCapture::default();
        let kind = TranscriptStreamKind::Stdout;
        let repeated = "a".repeat(HARNESS_OUTPUT_TAIL_CAP - 1);
        capture.push(kind, "x");
        capture.push(kind, &repeated);
        assert_eq!(capture.unstreamed_text(kind, &format!("{repeated}b")), "b");
        assert_eq!(capture.unstreamed_text(kind, "aaa\n"), "");
        assert_eq!(
            capture.unstreamed_text(kind, &format!("x{repeated}done")),
            "done"
        );
    }

    #[test]
    fn transcript_stream_capture_keeps_bounded_per_stream_tail() {
        let mut capture = TranscriptStreamCapture::default();
        capture.push(
            TranscriptStreamKind::Stdout,
            &"stdout-leading".repeat(HARNESS_OUTPUT_TAIL_CAP / 14 + 100),
        );
        capture.push(TranscriptStreamKind::Stdout, "stdout-tail");
        capture.push(
            TranscriptStreamKind::Stderr,
            &"stderr-leading".repeat(HARNESS_OUTPUT_TAIL_CAP / 14 + 100),
        );
        capture.push(TranscriptStreamKind::Stderr, "stderr-tail");

        assert!(capture.stream(TranscriptStreamKind::Stdout).len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(capture.stream(TranscriptStreamKind::Stderr).len() <= HARNESS_OUTPUT_TAIL_CAP);
        assert!(
            capture
                .stream(TranscriptStreamKind::Stdout)
                .ends_with("stdout-tail")
        );
        assert!(
            capture
                .stream(TranscriptStreamKind::Stderr)
                .ends_with("stderr-tail")
        );
    }
}
