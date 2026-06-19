use super::*;

pub(in crate::tui) const TRANSCRIPT_RECORD_OMISSION_WARNING: &str =
    "Forgra omitted malformed or incomplete semantic transcript content.";

pub(in crate::tui) struct SemanticTranscriptSource {
    pub(in crate::tui) events: Vec<crate::artifacts::TranscriptEvent>,
    pub(in crate::tui) warning: Option<String>,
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
    let metadata = fs::metadata(path).map_err(|error| format!("Could not read file: {error}"))?;
    let total_size = metadata.len();
    let mut file = fs::File::open(path).map_err(|error| format!("Could not read file: {error}"))?;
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
    let content = semantic_transcript_content(&bytes, &header_probe, truncated, partial_v2_tail)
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
) -> Option<SemanticTranscriptSource> {
    let source = std::str::from_utf8(bytes).ok()?;
    let header = std::str::from_utf8(header_probe).unwrap_or_default();
    let source_has_semantic = crate::artifacts::transcript_source_has_semantic_markers(source);
    let header_has_semantic = crate::artifacts::transcript_source_has_semantic_markers(header);
    let partial_v2_tail = truncated && (partial_v2_tail_hint || looks_like_partial_v2_tail(source));
    if !source_has_semantic && !header_has_semantic && !partial_v2_tail {
        return None;
    }

    let mut decoded = crate::artifacts::decode_transcript_events_lossy(source).unwrap_or(
        crate::artifacts::LossyDecodedTranscript {
            events: Vec::new(),
            had_omissions: false,
        },
    );
    let header_has_v3 = header.contains(crate::artifacts::TRANSCRIPT_V3_MARKER_PREFIX);
    if truncated && header_has_v3 {
        let prefix_end = first_semantic_marker(source).unwrap_or(source.len());
        if let Some(prefix) = source.get(..prefix_end)
            && !prefix.trim().is_empty()
        {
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
        warning: (decoded.had_omissions || missing_partial_legacy_record)
            .then(|| TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned()),
    })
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
