use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use crate::artifacts::{
    TRANSCRIPT_V3_MARKER_PREFIX, TranscriptEvent, decode_transcript_events_lossy,
    first_semantic_marker, transcript_probe_body_range, transcript_source_has_semantic_markers,
};

use super::*;

pub(in crate::tui) const TRANSCRIPT_RECORD_OMISSION_WARNING: &str =
    "Forgra omitted malformed or incomplete semantic transcript content.";

pub(in crate::tui) struct SemanticTranscriptSource {
    pub(in crate::tui) events: Vec<TranscriptEvent>,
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
    let tail_start = total_size.saturating_sub(size_limit);
    let mut header_probe = Vec::new();
    let mut preceding = [b'\n'];
    if tail_start > 0 {
        (&mut file)
            .take(header_probe_limit.min(total_size))
            .read_to_end(&mut header_probe)
            .map_err(|error| format!("Could not read file: {error}"))?;
        // Finish a split v3 header, without scanning an unbounded line or the
        // gap between the probe and the tail for more records.
        let last_line = header_probe.rsplit(|&byte| byte == b'\n').next().unwrap();
        if let Some(line) = utf8_prefix(last_line)
            && (line.contains(TRANSCRIPT_V3_MARKER_PREFIX)
                || line
                    .rfind('<')
                    .is_some_and(|start| TRANSCRIPT_V3_MARKER_PREFIX.starts_with(&line[start..])))
        {
            BufReader::new((&mut file).take(SAVED_TASK_REPLAY_SIZE_LIMIT))
                .read_until(b'\n', &mut header_probe)
                .map_err(|error| format!("Could not read file: {error}"))?;
        }
        file.seek(SeekFrom::Start(tail_start - 1))
            .and_then(|_| file.read_exact(&mut preceding))
            .map_err(|error| format!("Could not read file: {error}"))?;
    }

    let mut bytes = Vec::with_capacity(total_size.min(size_limit) as usize);
    file.take(total_size.min(size_limit))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read file: {error}"))?;
    Ok(transcript_aware_read(
        bytes,
        header_probe,
        total_size,
        tail_start,
        preceding[0] != b'\n',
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
    Ok(transcript_aware_read(
        bytes,
        Vec::new(),
        metadata.len(),
        0,
        false,
    ))
}

fn transcript_aware_read(
    mut bytes: Vec<u8>,
    header_probe: Vec<u8>,
    total_size: u64,
    tail_start: u64,
    starts_mid_line: bool,
) -> TranscriptAwareRead {
    // The banner reports bytes read. Fold keys refer to the retained records on disk.
    let read_size = bytes.len() as u64;
    let skip = if starts_mid_line {
        bytes
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(0, |i| i + 1)
    } else {
        0
    };
    // When the tail is a single partial line, check its start before dropping it.
    let header_end = if skip == bytes.len() { 0 } else { skip };
    let header_end = header_probe
        .len()
        .min((tail_start as usize).saturating_add(header_end));
    let header = utf8_prefix(&header_probe[..header_end]).unwrap_or_default();
    let content = semantic_transcript_content(&bytes, header, tail_start as usize, skip)
        .map_or_else(
            || {
                bytes.drain(..skip);
                TranscriptAwareContent::Plain(bytes)
            },
            TranscriptAwareContent::Semantic,
        );
    TranscriptAwareRead {
        content,
        total_size,
        read_size,
        truncated: tail_start != 0,
        header_probe,
    }
}

fn semantic_transcript_content(
    bytes: &[u8],
    header: &str,
    tail_start: usize,
    mut skip: usize,
) -> Option<SemanticTranscriptSource> {
    let range = transcript_probe_body_range(header);
    if (skip == 0 || skip == bytes.len())
        && range
            .as_ref()
            .is_some_and(|body| body.contains(&tail_start))
    {
        // Keep a single long readable line, starting at its first complete character.
        skip = bytes.iter().take_while(|&&b| b & 0xc0 == 0x80).count();
    }
    let source_offset = tail_start.saturating_add(skip);
    let source = utf8_prefix(&bytes[skip..])?;
    let incomplete_character = source.len() != bytes.len() - skip;
    let body_len = range.map_or(0, |body| body.end.saturating_sub(source_offset));
    // A literal marker in the retained part of a v3 body is still body text.
    let (body, records) = source.split_at_checked(body_len).unwrap_or(("", source));
    let decoded = decode_transcript_events_lossy(records);
    let header_has_semantic = transcript_source_has_semantic_markers(header);
    let partial_v2_tail = tail_start != 0
        && body.is_empty()
        && (looks_like_partial_v2_tail(source)
            || skip != 0 && std::str::from_utf8(bytes).is_ok_and(looks_like_partial_v2_tail));
    if decoded.is_none() && !header_has_semantic && (!partial_v2_tail || incomplete_character) {
        return None;
    }

    let mut decoded = decoded.unwrap_or_default();
    decoded.had_omissions |= incomplete_character || partial_v2_tail;
    for offset in &mut decoded.event_offsets {
        *offset = source_offset.wrapping_add(body.len()).wrapping_add(*offset);
    }
    if header_has_semantic && body.is_empty() {
        let prefix = &source[..first_semantic_marker(source).unwrap_or(source.len())];
        decoded.had_omissions |= decoded.events.is_empty() || !prefix.trim().is_empty();
    } else if !body.trim().is_empty() {
        decoded.event_offsets.insert(0, source_offset);
        decoded.events.insert(0, TranscriptEvent::agent(body));
    }

    for event in &mut decoded.events {
        *event.body_mut() = sanitize_plain_text(event.body());
    }
    Some(SemanticTranscriptSource {
        events: decoded.events,
        event_offsets: decoded.event_offsets,
        warning: decoded
            .had_omissions
            .then(|| TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned()),
    })
}

// A writer may have stopped partway through the final code point. Invalid
// bytes elsewhere still take the ordinary file path, including for copy.
fn utf8_prefix(bytes: &[u8]) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(source) => Some(source),
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

fn looks_like_partial_v2_tail(source: &str) -> bool {
    let candidate = source
        .split_once(crate::artifacts::TRANSCRIPT_END_MARKER)
        .map_or(source, |(candidate, _)| candidate);
    let candidate = candidate.trim();
    candidate.len() >= 32 && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use crate::artifacts::{
        TaskTranscriptFormat, encode_transcript_event, encode_transcript_event_for_format,
    };
    use crate::test_support::temp_utf8_dir;

    use super::*;

    fn semantic(read: TranscriptAwareRead) -> SemanticTranscriptSource {
        let TranscriptAwareContent::Semantic(source) = read.content else {
            panic!("expected a semantic transcript");
        };
        source
    }

    #[test]
    fn preview_and_replay_keep_readable_tail_when_probe_splits_a_v3_header() {
        let probe_len = SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT as usize;
        for split in [TRANSCRIPT_V3_MARKER_PREFIX.len() - 2, 40] {
            let preamble = format!("{}\n", "p".repeat(probe_len - split - 1));
            assert_readable_tail(&preamble, "");
        }
    }

    #[test]
    fn tail_keeps_literal_markers_until_the_declared_end_then_decodes_the_next_record() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let literal = "<!-- forgra:transcript-v2 example -->\nsecond line";
        let first =
            encode_transcript_event(&TranscriptEvent::agent(format!("head\n{literal}"))).unwrap();
        let next = TranscriptEvent::tool_output(None, None, "after");
        let after = encode_transcript_event(&next).unwrap();
        fs::write(&path, format!("{first}{after}")).unwrap();

        let start = first.find(literal).unwrap();
        let limit = (first.len() + after.len() - start) as u64;
        let source = semantic(read_transcript_aware_tail(&path, limit, 4096).unwrap());
        assert_eq!(source.warning, None);
        assert_eq!(source.events, [TranscriptEvent::agent(literal), next]);
        assert_eq!(source.event_offsets, [start, first.len()]);
    }

    #[test]
    fn single_line_v3_tail_starts_at_the_first_complete_character() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let record = encode_transcript_event(&TranscriptEvent::agent("head🦀tail")).unwrap();
        fs::write(&path, &record).unwrap();

        let source = semantic(read_transcript_aware_tail(&path, 7, 4096).unwrap());
        assert_eq!(source.warning, None);
        assert_eq!(source.events, [TranscriptEvent::agent("tail")]);
        assert_eq!(source.event_offsets, [record.find("tail").unwrap()]);
    }

    #[test]
    fn preview_and_replay_ignore_literal_markers_in_a_probed_v3_body() {
        for literal in [
            "<!-- forgra:transcript-v2 example -->\n",
            "<!-- forgra:transcript-v3 example -->\n",
        ] {
            assert_readable_tail("", literal);
        }
    }

    fn assert_readable_tail(preamble: &str, body_prefix: &str) {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let padding = "x".repeat(SAVED_TASK_REPLAY_SIZE_LIMIT as usize + 64);
        let body = format!("{body_prefix}{padding}\nreadable v3 tail\n");
        let record = encode_transcript_event(&TranscriptEvent::agent(body)).unwrap();
        fs::write(&path, format!("{preamble}{record}")).unwrap();

        let preview = read_artifact_preview_source(&path, SAVED_TASK_REPLAY_SIZE_LIMIT).unwrap();
        let TranscriptAwareContent::Semantic(source) = preview.content else {
            panic!("expected a semantic transcript");
        };
        assert_eq!(source.warning, None);
        assert_eq!(
            source.events,
            [TranscriptEvent::agent("readable v3 tail\n")]
        );
        let replay = task_transcript_replay_render(&path, IconMode::default(), 0);
        let text = String::from_utf8(replay.bytes).unwrap();
        assert!(text.contains("readable v3 tail"));
        assert!(!text.contains(TRANSCRIPT_RECORD_OMISSION_WARNING));
    }

    #[test]
    fn earlier_v3_body_does_not_expose_a_later_aligned_v2_body() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let first = encode_transcript_event(&TranscriptEvent::agent(
            "a".repeat(SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT as usize),
        ))
        .unwrap();
        let legacy = encode_transcript_event_for_format(
            &TranscriptEvent::agent("z".repeat(64)),
            TaskTranscriptFormat::LegacyV2,
        )
        .unwrap();
        let after = encode_transcript_event(&TranscriptEvent::agent("after")).unwrap();
        fs::write(&path, format!("{first}{legacy}{after}")).unwrap();

        let (_, hex_body) = legacy.split_once('\n').unwrap();
        let limit = (hex_body.len() + after.len()) as u64;
        let source = semantic(
            read_transcript_aware_tail(&path, limit, SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT).unwrap(),
        );
        assert_eq!(source.events, [TranscriptEvent::agent("after")]);
        assert_eq!(source.event_offsets, [first.len() + legacy.len()]);
        assert_eq!(
            source.warning.as_deref(),
            Some(TRANSCRIPT_RECORD_OMISSION_WARNING)
        );
    }

    #[test]
    fn tail_keeps_aligned_headers_and_uses_absolute_offsets_after_skipping_partial_lines() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let preamble = "preamble 🦀\n";
        let first = encode_transcript_event(&TranscriptEvent::agent("one")).unwrap();
        let second = encode_transcript_event(&TranscriptEvent::agent(" two")).unwrap();
        let tool =
            TranscriptEvent::tool_output(None, None, "literal <!-- forgra:transcript-v2 text");
        let tool_record = encode_transcript_event(&tool).unwrap();
        let content = format!("{preamble}{first}{second}{tool_record}");
        fs::write(&path, &content).unwrap();
        for start in [preamble.len(), 3] {
            let limit = (content.len() - start) as u64;
            let read = read_transcript_aware_tail(&path, limit, 4).unwrap();
            assert!(read.truncated);
            assert_eq!(read.read_size, limit);
            assert_eq!(read.total_size, content.len() as u64);
            let source = semantic(read);
            assert_eq!(source.warning, None);
            assert_eq!(
                source.events,
                [TranscriptEvent::agent("one two"), tool.clone()]
            );
            assert_eq!(
                source.event_offsets,
                [preamble.len(), content.len() - tool_record.len()]
            );
        }
    }

    #[test]
    fn tail_omits_encoded_body_when_its_header_is_only_in_the_probe() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let header = "<!-- forgra:transcript-v3 {\"type\":\"agent\",\"body_encoding\":\"hex\",\"body_bytes\":6} -->\n";
        let body = "616263\n";
        let after = encode_transcript_event(&TranscriptEvent::agent("after")).unwrap();
        fs::write(&path, format!("{header}{body}{after}")).unwrap();

        let limit = (body.len() + after.len()) as u64;
        let source = semantic(read_transcript_aware_tail(&path, limit, 4096).unwrap());
        assert_eq!(source.events, [TranscriptEvent::agent("after")]);
        assert_eq!(source.event_offsets, [header.len() + body.len()]);
        assert_eq!(
            source.warning.as_deref(),
            Some(TRANSCRIPT_RECORD_OMISSION_WARNING)
        );
    }

    #[test]
    fn aligned_readable_body_is_not_mistaken_for_encoded_legacy_text() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let event = TranscriptEvent::agent("0123456789abcdef0123456789abcdef\n");
        let encoded = encode_transcript_event(&event).unwrap();
        fs::write(&path, &encoded).unwrap();
        let len = event.body().len();
        let source = semantic(read_transcript_aware_tail(&path, len as u64, 4096).unwrap());
        assert_eq!(source.events, [event]);
        assert_eq!(source.event_offsets, [encoded.len() - len]);
        assert_eq!(source.warning, None);
    }

    #[test]
    fn saved_transcript_keeps_recovery_gaps_in_preview_copy_and_replay() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let damaged =
            "<!-- forgra:transcript-v3 {\"type\":\"agent\",\"body_bytes\":2} -->\nokEXTRA";
        let after = encode_transcript_event(&TranscriptEvent::agent("after")).unwrap();
        fs::write(&path, format!("{damaged}{after}")).unwrap();

        let source = semantic(read_transcript_aware_tail(&path, 1024, 0).unwrap());
        assert_eq!(
            source.events,
            [
                TranscriptEvent::agent("ok"),
                TranscriptEvent::agent("after")
            ]
        );
        assert_eq!(source.event_offsets, [0, damaged.len()]);
        let replay = task_transcript_replay_render(&path, IconMode::default(), 0);
        for text in [
            read_copyable_artifact_text(&path).unwrap(),
            String::from_utf8(replay.bytes).unwrap(),
        ] {
            assert!(text.contains(TRANSCRIPT_RECORD_OMISSION_WARNING), "{text}");
            assert!(text.lines().any(|line| line == "ok"), "{text}");
            assert!(text.lines().any(|line| line == "after"), "{text}");
            assert!(!text.contains("EXTRA"), "{text}");
        }
    }

    #[test]
    fn incomplete_final_character_is_recovered_only_for_semantic_transcripts() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let encoded = encode_transcript_event(&TranscriptEvent::agent("ok🦀")).unwrap();
        let bytes = &encoded.as_bytes()[..encoded.len() - 3];
        fs::write(&path, bytes).unwrap();
        for read in [
            read_transcript_aware_tail(&path, 1024, 0).unwrap(),
            read_copyable_transcript_aware(&path, 1024).unwrap(),
        ] {
            let source = semantic(read);
            assert_eq!(source.events, [TranscriptEvent::agent("ok")]);
            assert_eq!(
                source.warning.as_deref(),
                Some(TRANSCRIPT_RECORD_OMISSION_WARNING)
            );
        }

        for invalid in [b"plain\xf0\x9f".to_vec(), [bytes, b"more"].concat()] {
            fs::write(&path, &invalid).unwrap();
            let read = read_transcript_aware_tail(&path, 1024, 0).unwrap();
            assert!(
                matches!(read.content, TranscriptAwareContent::Plain(bytes) if bytes == invalid)
            );
            assert!(read_copyable_artifact_text(&path).is_err());
        }
    }
}
