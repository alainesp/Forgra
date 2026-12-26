use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harness_output::BoundedTextTail;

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

pub(crate) const TRANSCRIPT_V3_MARKER_PREFIX: &str = "<!-- forgra:transcript-v3 ";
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    pub body_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl TranscriptEvent {
    pub(crate) fn redacted(&self) -> Self {
        use crate::log_redaction::{
            is_secret_key_name, redact_command_args, redact_command_text, redact_secrets,
            redact_transcript_text,
        };
        fn scrub(value: &mut Value) {
            match value {
                Value::Object(map) => {
                    for (key, item) in map {
                        if is_secret_key_name(key) {
                            *item = Value::String("[REDACTED]".into());
                        } else {
                            scrub(item);
                        }
                    }
                }
                Value::Array(items) => {
                    for group in items.chunk_by_mut(|a, b| a.is_string() == b.is_string()) {
                        if group[0].is_string() {
                            let args: Vec<_> = group
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect();
                            for (item, arg) in group.iter_mut().zip(redact_command_args(&args)) {
                                *item = Value::String(arg);
                            }
                        } else {
                            group.iter_mut().for_each(scrub);
                        }
                    }
                }
                Value::String(text) => *text = redact_command_text(text),
                _ => {}
            }
        }
        let mut meta = self.metadata();
        for text in [&mut meta.method, &mut meta.item_id, &mut meta.status]
            .into_iter()
            .flatten()
        {
            *text = redact_secrets(text);
        }
        for text in [&mut meta.name, &mut meta.command].into_iter().flatten() {
            *text = redact_command_text(text);
        }
        if let Some(params) = &mut meta.params {
            scrub(params);
        }
        let body = match self {
            Self::ToolCall { body, .. } => redact_command_text(body),
            _ => redact_transcript_text(self.body()),
        };
        meta.into_event(body)
    }

    pub(crate) fn context_compaction() -> Self {
        Self::tool_output(
            Some(TRANSCRIPT_CONTEXT_COMPACTION_METHOD.to_owned()),
            Some(TRANSCRIPT_CONTEXT_COMPACTION_NAME.to_owned()),
            TRANSCRIPT_CONTEXT_COMPACTION_BODY,
        )
    }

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
    pub(crate) fn into_event(self, body: String) -> TranscriptEvent {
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

#[derive(Debug, Clone, Default)]
pub(crate) struct TranscriptStreamCapture {
    auxiliary_agent: String,
    auxiliary_marker: Option<TranscriptEventMetadata>,
    auxiliary_envelope: bool,
    auxiliary_in_fence: bool,
    auxiliary_outputs: Vec<TranscriptEvent>,
    stdout: BoundedTextTail,
    stderr: BoundedTextTail,
    semantic_seen: bool,
    semantic_stream_seen: bool,
}

impl TranscriptStreamCapture {
    pub(crate) fn auxiliary_activity(
        &mut self,
        store: &super::ArtifactStore,
        execution: &super::StepExecutionRecord,
        request: super::TranscriptRequest,
        mut event: TranscriptEvent,
    ) -> Result<()> {
        let marked = crate::codex_semantic::assistant_marker(&event);
        if marked
            && matches!(&event, TranscriptEvent::ToolOutput { name: Some(name), .. } if name == "async")
        {
            // Notifications are independent of the structured response stream.
            return store.append_auxiliary_event(execution, request, &event);
        }
        if matches!(event, TranscriptEvent::Agent { .. }) || marked {
            let marker = marked.then(|| event.metadata());
            if marker != self.auxiliary_marker {
                self.flush_agent(store, execution, request, true)?;
                self.auxiliary_marker = marker;
                self.auxiliary_in_fence = false;
            }
            if self.auxiliary_envelope {
                return Ok(());
            }
            self.auxiliary_agent.push_str(event.body());
            // Warnings and tools can interrupt a line between a secret's key and value.
            if self.auxiliary_agent.ends_with('\n') {
                self.flush_agent(store, execution, request, false)?;
            }
            return Ok(());
        }
        if let TranscriptEvent::ToolCall { method, params, .. } = &event
            && (method.contains("requestUserInput") || params.get("questions").is_some())
        {
            return Ok(());
        }
        if let TranscriptEvent::ToolOutput {
            method: Some(method),
            ..
        } = &event
        {
            if method.ends_with("/outputDelta") {
                // Different commands and warnings can interleave before a line is complete.
                if let Some(index) = self.auxiliary_outputs.iter().position(|pending| {
                    pending.item_id() == event.item_id()
                        && matches!(pending, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == method)
                }) {
                    let mut pending = self.auxiliary_outputs.remove(index);
                    pending.push_body(event.body());
                    event = pending;
                }
                let Some(end) = event.body().rfind('\n') else {
                    self.auxiliary_outputs.push(event);
                    return Ok(());
                };
                if end + 1 < event.body().len() {
                    let tail = event.body_mut().split_off(end + 1);
                    self.auxiliary_outputs
                        .push(event.metadata().into_event(tail));
                }
            } else if method.ends_with("/completed") {
                while let Some(index) = self
                    .auxiliary_outputs
                    .iter()
                    .position(|pending| pending.item_id() == event.item_id())
                {
                    store.append_auxiliary_event(
                        execution,
                        request,
                        &self.auxiliary_outputs.remove(index),
                    )?;
                }
            }
        }
        store.append_auxiliary_event(execution, request, &event)
    }

    pub(crate) fn flush_auxiliary(
        &mut self,
        store: &super::ArtifactStore,
        execution: &super::StepExecutionRecord,
        request: super::TranscriptRequest,
    ) -> Result<()> {
        for output in self.auxiliary_outputs.drain(..) {
            store.append_auxiliary_event(execution, request, &output)?;
        }
        self.flush_agent(store, execution, request, true)
    }

    fn flush_agent(
        &mut self,
        store: &super::ArtifactStore,
        execution: &super::StepExecutionRecord,
        request: super::TranscriptRequest,
        finished: bool,
    ) -> Result<()> {
        let opening_fence = |prefix: &str| {
            let prefix = prefix.trim_end();
            let before = prefix
                .strip_suffix("```json")
                .or_else(|| prefix.strip_suffix("```"))?;
            let inside = self.auxiliary_in_fence ^ (before.matches("```").count() % 2 == 1);
            (!inside).then_some(before.len())
        };
        let text = &self.auxiliary_agent;
        for (start, _) in text.match_indices('{') {
            let rest = text[start + 1..].trim_start();
            if !finished && rest.is_empty() {
                return Ok(());
            }
            // The first key can be unexpected or only partially delivered.
            // Keep ordinary braces in examples such as {name} or fn main() {}.
            let empty_object = (rest.is_empty() || rest.starts_with('}'))
                && text[..start]
                    .rsplit('\n')
                    .next()
                    .is_none_or(|line| line.trim().is_empty());
            if rest.starts_with('"') || empty_object {
                let start = opening_fence(&text[..start]).unwrap_or(start);
                self.auxiliary_agent.truncate(start);
                self.auxiliary_envelope = true;
                break;
            }
        }
        if !finished && !self.auxiliary_envelope && opening_fence(&self.auxiliary_agent).is_some() {
            return Ok(());
        }
        let body = std::mem::take(&mut self.auxiliary_agent);
        self.auxiliary_in_fence ^= body.matches("```").count() % 2 == 1;
        if !body.trim().is_empty() {
            let event = match &self.auxiliary_marker {
                Some(marker) => marker.clone().into_event(body),
                None => TranscriptEvent::agent(body),
            };
            store.append_auxiliary_event(execution, request, &event)?;
        }
        Ok(())
    }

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
        if let Ok((_, body)) = decode_v3_body_range(probe, marker.start) {
            if body.end >= probe.len() {
                return Some(body);
            }
            position = body.end;
        }
    }
    None
}

pub fn encode_transcript_event(event: &TranscriptEvent) -> Result<String> {
    let mut metadata = event.metadata();
    for field in [
        &mut metadata.command,
        &mut metadata.name,
        &mut metadata.status,
        &mut metadata.method,
        &mut metadata.item_id,
    ]
    .into_iter()
    .flatten()
    {
        if let std::borrow::Cow::Owned(safe) = crate::log_redaction::scrub_images(field) {
            *field = safe;
        }
    }
    if let Some(params) = &mut metadata.params {
        crate::log_redaction::scrub_payload(params, false);
    }
    let body = crate::log_redaction::scrub_images(event.body());
    metadata.body_bytes = Some(body.len());
    let metadata = serde_json::to_string(&metadata)?.replace("--", "\\u002d\\u002d");
    let mut encoded = format!("{TRANSCRIPT_V3_MARKER_PREFIX}{metadata} -->\n");
    encoded.push_str(&body);
    if !body.is_empty() && !body.ends_with('\n') {
        encoded.push('\n');
    }
    Ok(encoded)
}

pub fn decode_transcript_events(source: &str) -> Result<Option<Vec<TranscriptEvent>>> {
    let mut decoded = LossyDecodedTranscript::default();
    let mut position = 0;
    while let Some(marker) = next_semantic_transcript_marker(source, position) {
        let block = marker.decode_block(source)?;
        position = block.range.end;
        decoded.append(block.event, marker.start, true);
    }
    Ok((!decoded.events.is_empty()).then_some(decoded.events))
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedTranscriptEventBlock {
    pub(crate) event: TranscriptEvent,
    pub(crate) range: std::ops::Range<usize>,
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
}

impl TranscriptRecordMarker {
    fn decode_block(self, source: &str) -> Result<DecodedTranscriptEventBlock> {
        if !source[self.start..].starts_with(TRANSCRIPT_V3_MARKER_PREFIX) {
            bail!("unsupported transcript format");
        }
        decode_v3_transcript_block(source, self.start)
    }
}

/// Validate the version without allocating recorded output. A declared body
/// may include literal markers, so only search for headers outside its range.
pub(crate) fn validate_transcript_file(
    file: &std::fs::File,
    path: &camino::Utf8Path,
) -> Result<()> {
    scan_transcript_headers(
        std::io::BufReader::new(file),
        path,
        0..file.metadata()?.len(),
        |_, _, _, _| {},
    )
}

pub(crate) fn scan_transcript_headers(
    mut reader: std::io::BufReader<impl std::io::Read + std::io::Seek>,
    path: &camino::Utf8Path,
    bounds: std::ops::Range<u64>,
    mut visit: impl FnMut(u64, std::ops::Range<u64>, TranscriptEventMetadata, &str),
) -> Result<()> {
    use std::io::{BufRead, Seek, SeekFrom};
    let mut offset = reader.seek(SeekFrom::Start(bounds.start))?;
    let mut line = Vec::new();
    loop {
        if offset >= bounds.end {
            return Ok(());
        }
        line.clear();
        let len =
            std::io::Read::take(&mut reader, bounds.end - offset).read_until(b'\n', &mut line)?;
        if len == 0 {
            return Ok(());
        }
        let start = offset;
        offset += len as u64;
        let text = String::from_utf8_lossy(&line);
        let mut position = 0;
        while let Some(marker) = next_semantic_transcript_marker(&text, position) {
            let header = &text[marker.start..];
            if !header.starts_with(TRANSCRIPT_V3_MARKER_PREFIX)
                && !TRANSCRIPT_V3_MARKER_PREFIX.starts_with(header)
            {
                return Err(super::UnsupportedRecord(format!(
                    "{path}: unsupported transcript format"
                ))
                .into());
            }
            if let Ok((metadata, range)) = decode_v3_body_range(header, 0) {
                let end = offset
                    .checked_add(range.len() as u64)
                    .context("transcript body offset overflow")?;
                // Search inside a body only when its declared end is invalid.
                reader.seek_relative(i64::try_from(end.min(bounds.end) - offset)?)?;
                let mut actual = end;
                if end > bounds.end
                    || (end < bounds.end
                        && !matches!(reader.fill_buf()?.first(), Some(b'\n' | b'<')))
                {
                    actual = offset;
                    let mut fragment = vec![0; 65536];
                    while actual < bounds.end {
                        reader.seek(SeekFrom::Start(actual))?;
                        let n = (bounds.end - actual).min(fragment.len() as u64) as usize;
                        std::io::Read::read_exact(&mut reader, &mut fragment[..n])?;
                        let prefix = b"<!-- forgra:transcript-";
                        if let Some(at) = fragment[..n]
                            .windows(prefix.len())
                            .position(|w| w == prefix)
                        {
                            actual += at as u64;
                            break;
                        }
                        actual += n as u64;
                        if actual < bounds.end {
                            actual -= prefix.len() as u64;
                        }
                    }
                    let n = (actual - offset).min(4) as usize;
                    reader.seek(SeekFrom::Start(actual - n as u64))?;
                    std::io::Read::read_exact(&mut reader, &mut fragment[..n])?;
                    if let Some(i) = fragment[..n].iter().rposition(|b| b & 0xc0 != 0x80)
                        && std::str::from_utf8(&fragment[i..n]).is_err()
                    {
                        actual -= (n - i) as u64;
                    }
                    reader.seek(SeekFrom::Start(actual))?;
                }
                visit(
                    start + marker.start as u64,
                    offset..actual,
                    metadata,
                    header,
                );
                offset = actual;
                break;
            }
            position = marker.start + 1;
        }
    }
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
                if source[marker.start..].starts_with(TRANSCRIPT_V3_MARKER_PREFIX)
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
    source
        .get(position..)?
        .find("<!-- forgra:transcript-v")
        .map(|offset| TranscriptRecordMarker {
            start: position + offset,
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
    })
}

fn decode_v3_body_range(
    source: &str,
    marker_start: usize,
) -> Result<(TranscriptEventMetadata, std::ops::Range<usize>)> {
    let header = source[marker_start..]
        .strip_prefix(TRANSCRIPT_V3_MARKER_PREFIX)
        .context("incomplete transcript-v3 marker")?;
    let metadata_start = marker_start + TRANSCRIPT_V3_MARKER_PREFIX.len();
    let marker_end = header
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
            // ACP tool records are snapshots, never stream fragments. Keep
            // their offsets so replay and full export can use each record.
            && !matches!(&event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == "acp/tool")
            && previous.coalesces_with(&event)
        {
            previous.push_body(event.body());
        } else {
            self.events.push(event);
            self.event_offsets.push(start);
        }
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
    if let Some(decoded) = decode_transcript_events_lossy(source) {
        for event in decoded.events {
            let stream = match &event {
                TranscriptEvent::ToolOutput {
                    method: Some(method),
                    ..
                } if method == "harness/stderr" => TranscriptStreamKind::Stderr,
                _ => TranscriptStreamKind::Stdout,
            };
            visit(Some(stream), event.body());
        }
    }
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
    fn auxiliary_transcript_redacts_nested_credentials_and_command_lines() {
        let event = TranscriptEvent::tool_call(
            "fetch",
            None,
            json!({
                "headers": [{"Authorization": "private-header", "Accept": "text/plain"}],
                "apiKey": "private-key",
                "accessToken": "private-token",
                "tokenCount": 10,
                "args": ["--apiKey", "private-arg", "--verbose"]
            }),
            "fetch",
        );
        let saved = encode_transcript_event(&event.redacted()).unwrap();
        assert!(!saved.contains("private"));
        let events = decode_transcript_events(&saved).unwrap().unwrap();
        let params = events[0].metadata().params.unwrap();
        assert_eq!(params["headers"][0]["Authorization"], "[REDACTED]");
        assert_eq!(params["headers"][0]["Accept"], "text/plain");
        assert_eq!(params["tokenCount"], 10);
        assert_eq!(params["args"][2], "--verbose");

        let lines = "run --password private-value\nsafe output\n";
        for event in [
            TranscriptEvent::agent(lines),
            TranscriptEvent::tool_output(None, None, lines),
        ] {
            assert_eq!(
                event.redacted().body(),
                "run --password [REDACTED]\nsafe output\n"
            );
        }
    }

    #[test]
    fn auxiliary_transcript_omits_unexpected_and_interrupted_response_objects() {
        use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata, TranscriptRequest};
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let mut task = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
        task.record_step_execution_start("plan", 1, time::OffsetDateTime::UNIX_EPOCH);
        let store = ArtifactStore::create(&root, &task).unwrap();
        let execution = &task.step_executions[0];
        for (request, response) in [
            (
                TranscriptRequest::Explain {
                    number: 1,
                    request_id: uuid::Uuid::new_v4(),
                },
                "{\"unexpected\":1,\"overview\":\"raw\"}\n",
            ),
            (TranscriptRequest::classification(1), "```json\n{\n  \"diff"),
        ] {
            let mut capture = TranscriptStreamCapture::default();
            for body in ["Checking {name}. ", response] {
                capture
                    .auxiliary_activity(&store, execution, request, TranscriptEvent::agent(body))
                    .unwrap();
            }
            capture.flush_auxiliary(&store, execution, request).unwrap();
            let path = store
                .root()
                .join(&execution.execution_dir)
                .join(request.filename());
            let saved = std::fs::read_to_string(path).unwrap();
            assert_eq!(visible_transcript_text(&saved).trim(), "Checking {name}.");
        }
    }

    #[test]
    fn auxiliary_transcript_keeps_codex_message_markers_across_envelope() {
        use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata, TranscriptRequest};
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let mut task = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
        task.record_step_execution_start("plan", 1, time::OffsetDateTime::UNIX_EPOCH);
        let store = ArtifactStore::create(&root, &task).unwrap();
        let execution = &task.step_executions[0];
        let request = TranscriptRequest::Classification {
            invocation: 1,
            filename: crate::artifacts::ClassificationFilename::LegacyTranscript,
        };
        let path = store
            .root()
            .join(&execution.execution_dir)
            .join(request.filename());
        let mut capture = TranscriptStreamCapture::default();
        let mut send = |event| {
            capture
                .auxiliary_activity(&store, execution, request, event)
                .unwrap()
        };
        let marker = |id: &str, revision: &str, body: &str, notice: bool| {
            TranscriptEvent::tool_output(
                Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                notice.then(|| "async".into()),
                body,
            )
            .with_item_id(Some(id.into()))
            .with_status(Some(revision.into()))
        };
        send(marker("a", "0", "First", false));
        send(marker("b", "0", "Second", false));
        send(marker("b", "1", "Revised", false));
        send(marker("result", "0", "{\"raw\":true}\n", false));
        send(marker("eta", "0", "ETA", true));
        send(marker("eta", "1", "Updated", true));
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(!saved.contains("raw"));
        let events = decode_transcript_events(&saved).unwrap().unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(events[0], marker("a", "0", "First", false));
        assert_eq!(events[2], marker("b", "1", "Revised", false));
        assert_eq!(events[4], marker("eta", "1", "Updated", true));
    }

    #[test]
    fn auxiliary_transcript_redacts_split_output_and_arguments_and_keeps_commentary() {
        use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata, TranscriptRequest};
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let mut task = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
        task.record_step_execution_start("plan", 1, time::OffsetDateTime::UNIX_EPOCH);
        let store = ArtifactStore::create(&root, &task).unwrap();
        let execution = &task.step_executions[0];
        let request = TranscriptRequest::Classification {
            invocation: 1,
            filename: crate::artifacts::ClassificationFilename::LegacyTranscript,
        };
        let path = store
            .root()
            .join(&execution.execution_dir)
            .join(request.filename());
        let mut capture = TranscriptStreamCapture::default();
        let mut send = |event| {
            capture
                .auxiliary_activity(&store, execution, request, event)
                .unwrap()
        };
        let delta = |id: &str, text: &str| {
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".into()),
                None,
                text,
            )
            .with_item_id(Some(id.into()))
        };
        send(
            TranscriptEvent::tool_call(
                "requestApproval",
                None,
                json!({"item":{"command":["run","--password","private argument","--verbose"]}}),
                "",
            )
            .with_command(Some("run --password 'private argument' --verbose".into())),
        );
        send(delta("a", "visible line\npass"));
        send(delta("b", "API_KEY="));
        send(delta("a", "word=private"));
        let live = std::fs::read_to_string(&path).unwrap();
        assert!(live.contains("visible line") && live.contains("verbose"));
        assert!(!live.contains("private"));
        send(delta("a", "value_end\n"));
        send(delta("b", "private_tail"));
        send(TranscriptEvent::agent("Checking password="));
        send(TranscriptEvent::tool_output(None, None, "warning\n"));
        send(TranscriptEvent::agent("private-agent\n"));
        send(TranscriptEvent::agent("run --pass"));
        send(TranscriptEvent::tool_call("inspect", None, json!({}), ""));
        send(TranscriptEvent::agent("word private-command\n"));
        let live = std::fs::read_to_string(&path).unwrap();
        assert!(live.contains("Checking password=[REDACTED]"));
        assert!(live.contains("run --password [REDACTED]"));
        assert!(!live.contains("private"));
        send(TranscriptEvent::agent(
            "Use {name} in this example:\n```rust\nfn main() {",
        ));
        send(TranscriptEvent::agent("}\n```\n"));
        send(TranscriptEvent::agent("Still working.\n```json\n{\n"));
        send(TranscriptEvent::agent("\"rea"));
        send(TranscriptEvent::tool_output(
            Some("warning".into()),
            None,
            "notice",
        ));
        send(TranscriptEvent::agent("son\":\"raw"));
        send(TranscriptEvent::tool_output(
            Some("warning".into()),
            None,
            "notice",
        ));
        send(TranscriptEvent::agent(" envelope\"}\n```"));
        capture.flush_auxiliary(&store, execution, request).unwrap();
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(!saved.contains("private") && !saved.contains("value_end"));
        assert!(
            !saved.contains("raw") && !saved.contains("envelope") && !saved.contains("```json")
        );
        let events = decode_transcript_events(&saved).unwrap().unwrap();
        let text: String = events.iter().map(TranscriptEvent::body).collect();
        assert!(text.contains("password=[REDACTED]") && text.contains("API_KEY=[REDACTED]"));
        assert!(text.contains("Use {name} in this example:\n```rust\nfn main() {}\n```\n"));
        assert!(text.contains("Still working."));
        assert_eq!(text.matches("notice").count(), 2);
    }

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
        let after = encode_transcript_event(&TranscriptEvent::agent("after")).unwrap();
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
                .all(|event| !event.body().contains("<!-- forgra:transcript-v2 "))
        );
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
