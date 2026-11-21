use super::*;

pub(in crate::tui) const TRANSCRIPT_RECORD_OMISSION_WARNING: &str =
    "Forgra omitted malformed or incomplete semantic transcript content.";

pub(in crate::tui) struct SemanticTranscriptSource {
    pub(in crate::tui) events: Vec<crate::artifacts::TranscriptEvent>,
    pub(in crate::tui) warning: Option<String>,
    pub(in crate::tui::tasks) event_offsets: Vec<usize>,
}

pub(in crate::tui) enum TranscriptAwareContent {
    Semantic(SemanticTranscriptSource),
    Plain(Vec<u8>),
}

pub(in crate::tui) struct TranscriptAwareRead {
    pub(in crate::tui) content: TranscriptAwareContent,
    pub(in crate::tui) total_size: u64,
    pub(in crate::tui) read_size: u64,
    pub(in crate::tui) truncated: bool,
    pub(in crate::tui) header_probe: Vec<u8>,
}

pub(in crate::tui) fn read_transcript_aware_tail(
    path: &Utf8Path,
    size_limit: u64,
    header_probe_limit: u64,
) -> Result<TranscriptAwareRead, String> {
    let mut file = fs::File::open(path).map_err(|error| format!("Could not read file: {error}"))?;
    let total_size = file
        .metadata()
        .map_err(|error| format!("Could not read file: {error}"))?
        .len();
    if total_size <= size_limit {
        let mut bytes = Vec::with_capacity(total_size as usize);
        let mut limited = std::io::Read::take(file, total_size);
        std::io::Read::read_to_end(&mut limited, &mut bytes)
            .map_err(|error| format!("Could not read file: {error}"))?;
        let read_size = bytes.len() as u64;
        return Ok(transcript_aware_read(
            bytes,
            Vec::new(),
            total_size,
            read_size,
            false,
            false,
        ));
    }

    let tail_start = total_size.saturating_sub(size_limit);
    let mut header_probe = Vec::with_capacity(header_probe_limit.min(total_size) as usize);
    {
        let mut limited = std::io::Read::take(&mut file, header_probe_limit.min(total_size));
        std::io::Read::read_to_end(&mut limited, &mut header_probe)
            .map_err(|error| format!("Could not read file: {error}"))?;
    }
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(tail_start))
        .map_err(|error| format!("Could not read file: {error}"))?;
    let mut bytes = Vec::with_capacity(size_limit as usize);
    let mut limited = std::io::Read::take(file, size_limit);
    std::io::Read::read_to_end(&mut limited, &mut bytes)
        .map_err(|error| format!("Could not read file: {error}"))?;
    let read_size = bytes.len() as u64;
    let partial_v2_tail = std::str::from_utf8(&bytes).is_ok_and(looks_like_partial_v2_tail);
    if tail_start > 0
        && let Some(first_newline) = bytes.iter().position(|byte| *byte == b'\n')
    {
        bytes.drain(..=first_newline);
    }
    Ok(transcript_aware_read(
        bytes,
        header_probe,
        total_size,
        read_size,
        true,
        partial_v2_tail,
    ))
}

pub(in crate::tui) fn read_copyable_transcript_aware(
    path: &Utf8Path,
    size_limit: u64,
) -> Result<TranscriptAwareRead, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("Could not read file: {error}"))?;
    if metadata.len() > size_limit {
        return Err(format!(
            "selected artifact file is too large to copy ({}, limit {})",
            format_byte_size(metadata.len()),
            format_byte_size(size_limit)
        ));
    }
    let bytes = fs::read(path).map_err(|error| format!("Could not read file: {error}"))?;
    if bytes.len() as u64 > size_limit {
        return Err(format!(
            "selected artifact file is too large to copy ({}, limit {})",
            format_byte_size(bytes.len() as u64),
            format_byte_size(size_limit)
        ));
    }
    let read_size = bytes.len() as u64;
    Ok(transcript_aware_read(
        bytes,
        Vec::new(),
        metadata.len(),
        read_size,
        false,
        false,
    ))
}

fn transcript_aware_read(
    bytes: Vec<u8>,
    header_probe: Vec<u8>,
    total_size: u64,
    read_size: u64,
    truncated: bool,
    partial_v2_tail: bool,
) -> TranscriptAwareRead {
    let source_offset = if truncated {
        total_size.saturating_sub(bytes.len() as u64)
    } else {
        0
    };
    let content = semantic_transcript_content(
        &bytes,
        &header_probe,
        truncated,
        partial_v2_tail,
        source_offset as usize,
    )
    .map_or_else(
        || TranscriptAwareContent::Plain(bytes),
        TranscriptAwareContent::Semantic,
    );
    TranscriptAwareRead {
        content,
        total_size,
        read_size,
        truncated,
        header_probe,
    }
}

fn semantic_transcript_content(
    bytes: &[u8],
    header_probe: &[u8],
    truncated: bool,
    partial_v2_tail_hint: bool,
    source_offset: usize,
) -> Option<SemanticTranscriptSource> {
    let source = std::str::from_utf8(bytes).ok()?;
    let header = std::str::from_utf8(header_probe).unwrap_or_default();
    let source_has_semantic = crate::artifacts::transcript_source_has_semantic_markers(source);
    let header_has_semantic = crate::artifacts::transcript_source_has_semantic_markers(header);
    let partial_v2_tail = truncated && (partial_v2_tail_hint || looks_like_partial_v2_tail(source));
    if !source_has_semantic && !header_has_semantic && !partial_v2_tail {
        return None;
    }

    let (mut decoded, mut event_offsets) = decode_positioned_transcript(source, source_offset);
    let header_has_v3 = header.contains(crate::artifacts::TRANSCRIPT_V3_MARKER_PREFIX);
    if truncated && header_has_v3 {
        let prefix_end = first_semantic_marker(source).unwrap_or(source.len());
        if let Some(prefix) = source.get(..prefix_end)
            && !prefix.trim().is_empty()
        {
            event_offsets.insert(0, source_offset);
            decoded.events.insert(
                0,
                crate::artifacts::TranscriptEvent::agent(prefix.to_owned()),
            );
        }
    }

    let missing_partial_legacy_record = partial_v2_tail
        || truncated && header_has_semantic && !source_has_semantic && !header_has_v3;
    for event in &mut decoded.events {
        let sanitized = sanitize_plain_text(event.body());
        *event.body_mut() = sanitized;
    }
    Some(SemanticTranscriptSource {
        events: decoded.events,
        event_offsets,
        warning: (decoded.had_omissions || missing_partial_legacy_record)
            .then(|| TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned()),
    })
}

// Keep the first source offset when the renderer coalesces adjacent event fragments.
fn decode_positioned_transcript(
    source: &str,
    source_offset: usize,
) -> (crate::artifacts::LossyDecodedTranscript, Vec<usize>) {
    use crate::artifacts::{LossyDecodedTranscript, TranscriptEvent};
    let mut events = Vec::<TranscriptEvent>::new();
    let mut offsets = Vec::new();
    let mut append = |event: TranscriptEvent, start: usize, coalesce: bool| {
        if coalesce
            && let Some(previous) = events.last_mut()
            && previous.coalesces_with(&event)
        {
            previous.push_body(event.body());
        } else {
            events.push(event);
            offsets.push(source_offset.wrapping_add(start));
        }
    };
    let mut had_omissions = false;
    let mut coalesce = true;
    let mut markers = Vec::new();
    for prefix in [
        crate::artifacts::TRANSCRIPT_V2_MARKER_PREFIX,
        crate::artifacts::TRANSCRIPT_V3_MARKER_PREFIX,
    ] {
        markers.extend(
            source
                .match_indices(prefix)
                .map(|(start, _)| (start, prefix.len())),
        );
    }
    markers.sort_unstable();
    let mut markers = markers.into_iter().peekable();
    let mut record_end = 0;
    while let Some((start, _)) = markers.next() {
        if start < record_end {
            continue;
        }
        let next = markers.peek().map_or(source.len(), |(start, _)| *start);
        if let Some(block) = first_transcript_block(&source[start..], next - start) {
            record_end = start + block.range.end;
            append(block.event, start, coalesce);
            coalesce = true;
        } else {
            had_omissions = true;
            // Include the next marker prefix so recovery sees the same boundary as a full read.
            let recovery_end = markers
                .peek()
                .map_or(next, |(_, prefix_len)| next + prefix_len);
            let recovered =
                crate::artifacts::decode_transcript_events_lossy(&source[start..recovery_end])
                    .and_then(|decoded| decoded.events.into_iter().next());
            if let Some(event) = recovered {
                append(event, start, coalesce);
                coalesce = true;
            } else {
                coalesce = false;
            }
        }
    }
    (
        LossyDecodedTranscript {
            events,
            had_omissions,
        },
        offsets,
    )
}

fn first_transcript_block(
    source: &str,
    next_marker: usize,
) -> Option<crate::artifacts::DecodedTranscriptEventBlock> {
    use crate::artifacts::{
        TRANSCRIPT_END_MARKER, TRANSCRIPT_V2_MARKER_PREFIX, TRANSCRIPT_V3_MARKER_PREFIX,
        TranscriptEventMetadata, decode_transcript_event_blocks,
    };

    let decode = |record: &str| {
        decode_transcript_event_blocks(record)
            .ok()??
            .into_iter()
            .next()
    };
    let first = decode(&source[..next_marker]);
    if first.is_some() || next_marker == source.len() {
        return first;
    }

    // A valid record can include literal marker text. Include the full body before
    // asking the artifact decoder to distinguish it from a malformed record.
    let end = if source.starts_with(TRANSCRIPT_V2_MARKER_PREFIX) {
        source.find(TRANSCRIPT_END_MARKER)? + TRANSCRIPT_END_MARKER.len()
    } else {
        let (header, body) = source
            .strip_prefix(TRANSCRIPT_V3_MARKER_PREFIX)?
            .split_once(" -->\n")?;
        let bytes = serde_json::from_str::<TranscriptEventMetadata>(header)
            .ok()?
            .body_bytes?;
        let (payload, rest) = body.split_at_checked(bytes)?;
        source.len() - rest.len()
            + usize::from(!payload.is_empty() && !payload.ends_with('\n') && rest.starts_with('\n'))
    };
    (end > next_marker)
        .then(|| decode(&source[..end]))
        .flatten()
}

fn looks_like_partial_v2_tail(source: &str) -> bool {
    let candidate = source
        .split_once(crate::artifacts::TRANSCRIPT_END_MARKER)
        .map_or(source, |(candidate, _)| candidate);
    let candidate = candidate.trim();
    candidate.len() >= 32 && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn first_semantic_marker(source: &str) -> Option<usize> {
    [
        crate::artifacts::TRANSCRIPT_V2_MARKER_PREFIX,
        crate::artifacts::TRANSCRIPT_V3_MARKER_PREFIX,
    ]
    .into_iter()
    .filter_map(|marker| source.find(marker))
    .min()
}
