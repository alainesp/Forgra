use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::ops::Range;

use crate::artifacts::{
    TRANSCRIPT_V3_MARKER_PREFIX, TranscriptEvent, decode_transcript_events_lossy,
    first_semantic_marker, transcript_probe_body_range, transcript_source_has_semantic_markers,
};

use super::*;

pub(in crate::tui) const TRANSCRIPT_RECORD_OMISSION_WARNING: &str =
    "Forgra omitted malformed or incomplete semantic transcript content.";

const SECTION_ITEMS: usize = 256;
const SECTION_BYTES: usize = 128 * 1024;
const LOOKBACK: usize = 1024;

#[derive(Debug, Clone, Copy, Default)]
pub(in crate::tui) struct TranscriptTotals {
    items: usize,
    bytes: usize,
}

impl TranscriptTotals {
    pub(in crate::tui) fn include(&mut self, other: Self) {
        self.items += other.items;
        self.bytes += other.bytes;
    }

    pub(in crate::tui) fn fits(self) -> bool {
        self.items <= SECTION_ITEMS && self.bytes <= SECTION_BYTES
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct AnswerPart {
    pub(super) number: NonZeroUsize,
    pub(super) count: usize,
}

#[derive(Debug, Clone)]
struct Section {
    records: Range<usize>,
    part: Option<AnswerPart>,
}

// Steering counts every physical body (including one unit per empty record).
// An answer may hide units that have no corresponding byte in its display text.
#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct SteeringSpan {
    pub(in crate::tui) len: usize,
    hidden: Vec<Range<usize>>,
    removed: Vec<Range<usize>>,
}

impl SteeringSpan {
    fn skip(&mut self, len: usize) {
        if let Some(last) = self.hidden.last_mut()
            && last.end == self.len
        {
            last.end += len;
        } else {
            self.hidden.push(self.len..self.len + len);
        }
        self.len += len;
    }

    fn sanitize(&mut self, text: &str) -> String {
        sanitize_plain_text_with_skips(text, |range| {
            if let Some(last) = self.removed.last_mut()
                && last.end == range.start
            {
                last.end = range.end;
            } else {
                self.removed.push(range);
            }
        })
    }

    pub(in crate::tui) fn text_offset(&self, mut position: usize) -> usize {
        // First map physical units to joined bytes, then to sanitized text.
        for ranges in [&self.hidden, &self.removed] {
            position -= ranges
                .iter()
                .take_while(|r| r.start < position)
                .map(|r| position.min(r.end) - r.start)
                .sum::<usize>();
        }
        position
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SemanticTranscriptSource {
    pub(in crate::tui) window: Option<WorkflowWindow>,
    pub(in crate::tui) includes_ask_answer: bool,
    pub(in crate::tui) answer_part: Option<AnswerPart>,
    pub(in crate::tui) preceding_prompt: Option<String>,
    pub(in crate::tui) preceding_bytes: usize,
    pub(in crate::tui) continues: bool,
    pub(in crate::tui) body_lengths: Vec<SteeringSpan>,
    pub(in crate::tui) page_counts: BTreeMap<usize, usize>,
    pub(in crate::tui) indexes: Vec<std::sync::Arc<IndexedFile>>,
    pub(in crate::tui) events: Vec<TranscriptEvent>,
    pub(in crate::tui) warning: Option<String>,
    pub(in crate::tui) event_offsets: Vec<usize>,
    pub(in crate::tui::tasks) terminal_bytes: Option<Vec<u8>>,
}

impl SemanticTranscriptSource {
    pub(super) fn saved_records(&self) -> (&[TranscriptEvent], &[usize]) {
        if let Some(file) = self.indexes.first() {
            (&file.index.events, &file.index.offsets)
        } else {
            (&self.events, &self.event_offsets)
        }
    }

    pub(in crate::tui) fn from_replay(events: Vec<TranscriptEvent>) -> Self {
        Self {
            window: None,
            includes_ask_answer: false,
            answer_part: None,
            preceding_prompt: None,
            preceding_bytes: 0,
            continues: false,
            body_lengths: Vec::new(),
            page_counts: Default::default(),
            indexes: Vec::new(),
            event_offsets: (0..events.len()).collect(),
            events,
            warning: None,
            terminal_bytes: None,
        }
    }
}

#[derive(Debug)]
pub(in crate::tui) enum TranscriptAwareContent {
    Semantic(Box<SemanticTranscriptSource>),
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
    let mut preceding = *b"\n";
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

pub(in crate::tui) const COPY_LIMIT: usize = 16 * 1024 * 1024;

const CHUNK_BYTES: usize = 64 * 1024;
const CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq, Hash)]
struct IndexKey {
    path: Utf8PathBuf,
    boundary: u64,
    length: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

#[derive(Debug)]
pub(in crate::tui) struct IndexedFile {
    id: std::sync::Arc<ChunkOwner>,
    // Reuse the final Ask window, including its lookback, for output.md comparison.
    answer_tail: std::sync::OnceLock<Vec<u8>>,
    activity: [std::sync::OnceLock<ActivityIndex>; 2],
    #[cfg(test)]
    detail_reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(in crate::tui) body_reads: std::sync::atomic::AtomicUsize,
    index: TranscriptIndex,
}

#[derive(Debug, PartialEq, Eq)]
struct ChunkOwner(Uuid);

struct Chunk {
    owner: Uuid,
    start: u64,
    bytes: std::sync::Arc<[u8]>,
}

static CHUNKS: std::sync::Mutex<std::collections::VecDeque<Chunk>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

impl Drop for ChunkOwner {
    fn drop(&mut self) {
        if let Ok(mut cache) = CHUNKS.lock() {
            cache.retain(|chunk| chunk.owner != self.0);
        }
    }
}

impl IndexedFile {
    pub(in crate::tui) fn final_answer_tail(&self) -> Option<(usize, &[u8])> {
        let tail = self.answer_tail.get()?;
        let section = self.index.sections.last()?;
        let range = &section.records;
        let size = self.index.stream_bytes[range.end] - self.index.stream_bytes[range.start];
        Some((size, tail))
    }

    // Compare the saved answer against the streamed suffix across section
    // boundaries, without retaining earlier messages or opening tool bodies.
    pub(in crate::tui) fn streamed_answer(
        &self,
        path: &Utf8Path,
        answer: &str,
    ) -> anyhow::Result<bool> {
        let mut remaining = answer.trim().as_bytes();
        let mut reader = BufReader::new(fs::File::open(path)?);
        let mut trailing = true;
        for (i, event) in self.index.events.iter().enumerate().rev() {
            if self.index.owners[i] == usize::MAX
                || matches!(event, TranscriptEvent::ToolOutput {name: Some(n), ..} if crate::codex_semantic::assistant_marker(event) && n == "async")
            {
                continue;
            }
            if !matches!(event, TranscriptEvent::Agent { .. })
                && !crate::codex_semantic::assistant_marker(event)
            {
                if self.index.owners[i] != i
                    || context_compaction_notice_body(event).is_some()
                    || (self.index.bodies[i].is_empty()
                        && image_history::reference(event).is_some())
                    || trailing
                {
                    continue;
                }
                break;
            }
            let range = &self.index.bodies[i];
            let mut end = range.end;
            while end > range.start {
                let start = end.saturating_sub(CHUNK_BYTES as u64).max(range.start);
                let mut bytes = vec![0; (end - start) as usize];
                self.read(&mut reader, start, &mut bytes, false)?;
                let bytes = if trailing {
                    bytes.trim_ascii_end()
                } else {
                    &bytes
                };
                if !bytes.is_empty() {
                    trailing = false;
                }
                let n = remaining.len().min(bytes.len());
                if !remaining.ends_with(&bytes[bytes.len() - n..]) {
                    return Ok(false);
                }
                remaining = &remaining[..remaining.len() - n];
                if remaining.is_empty() {
                    return Ok(true);
                }
                end = start;
            }
        }
        Ok(false)
    }

    pub(in crate::tui) fn totals(&self) -> TranscriptTotals {
        self.index.totals
    }

    pub(in crate::tui) fn section_count(&self) -> usize {
        self.index.sections.len().max(1)
    }

    pub(in crate::tui) fn open(
        file: &fs::File,
        path: &Utf8Path,
        boundary: u64,
    ) -> anyhow::Result<std::sync::Arc<Self>> {
        use std::collections::HashMap;
        use std::sync::{Arc, LazyLock, Mutex, Weak};
        static FILES: LazyLock<Mutex<HashMap<IndexKey, Weak<IndexedFile>>>> =
            LazyLock::new(Default::default);
        let metadata = file.metadata()?;
        let key = IndexKey {
            path: path.to_owned(),
            boundary,
            length: metadata.len(),
            modified: metadata.modified()?,
            created: metadata.created().ok(),
        };
        if let Some(existing) = FILES.lock().unwrap().get(&key).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        // Check both ends of the indexed header sequence on growth. No
        // folded output is needed to distinguish a replaced prefix.
        let previous = FILES
            .lock()
            .unwrap()
            .iter()
            .filter(|(old, _)| {
                old.path == key.path
                    && old.boundary < key.boundary
                    && old.created.is_some()
                    && old.created == key.created
                    && (old.length < key.length
                        || (old.length == key.length && old.modified == key.modified))
            })
            .filter_map(|(old, weak)| Some((old.boundary, weak.upgrade()?)))
            .filter(|(end, source)| {
                !source.index.damaged
                    && source
                        .index
                        .bodies
                        .last()
                        .is_some_and(|body| body.end <= *end && *end - body.end <= 1)
            })
            .max_by_key(|(end, _)| *end);
        let previous = previous.filter(|(_, source)| {
            source.index.samples.iter().all(|(offset, sample)| {
                let mut bytes = vec![0; sample.len()];
                let mut reader = file;
                reader
                    .seek(SeekFrom::Start(*offset))
                    .and_then(|_| reader.read_exact(&mut bytes))
                    .is_ok()
                    && &bytes == sample
            })
        });
        let id = previous.as_ref().map_or_else(
            || Arc::new(ChunkOwner(Uuid::new_v4())),
            |(_, source)| source.id.clone(),
        );
        let (start, mut index) = previous.map_or_else(
            || (0, TranscriptIndex::default()),
            |(end, source)| (end, source.index.clone()),
        );
        index.extend(file, path, start..boundary)?;
        let mut files = FILES.lock().unwrap();
        files.retain(|_, v| v.strong_count() > 0);
        if let Some(existing) = files.get(&key).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        let source = Arc::new(Self {
            id,
            answer_tail: Default::default(),
            activity: Default::default(),
            #[cfg(test)]
            detail_reads: Default::default(),
            #[cfg(test)]
            body_reads: Default::default(),
            index,
        });
        files.insert(key, Arc::downgrade(&source));
        Ok(source)
    }

    // Adjacent windows choose the same split. Prefer a newline in the
    // preceding 1 KiB and fall back to a character boundary on long lines.
    fn read_window(
        &self,
        reader: &mut BufReader<fs::File>,
        body: std::ops::Range<u64>,
        start: u64,
        end: u64,
    ) -> anyhow::Result<String> {
        let base = start.saturating_sub(LOOKBACK as u64).max(body.start);
        let mut bytes = vec![0; usize::try_from(end - base)?];
        self.read(reader, base, &mut bytes, true)?;
        let selected = window_bounds(
            &bytes,
            (start - base) as usize,
            start == body.start,
            end == body.end,
        );
        Ok(std::str::from_utf8(&bytes[selected])?.to_owned())
    }

    fn answer_window(
        &self,
        reader: &mut BufReader<fs::File>,
        records: Range<usize>,
        part: AnswerPart,
        save_tail: bool,
    ) -> anyhow::Result<(String, Range<usize>)> {
        let prefix = &self.index.stream_bytes;
        let first = prefix[records.start];
        let start = first + (part.number.get() - 1) * CHUNK_BYTES;
        let end = (start + CHUNK_BYTES).min(prefix[records.end]);
        let base = start.saturating_sub(LOOKBACK).max(first);
        let select = |bytes: &[u8]| -> anyhow::Result<_> {
            let selected = window_bounds(
                bytes,
                start - base,
                part.number.get() == 1,
                part.number.get() == part.count,
            );
            let text = std::str::from_utf8(&bytes[selected.clone()])?.to_owned();
            Ok((text, base + selected.start..base + selected.end))
        };
        if save_tail && let Some(bytes) = self.answer_tail.get() {
            return select(bytes);
        }
        let mut bytes = vec![0; end - base];
        let from = prefix.partition_point(|&n| n <= base) - 1;
        for i in from..records.end {
            if prefix[i] >= end {
                break;
            }
            let left = prefix[i].max(base);
            let right = prefix[i + 1].min(end);
            if left < right {
                let offset = self.index.bodies[i].start + (left - prefix[i]) as u64;
                self.read(reader, offset, &mut bytes[left - base..right - base], true)?;
            }
        }
        let window = select(&bytes)?;
        if save_tail {
            let _ = self.answer_tail.set(bytes);
        }
        Ok(window)
    }

    fn read(
        &self,
        reader: &mut BufReader<fs::File>,
        start: u64,
        output: &mut [u8],
        cacheable: bool,
    ) -> anyhow::Result<()> {
        for (i, chunk) in output.chunks_mut(CHUNK_BYTES).enumerate() {
            let offset = start + (i * CHUNK_BYTES) as u64;
            if cacheable {
                let mut cache = CHUNKS.lock().unwrap();
                if let Some(at) = cache.iter().position(|c| {
                    c.owner == self.id.0 && c.start == offset && c.bytes.len() == chunk.len()
                }) {
                    let hit = cache.remove(at).unwrap();
                    chunk.copy_from_slice(&hit.bytes);
                    cache.push_front(hit);
                    continue;
                }
            }
            let pos = reader.stream_position()?;
            reader.seek_relative(i64::try_from(offset)? - i64::try_from(pos)?)?;
            reader.read_exact(chunk)?;
            #[cfg(test)]
            self.body_reads
                .fetch_add(chunk.len(), std::sync::atomic::Ordering::Relaxed);
            #[cfg(test)]
            if cacheable {
                self.detail_reads
                    .fetch_add(chunk.len(), std::sync::atomic::Ordering::Relaxed);
            }
            if cacheable {
                let mut cache = CHUNKS.lock().unwrap();
                if cache.len() >= CACHE_BYTES / CHUNK_BYTES {
                    cache.pop_back();
                }
                cache.push_front(Chunk {
                    owner: self.id.0,
                    start: offset,
                    bytes: std::sync::Arc::from(&*chunk),
                });
            }
        }
        Ok(())
    }
}

fn window_bounds(bytes: &[u8], start: usize, first: bool, last: bool) -> Range<usize> {
    let split = |n: usize| {
        let min = n.saturating_sub(LOOKBACK);
        if let Some(last) = bytes[min..n].iter().rposition(|&c| c == b'\n') {
            return min + last + 1;
        }
        let mut i = n;
        while i > min && bytes[i - 1] & 0xc0 == 0x80 {
            i -= 1;
        }
        if i == min {
            return n;
        }
        let width = bytes[i - 1].leading_ones() as usize;
        if width > n - i + 1 { i - 1 } else { n }
    };
    let left = if first { 0 } else { split(start) };
    let right = if last {
        bytes.len()
    } else {
        split(bytes.len())
    };
    left..right
}

#[derive(Debug, Clone, Default)]
pub(super) struct TranscriptIndex {
    samples: Vec<(u64, Vec<u8>)>,
    owners: Vec<usize>,
    corrections: BTreeMap<usize, Option<usize>>,
    secret_answers: usize,
    redacted: BTreeSet<usize>,
    long_commands: BTreeMap<usize, usize>,
    parameters: BTreeMap<usize, Vec<std::ops::Range<u64>>>,
    starts: Vec<usize>,
    sections: Vec<Section>,
    totals: TranscriptTotals,
    // Prefix sums over physical records. Folded updates occupy no answer bytes.
    stream_bytes: Vec<usize>,
    gaps: BTreeSet<usize>,
    damaged: bool,
    offsets: Vec<usize>,
    bodies: Vec<std::ops::Range<u64>>,
    events: Vec<TranscriptEvent>,
}

// Index the original JSON values, excluding unrelated header metadata.
// StreamDeserializer reports byte offsets even for escaped strings.
fn parameter_ranges(header: &str, start: u64) -> Vec<std::ops::Range<u64>> {
    let mut ranges = Vec::new();
    let Some(mut rest) = header
        .strip_prefix(TRANSCRIPT_V3_MARKER_PREFIX)
        .and_then(|s| s.trim_start().strip_prefix('{'))
    else {
        return ranges;
    };
    loop {
        rest = rest.trim_start();
        let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let Some(Ok(key)) = keys.next() else { break };
        let Some(value) = rest[keys.byte_offset()..].trim_start().strip_prefix(':') else {
            break;
        };
        let value = value.trim_start();
        let mut values =
            serde_json::Deserializer::from_str(value).into_iter::<serde::de::IgnoredAny>();
        if !matches!(values.next(), Some(Ok(_))) {
            break;
        }
        let len = values.byte_offset();
        if matches!(key.as_str(), "params" | "command") {
            let at = start + (header.len() - value.len()) as u64;
            ranges.push(at..at + len as u64);
        }
        let Some(next) = value[len..].trim_start().strip_prefix(',') else {
            break;
        };
        rest = next;
    }
    ranges
}

pub(in crate::tui) fn streamed_message(event: &TranscriptEvent) -> bool {
    matches!(event, TranscriptEvent::Agent { .. })
        || crate::codex_semantic::assistant_marker(event)
        || matches!(event, TranscriptEvent::ToolOutput { method: Some(method), .. }
            if method == codex_session::PLAN_STREAM)
}

#[cfg(test)]
fn read_reply(
    path: &Utf8Path,
    generation: u64,
    harness: InteractiveHarness,
    plan_mode: bool,
    marker: Option<&ReplyMarker>,
    legacy_launch: Option<&InteractiveLaunchOptions>,
) -> anyhow::Result<(bool, String)> {
    let (proposal, text, _) =
        verified_reply(path, generation, harness, plan_mode, marker, legacy_launch)?;
    Ok((proposal, text))
}

pub(in crate::tui) fn execution_images(
    path: &Utf8Path,
    harness: InteractiveHarness,
) -> anyhow::Result<Vec<uuid::Uuid>> {
    let mut file = fs::File::open(path)?;
    let end = file.metadata()?.len();
    let mut index = TranscriptIndex::default();
    index.extend(&file, path, 0..end)?;
    anyhow::ensure!(
        !index.damaged && index.gaps.is_empty(),
        "Incomplete image transcript"
    );
    verify_transcript_end(&mut file, &index, end)?;
    Ok(image_ids(&index, 0, harness))
}

fn verify_transcript_end(
    file: &mut fs::File,
    index: &TranscriptIndex,
    end: u64,
) -> anyhow::Result<()> {
    let last = index.bodies.last().context("No transcript")?.end;
    anyhow::ensure!(
        end > 0 && end.checked_sub(last).is_some_and(|n| n <= 1),
        "Incomplete transcript"
    );
    file.seek(SeekFrom::Start(end - 1))?;
    let mut newline = [0];
    file.read_exact(&mut newline)?;
    anyhow::ensure!(newline == [b'\n'], "Torn transcript");
    Ok(())
}

fn image_ids(
    index: &TranscriptIndex,
    mut start: usize,
    harness: InteractiveHarness,
) -> Vec<uuid::Uuid> {
    // Codex resumes an interview with a new provider turn. ACP forms
    // suspend the same prompt, including images already delivered.
    if harness == InteractiveHarness::Codex
        && let Some(i) = (start..index.events.len()).rev().find(|&i| {
            matches!(&index.events[i],
            TranscriptEvent::ToolCall { method, .. } if method == crate::user_questions::EXCHANGE)
        })
    {
        start = i + 1;
    }
    (start..index.events.len())
        .filter(|&i| index.bodies[i].is_empty())
        .filter_map(|i| crate::tui::image_history::reference(&index.events[i]))
        .collect()
}

// Return text and receipts together, only after verifying the physical v3
// bodies before folding, revision projection or pagination.
pub(in crate::tui) fn verified_reply(
    path: &Utf8Path,
    generation: u64,
    harness: InteractiveHarness,
    plan_mode: bool,
    marker: Option<&ReplyMarker>,
    legacy_launch: Option<&InteractiveLaunchOptions>,
) -> anyhow::Result<(bool, String, Vec<uuid::Uuid>)> {
    use anyhow::ensure;
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let end = match marker {
        Some(ReplyMarker::Empty {}) => anyhow::bail!("No response"),
        Some(ReplyMarker::Message {
            boundary, bytes, ..
        }) => {
            ensure!(
                *boundary <= len && (1..=COPY_LIMIT).contains(bytes),
                "Invalid reply bounds"
            );
            *boundary
        }
        None => len,
    };
    let mut index = TranscriptIndex::default();
    index.extend(&file, path, 0..end)?;
    let events = &index.events;
    let mut start = 0;
    if events
        .first()
        .is_some_and(|e| transcript::is_fork_boundary(e, "forgra/fork"))
    {
        start = events
            .iter()
            .position(|e| transcript::is_fork_boundary(e, "forgra/fork-end"))
            .context("Incomplete fork")?
            + 1;
    }
    let key = format!("codex-turn:{generation}");
    let mut prompts = events
        .iter()
        .enumerate()
        .skip(start)
        .filter(|(_, e)| transcript::native_prompt_text(e).is_some())
        .rev();
    let (prompt, event) = prompts.next().context("Missing reply prompt")?;
    ensure!(
        index.gaps.range(prompt..).next().is_none() && !index.bodies[prompt].is_empty(),
        "Incomplete prompt"
    );
    if event.item_id().is_none() && marker.is_none() {
        // Before generation keys, only a single independently identifiable
        // request can establish a safe boundary. Never copy the prompt itself.
        let launch = legacy_launch.context("Uncertain legacy request")?;
        ensure!(
            prompts.next().is_none() && index.body_len(prompt) <= COPY_LIMIT,
            "Ambiguous prompt"
        );
        let expected = codex_session::launch_prompt_marker(generation, launch)
            .context("Missing launch prompt")?;
        ensure!(
            index.body_len(prompt) == expected.body().len(),
            "Unexpected prompt size"
        );
        file.seek(SeekFrom::Start(index.bodies[prompt].start))?;
        let mut saved = vec![0; index.body_len(prompt)];
        file.read_exact(&mut saved)?;
        ensure!(saved == expected.body().as_bytes(), "Unexpected prompt");
    } else {
        ensure!(
            event.item_id() == Some(&key) && !prompts.any(|(_, e)| e.item_id() == Some(&key)),
            "Uncertain prompt boundary"
        );
    }
    verify_transcript_end(&mut file, &index, end)?;
    let candidates = || (prompt + 1..events.len()).rev();
    let native = |e: &TranscriptEvent| matches!(e, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == codex_session::PLAN_STREAM);
    let mut selected = Vec::new();
    let mut size = 0usize;
    let mut include = |selected: &mut Vec<usize>, i: usize| -> anyhow::Result<()> {
        let body = &index.bodies[i];
        size = size
            .checked_add(usize::try_from(body.end - body.start)?)
            .context("Reply overflow")?;
        ensure!(size <= COPY_LIMIT && !body.is_empty(), "Invalid reply size");
        selected.push(i);
        Ok(())
    };
    let mut proposal = matches!(marker, Some(ReplyMarker::Message { proposal: true, .. }));
    ensure!(!proposal || plan_mode, "Unexpected proposal");
    if harness == InteractiveHarness::Codex
        || (harness == InteractiveHarness::Muse
            && matches!(
                marker,
                Some(ReplyMarker::Message {
                    source: ReplySource::Assistant { .. },
                    ..
                })
            ))
    {
        let source = match marker {
            Some(ReplyMarker::Message { source, .. }) => source.clone(),
            _ => {
                let plan = plan_mode
                    .then(|| candidates().find(|&i| native(&events[i])))
                    .flatten();
                let i = plan
                    .or_else(|| {
                        candidates().find(|&i| {
                            crate::codex_semantic::assistant_marker(&events[i])
                                && index.owners[i] != usize::MAX
                                && !matches!(
                                    events[i],
                                    TranscriptEvent::ToolOutput { name: Some(_), .. }
                                )
                        })
                    })
                    .context("No final message")?;
                let id = events[i].item_id().context("Missing identity")?.to_owned();
                let revision = events[i].status().context("Missing revision")?.parse()?;
                proposal = plan.is_some();
                if proposal {
                    ReplySource::Plan { turn: id, revision }
                } else {
                    ReplySource::Assistant { key: id, revision }
                }
            }
        };
        // Muse proposals are embedded in the assistant Markdown. Only a
        // native Codex plan has a separate stream and revision identity.
        let native_plan = proposal && harness == InteractiveHarness::Codex;
        let (id, revision) = match source {
            ReplySource::Plan { turn, revision } if native_plan => (turn, revision),
            ReplySource::Assistant { key, revision } if !native_plan => (key, revision),
            _ => anyhow::bail!("Inconsistent source"),
        };
        ensure!(!id.is_empty(), "Missing identity");
        let mut latest = revision;
        for i in candidates() {
            let e = &events[i];
            if !(if native_plan {
                native(e)
            } else {
                crate::codex_semantic::assistant_marker(e)
            }) {
                continue;
            }
            if e.item_id() != Some(&id) {
                ensure!(!native_plan || !selected.is_empty(), "Conflicting plan");
                continue;
            }
            let rev = e.status().context("Missing revision")?.parse::<usize>()?;
            ensure!(rev <= latest, "Out-of-order revision");
            latest = rev;
            if rev == revision {
                ensure!(
                    !matches!(e, TranscriptEvent::ToolOutput { name: Some(_), .. }),
                    "Excluded message"
                );
                include(&mut selected, i)?;
            } else {
                ensure!(!selected.is_empty(), "Conflicting revision");
            }
        }
    } else {
        let target = match marker {
            Some(ReplyMarker::Message {
                source: ReplySource::Agent {},
                bytes,
                ..
            }) => Some(*bytes),
            None => None,
            _ => anyhow::bail!("Inconsistent agent source"),
        };
        let mut remaining = target;
        for i in candidates() {
            if !matches!(events[i], TranscriptEvent::Agent { .. }) {
                continue;
            }
            if remaining == Some(0) {
                break;
            }
            ensure!(
                target.is_some() || selected.is_empty(),
                "Ambiguous legacy agent messages"
            );
            include(&mut selected, i)?;
            if let Some(n) = &mut remaining {
                *n = n
                    .checked_sub(usize::try_from(
                        index.bodies[i].end - index.bodies[i].start,
                    )?)
                    .context("Partial agent event")?;
                if harness == InteractiveHarness::Muse {
                    break;
                }
            }
        }
    }
    ensure!(size > 0, "Empty response");
    // A legacy interview may span several provider turns under one prompt.
    // Never copy an earlier answer or just the fragments after an exchange.
    if marker.is_none() {
        let first = *selected.last().context("Missing reply")?;
        ensure!(
            !events[first..].iter().any(|event| match event {
                TranscriptEvent::ToolCall { method, .. } =>
                    method == crate::user_questions::EXCHANGE,
                TranscriptEvent::ToolOutput {
                    method: Some(method),
                    ..
                } => matches!(
                    method.as_str(),
                    CODEX_SESSION_ANSWER_METHOD
                        | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD
                ),
                _ => false,
            }),
            "Reply predates the final question"
        );
    }
    if let Some(ReplyMarker::Message { bytes, .. }) = marker {
        ensure!(size == *bytes, "Incomplete reply");
    }
    let mut buf = vec![0; size];
    let mut remaining = buf.as_mut_slice();
    for i in selected.into_iter().rev() {
        let body = &index.bodies[i];
        file.seek(SeekFrom::Start(body.start))?;
        let (chunk, rest) = remaining.split_at_mut(usize::try_from(body.end - body.start)?);
        file.read_exact(chunk)?;
        std::str::from_utf8(chunk)?;
        remaining = rest;
    }
    if let Some(ReplyMarker::Message { digest, .. }) = marker {
        ensure!(Sha256::digest(&buf)[..] == digest[..], "Reply changed");
    }
    let mut text = String::from_utf8(buf)?;
    // Older v3 transcripts can split a data URL over several records and
    // have no image receipts. Scrub only after verifying the original bytes.
    if let std::borrow::Cow::Owned(safe) = crate::log_redaction::scrub_images(&text) {
        text = safe;
    }
    ensure!(!text.trim().is_empty(), "Blank reply");
    let ids = if marker.is_some() {
        image_ids(&index, prompt + 1, harness)
    } else {
        Vec::new()
    };
    if harness == InteractiveHarness::Codex {
        return Ok((
            proposal,
            if proposal {
                text.trim().to_owned()
            } else {
                text
            },
            ids,
        ));
    }
    if proposal || (marker.is_none() && plan_mode) {
        if let Some(plan) = codex_session::proposed_plan(&text) {
            return Ok((true, plan, ids));
        }
        ensure!(!proposal, "Missing proposal");
    }
    Ok((false, text, ids))
}

impl TranscriptIndex {
    fn extend(
        &mut self,
        file: &fs::File,
        path: &Utf8Path,
        bounds: std::ops::Range<u64>,
    ) -> anyhow::Result<()> {
        let end = bounds.end;
        crate::artifacts::scan_transcript_headers(
            BufReader::new(file),
            path,
            bounds,
            |start, body, mut meta, header| {
                self.samples.truncate(1);
                self.samples
                    .push((start, header.as_bytes()[..header.len().min(512)].to_vec()));
                if meta.body_bytes != Some((body.end - body.start) as usize) {
                    self.damaged = true;
                    self.gaps.insert(self.events.len() + 1);
                }
                match meta.method.as_deref() {
                    Some(method) if crate::tui::codex_session::is_codex_question(method) => {
                        self.secret_answers = meta
                            .params
                            .as_ref()
                            .and_then(|p| p["questions"].as_array())
                            .filter(|qs| qs.iter().any(crate::tui::codex_session::secret_question))
                            .map_or(0, Vec::len);
                    }
                    Some(
                        CODEX_SESSION_ANSWER_METHOD
                        | crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD,
                    ) if self.secret_answers > 0 => {
                        self.redacted.insert(start as usize);
                        self.secret_answers -= 1;
                    }
                    Some("forgra/codex-session-prompt") => self.secret_answers = 0,
                    _ => {}
                }
                if header.len() > CHUNK_BYTES && (meta.params.is_some() || meta.command.is_some()) {
                    let ranges = parameter_ranges(header, start);
                    if ranges.iter().any(|r| r.end - r.start > CHUNK_BYTES as u64) {
                        self.parameters.insert(start as usize, ranges);
                    }
                }
                if body.end > end || body.start > end {
                    self.damaged = true;
                    return;
                }
                let prev = self.bodies.last().map_or(0, |r| r.end);
                if start > prev + u64::from(prev != 0) {
                    self.damaged = true;
                    self.gaps.insert(self.events.len());
                }
                self.offsets.push(start as usize);
                self.bodies.push(body);
                meta.params = None;
                if let Some(command) = &mut meta.command
                    && command.len() > 4096
                {
                    self.long_commands.insert(start as usize, command.len());
                    *command = command[..command.floor_char_boundary(4096)].to_owned();
                }
                self.events.push(meta.into_event(String::new()));
            },
        )?;
        self.owners = record_owners(&self.events);
        self.corrections = steering_revisions(&self.events);
        for (&i, replacement) in &self.corrections {
            if replacement.is_none() {
                self.owners[i] = usize::MAX;
            }
        }
        // Resolve revisions before pagination. Keep physical lengths for steering
        // offsets but exclude obsolete records from all page and copy ranges.
        let mut latest = std::collections::HashMap::new();
        let mut references = Vec::new();
        for (i, event) in self.events.iter().enumerate().rev() {
            if image_history::reference(event).is_some() {
                references.push(i);
                continue;
            }
            if (crate::codex_semantic::assistant_marker(event)
                || matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. }
                    if m == codex_session::PLAN_STREAM))
                && let Some(id) = event.item_id()
            {
                let assistant = crate::codex_semantic::assistant_marker(event);
                let (revision, owner) =
                    *latest.entry((assistant, id)).or_insert((event.status(), i));
                if revision != event.status() {
                    // Native Plan totals include physical revisions. Conversation
                    // projection suppresses obsolete Plan text after pagination.
                    if assistant {
                        self.owners[i] = usize::MAX;
                    }
                    // A corrected message can reuse a published receipt. Keep
                    // that receipt reachable on the replacement's pages. The
                    // owner manifest selects the surviving IDs and positions.
                    for &reference in &references {
                        self.owners[reference] = owner;
                    }
                }
            }
            references.clear();
        }
        self.rebuild_sections();
        Ok(())
    }

    fn body_len(&self, i: usize) -> usize {
        (self.bodies[i].end - self.bodies[i].start) as usize
    }

    // Appending a delta can move the entire last message to another section.
    // Repack from headers only, after matching updates to their original calls.
    fn rebuild_sections(&mut self) {
        self.sections.clear();
        self.totals = TranscriptTotals::default();
        self.stream_bytes.clear();
        self.stream_bytes.push(0);
        let mut starts = Vec::new();
        let mut previous: Option<&TranscriptEvent> = None;
        let mut bytes = 0;
        for (i, event) in self.events.iter().enumerate() {
            let streamed = streamed_message(event);
            if streamed && self.owners[i] == i {
                bytes += self.body_len(i);
            }
            self.stream_bytes.push(bytes);
            // A reference belongs to its message. Preserve its physical
            // offset for replay without spending a separate page item.
            if image_history::reference(event).is_some()
                && (!starts.is_empty() || self.owners[i] != i)
            {
                continue;
            }
            if self.gaps.contains(&i) {
                previous = None;
            }
            if self.owners[i] != i {
                // Only agent text joins across folded outputs in conversation_blocks.
                if !matches!(event, TranscriptEvent::ToolOutput { .. })
                    || !matches!(previous, Some(TranscriptEvent::Agent { .. }))
                {
                    previous = None;
                }
                continue;
            }
            // An adjacent legacy ACP Plan pair must land in one section.
            let paired = i > 0
                && !self.gaps.contains(&i)
                && matches!(&self.events[i - 1], TranscriptEvent::ToolOutput { method: Some(m), .. } if m == codex_session::ACP_PLAN_QUESTION)
                && matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == CODEX_SESSION_ANSWER_METHOD);
            if !paired && !previous.is_some_and(|last| last.coalesces_with(event)) {
                starts.push(i);
            }
            previous = streamed.then_some(event);
        }
        starts.push(self.events.len());
        self.starts = starts;
        (self.sections, self.totals) = self.pack_sections(&BTreeSet::new());
    }

    fn pack_sections(&self, omitted: &BTreeSet<usize>) -> (Vec<Section>, TranscriptTotals) {
        let mut sections = Vec::new();
        let mut totals = TranscriptTotals::default();
        let mut used = TranscriptTotals::default();
        for pair in self.starts.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if omitted.contains(&start) {
                continue;
            }
            let event = &self.events[start];
            let streamed = streamed_message(event);
            let bytes = if streamed {
                self.stream_bytes[end] - self.stream_bytes[start]
            } else if transcript_message(event) {
                (start..end)
                    .filter(|&i| self.owners[i] == i)
                    .map(|i| {
                        self.body_len(self.corrections.get(&i).copied().flatten().unwrap_or(i))
                    })
                    .sum()
            } else {
                0
            };
            let item = TranscriptTotals { items: 1, bytes };
            totals.include(item);
            if streamed && bytes > SECTION_BYTES {
                let count = bytes.div_ceil(CHUNK_BYTES);
                sections.extend((1..=count).map(|number| Section {
                    records: start..end,
                    part: Some(AnswerPart {
                        number: NonZeroUsize::new(number).unwrap(),
                        count,
                    }),
                }));
                used = TranscriptTotals::default();
                continue;
            }
            used.include(item);
            if used.items == 1 || !used.fits() {
                sections.push(Section {
                    records: start..end,
                    part: None,
                });
                used = item;
            } else {
                sections.last_mut().unwrap().records.end = end;
            }
        }
        (sections, totals)
    }

    fn load(
        &mut self,
        shared: &IndexedFile,
        i: usize,
        reader: &mut BufReader<fs::File>,
        copying: bool,
    ) -> anyhow::Result<bool> {
        let body = &self.bodies[i];
        let params = matches!(self.events[i], TranscriptEvent::ToolCall { .. })
            || self.events[i].command().is_some()
                && shared.index.long_commands.contains_key(&self.offsets[i]);
        let start = if params {
            self.offsets[i] as u64
        } else {
            body.start
        };
        let size = usize::try_from(body.end - start)?;
        if copying {
            anyhow::ensure!(size <= COPY_LIMIT + 4096, "transcript copy exceeds 16 MiB");
        }
        let mut bytes = vec![0; size];
        shared.read(
            reader,
            start,
            &mut bytes,
            !transcript_message(&self.events[i]),
        )?;
        let text = String::from_utf8(bytes)?;
        if params {
            let header = text
                .lines()
                .next()
                .context("missing transcript header")?
                .strip_prefix(TRANSCRIPT_V3_MARKER_PREFIX)
                .and_then(|s| s.strip_suffix(" -->"))
                .context("invalid transcript header")?;
            let meta: crate::artifacts::TranscriptEventMetadata = serde_json::from_str(header)?;
            self.events[i] = meta.into_event(String::new());
        }
        let body = &text[usize::try_from(body.start - start)?..];
        let controls = contains_terminal_controls(body.as_bytes());
        // Streamed text is sanitized with its steering span after joining.
        *self.events[i].body_mut() = if streamed_message(&self.events[i]) {
            body.to_owned()
        } else {
            sanitize_plain_text(body)
        };
        Ok(controls)
    }
}

#[cfg(test)]
fn copy_folded_transcript(path: &Utf8Path, folds: &TranscriptFoldState) -> Result<String, String> {
    indexed_copy(path, folds, None).map_err(|error| format!("{error:#}"))
}

pub(super) fn indexed_copy(
    path: &Utf8Path,
    folds: &TranscriptFoldState,
    base: Option<&Utf8Path>,
) -> anyhow::Result<String> {
    let owner = base.map(|root| {
        (
            root,
            image_history::display::Scope::Artifact(path.to_owned()),
        )
    });
    let Some(source) = indexed_history(path, folds, true, None)? else {
        return match read_copyable_transcript_aware(path, FILE_SIZE_LIMIT)
            .map_err(anyhow::Error::msg)?
            .content
        {
            TranscriptAwareContent::Semantic(source) => {
                copy_history(&source, folds, InteractiveHarness::Codex, owner)
            }
            TranscriptAwareContent::Plain(bytes) => Ok(String::from_utf8(bytes)?),
        };
    };
    let mut complete = folds.clone();
    complete.groups.clear();
    copy_history(&source, &complete, InteractiveHarness::Codex, owner)
}

pub(in crate::tui) fn copy_history(
    source: &SemanticTranscriptSource,
    folds: &TranscriptFoldState,
    harness: InteractiveHarness,
    owner: Option<(&Utf8Path, image_history::display::Scope)>,
) -> anyhow::Result<String> {
    let images = owner
        .filter(|_| {
            source.includes_ask_answer
                || source
                    .events
                    .iter()
                    .any(|e| image_history::reference(e).is_some())
        })
        .map(|(base, scope)| (scope.load(base), scope));
    let offsets = images
        .as_ref()
        .and_then(|(catalog, scope)| Some(catalog.as_ref().ok()?.direct_offsets(scope).collect()));
    let mut rendered = render_semantic_at(
        &source.events,
        folds,
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            direct_offsets: offsets.as_ref(),
            harness: Some(harness),
            copy_markdown: true,
            ..Default::default()
        },
        |i| source.event_offsets[i],
    );
    rendered.omit_waiting_cues();
    if let Some((catalog, scope)) = images {
        let slots = &mut rendered.positions.images;
        slots.ask_answer = source.includes_ask_answer;
        slots.copy_labels(scope, catalog, &mut rendered.text);
    }
    let mut output = source
        .warning
        .as_ref()
        .map(|w| format!("{w}\n\n"))
        .unwrap_or_default();
    for (i, line) in rendered.text.lines.iter().enumerate() {
        if i != 0 {
            anyhow::ensure!(output.len() < COPY_LIMIT, "transcript copy exceeds 16 MiB");
            output.push('\n');
        }
        for span in &line.spans {
            anyhow::ensure!(
                output.len() + span.content.len() <= COPY_LIMIT,
                "transcript copy exceeds 16 MiB"
            );
            output.push_str(&span.content);
        }
    }
    Ok(output)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct WorkflowWindow {
    pub(in crate::tui) groups: BTreeMap<usize, GroupSummary>,
    pub(in crate::tui) size: u64,
    pub(in crate::tui) extent: (usize, usize),
    pub(in crate::tui) remote_change: Option<usize>,
    pub(in crate::tui) earlier_header: Option<(usize, FoldId)>,
    pub(in crate::tui) later_header: Option<(usize, FoldId)>,
    pub(in crate::tui) previous: Option<usize>,
    pub(in crate::tui) next: Option<usize>,
    pub(in crate::tui) explicit: bool,
    pub(in crate::tui) before_part: bool,
    pub(in crate::tui) after_part: bool,
}

impl TranscriptFoldState {
    fn for_workflow(&self) -> Self {
        let mut state = self.clone();
        state.workflow = true;
        state
    }
}

impl TranscriptIndex {
    fn workflow_window(
        &self,
        activity: &ActivityIndex,
        folds: &TranscriptFoldState,
        size: u64,
        omitted: &mut BTreeSet<usize>,
    ) -> (Section, WorkflowWindow) {
        for (summary, calls) in &activity.groups {
            if !folds.is_expanded(FoldId::Group(summary.first)) {
                for offset in calls.iter().skip(1) {
                    omitted.insert(self.offsets.binary_search(offset).unwrap());
                }
            }
        }
        // Start with neighboring budgets. The renderer can request more once
        // it knows which records produced rows and how far they wrapped.
        let packed;
        let budgets = if omitted.is_empty() {
            &self.sections
        } else {
            packed = self.pack_sections(omitted).0;
            &packed
        };
        let locate = |offset| {
            budgets
                .partition_point(|s| self.offsets[s.records.end - 1] < offset)
                .min(budgets.len() - 1)
        };
        let mut center = folds.section.unwrap_or(usize::MAX).min(budgets.len() - 1);
        let overlap = folds.overlap.filter(|_| folds.seen_size == Some(size));
        if let Some(id) = folds.header_jump {
            center = locate(id.offset());
        } else if folds.overlap.is_some() && overlap.is_none() && folds.anchor.is_none() {
            // A following viewport may have grown backwards to fill its height.
            center = budgets.len() - 1;
        } else if overlap.is_none()
            && let Some((id, _)) = folds.anchor
        {
            let anchored = locate(id.offset());
            // Keep an intentional overlapping shift or a specific part of the
            // same answer. A repacked section number alone cannot locate a row.
            let overlaps = center.abs_diff(anchored) == 1
                && budgets[center].part.is_none()
                && budgets[anchored].part.is_none();
            if !overlaps && budgets[center].records != budgets[anchored].records {
                center = anchored;
            }
        }
        let mut left = center;
        let mut right = center;
        let mut section = budgets[center].clone();
        if section.part.is_none() {
            if left > 0 && budgets[left - 1].part.is_none() {
                left -= 1;
            }
            if right + 1 < budgets.len() && budgets[right + 1].part.is_none() {
                right += 1;
            }
            if let Some(offset) = overlap {
                let keep = locate(offset);
                left = left.min(keep);
                right = right.max(keep);
            }
            section.records = budgets[left].records.start..budgets[right].records.end;
        }
        let first = self.offsets[section.records.start];
        let last = self.offsets[section.records.end - 1];
        let mut visible = BTreeMap::new();
        let mut earlier_header = None;
        let mut later_header = None;
        for (summary, calls) in &activity.groups {
            let open = folds.is_expanded(FoldId::Group(summary.first));
            if summary.first < first {
                let id = if open {
                    FoldId::Call(calls[calls.partition_point(|&o| o < first) - 1])
                } else {
                    FoldId::Group(summary.first)
                };
                earlier_header = Some((locate(id.offset()), id));
            }
            if later_header.is_none() {
                if summary.first > last {
                    later_header = Some((locate(summary.first), FoldId::Group(summary.first)));
                } else if open
                    && let Some(&offset) = calls.get(calls.partition_point(|&o| o <= last))
                {
                    later_header = Some((locate(offset), FoldId::Call(offset)));
                }
            }
            if let Some(&offset) = calls.get(calls.partition_point(|&o| o < first))
                && offset <= last
                && !omitted.contains(&self.offsets.binary_search(&offset).unwrap())
            {
                let mut summary = summary.clone();
                if open {
                    for &call in &calls[calls.partition_point(|&o| o < first)
                        ..calls.partition_point(|&o| o <= last)]
                    {
                        if activity.interrupted.contains(&call) {
                            summary.interrupted.insert(call);
                        }
                        if let Some(&approval) = activity.approvals.get(&call)
                            && !section.records.contains(&approval)
                        {
                            summary
                                .approvals
                                .insert(call, self.events[approval].clone().into());
                        }
                    }
                }
                visible.insert(offset, summary);
            }
        }
        let reviews = &activity.reviews;
        if let Some(&offset) = reviews[..reviews.partition_point(|&o| o < first)].last()
            && earlier_header.is_none_or(|(_, id)| id.offset() < offset)
        {
            earlier_header = Some((locate(offset), FoldId::Call(offset)));
        }
        if let Some(&offset) = reviews.get(reviews.partition_point(|&o| o <= last))
            && later_header.is_none_or(|(_, id)| id.offset() > offset)
        {
            later_header = Some((locate(offset), FoldId::Call(offset)));
        }
        let before = left.checked_sub(1);
        let after = (right + 1 < budgets.len()).then_some(right + 1);
        let explicit = section.part.is_some();
        let before_part = before.is_some_and(|i| budgets[i].part.is_some());
        let after_part = after.is_some_and(|i| budgets[i].part.is_some());
        // A late update belongs where its call is displayed, regardless of
        // the physical position of the update in the appended bytes.
        let remote_change = folds
            .seen_size
            .filter(|&n| n < size && after.is_some())
            .and_then(|n| {
                let start = self.offsets.partition_point(|&o| o < n as usize);
                self.owners[start..]
                    .iter()
                    .copied()
                    .filter(|&i| i >= section.records.end && i < self.events.len())
                    .filter(|&i| !hidden_initialization(&self.events[i]))
                    .map(|i| {
                        let offset = self.offsets[i];
                        if omitted.contains(&i) {
                            let group = activity.groups.partition_point(|(s, _)| s.first <= offset);
                            activity.groups[group - 1].0.first
                        } else {
                            offset
                        }
                    })
                    .filter(|&offset| offset > last)
                    .max()
            });
        // Sparse windows can cover many budgets. Keep header-only hidden
        // records out of the resident event buffer.
        omitted.extend(
            section
                .records
                .clone()
                .filter(|&i| hidden_initialization(&self.events[i])),
        );
        let window = WorkflowWindow {
            groups: visible,
            size,
            extent: (first, last),
            remote_change,
            earlier_header,
            later_header,
            previous: before,
            next: after,
            explicit,
            before_part,
            after_part,
        };
        (section, window)
    }
}

pub(super) fn read_step_history(
    path: &Utf8Path,
    boundary: u64,
    folds: &TranscriptFoldState,
) -> Result<SemanticTranscriptSource, String> {
    if let Some(history) = indexed_history(path, &folds.for_workflow(), false, Some(boundary))
        .map_err(|e| format!("{e:#}"))?
    {
        return Ok(history);
    }
    recover_step_history(path, boundary)
}

pub(super) fn recover_step_history(
    path: &Utf8Path,
    boundary: u64,
) -> Result<SemanticTranscriptSource, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(boundary).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    let mut source = semantic_transcript_content(&bytes, "", 0, 0)
        .ok_or_else(|| TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned())?;
    if bytes.len() as u64 != boundary {
        source.warning = Some(TRANSCRIPT_RECORD_OMISSION_WARNING.into());
    }
    Ok(source)
}

pub(in crate::tui) fn indexed_history(
    path: &Utf8Path,
    folds: &TranscriptFoldState,
    copying: bool,
    boundary: Option<u64>,
) -> anyhow::Result<Option<SemanticTranscriptSource>> {
    indexed_history_at(path, folds, copying, boundary, 0)
}

pub(in crate::tui) fn indexed_history_at(
    path: &Utf8Path,
    folds: &TranscriptFoldState,
    copying: bool,
    boundary: Option<u64>,
    base: usize,
) -> anyhow::Result<Option<SemanticTranscriptSource>> {
    indexed_session_history(path, folds, copying, boundary, base, None)
}

pub(in crate::tui) fn indexed_session_history(
    path: &Utf8Path,
    folds: &TranscriptFoldState,
    copying: bool,
    boundary: Option<u64>,
    base: usize,
    session: Option<&InteractiveSessionRecord>,
) -> anyhow::Result<Option<SemanticTranscriptSource>> {
    let file = fs::File::open(path)?;
    let size = boundary.unwrap_or(file.metadata()?.len());
    // Ordinary artifacts can be arbitrarily large single lines. Only
    // attempt a header scan for a transcript starting at offset zero.
    const PREFIX: &[u8] = b"<!-- forgra:transcript-";
    let mut prefix = [0; PREFIX.len()];
    if size < PREFIX.len() as u64 {
        return Ok(None);
    }
    (&file).read_exact(&mut prefix)?;
    if prefix != PREFIX {
        return Ok(None);
    }
    let shared = IndexedFile::open(&file, path, size)?;
    let full = &shared.index;
    if full.events.is_empty() {
        return Ok(None);
    }
    let damaged = full.damaged
        || full
            .bodies
            .last()
            .is_some_and(|b| size.saturating_sub(b.end) > 1);
    let warning = damaged.then(|| TRANSCRIPT_RECORD_OMISSION_WARNING.to_owned());
    let mut reader = BufReader::new(file);
    let mut page_counts = BTreeMap::new();
    let fork = transcript::is_fork_boundary(&full.events[0], "forgra/fork");
    let hidden_end = if fork && !copying && !folds.is_expanded(FoldId::Call(base)) {
        full.events
            .iter()
            .position(|e| transcript::is_fork_boundary(e, "forgra/fork-end"))
            .unwrap_or(0)
    } else {
        0
    };
    let mut window = None;
    let mut omitted = BTreeSet::new();
    let Section {
        records: range,
        part: answer_part,
    } = if copying {
        Section {
            records: 0..full.events.len(),
            part: None,
        }
    } else if folds.workflow {
        let groups = shared.activity[usize::from(folds.turn_ended)]
            .get_or_init(|| workflow_groups(&full.events, &full.offsets, folds.turn_ended));
        let (section, extent) = full.workflow_window(groups, folds, size, &mut omitted);
        window = Some(extent);
        section
    } else {
        let first = full
            .sections
            .partition_point(|s| s.records.end <= hidden_end);
        let visible = &full.sections[first..];
        let last = visible.len() - 1;
        if last > 0 {
            page_counts.insert(usize::MAX, last + 1);
        }
        let mut section = visible[folds.section.unwrap_or(last).min(last)].clone();
        section.records.start = section.records.start.max(hidden_end);
        section
    };
    let previous_prompt = full.events[..range.start]
        .iter()
        .rposition(|e| native_prompt_text(e).is_some());
    let preceding_prompt = previous_prompt
        .and_then(|i| full.events[i].item_id())
        .map(str::to_owned);
    let mut preceding_bytes = (previous_prompt.map_or(0, |i| i + 1)..range.start)
        .filter(|&i| !is_steering_event(&full.events[i]))
        .map(|i| full.body_len(i).max(1))
        .sum::<usize>();
    let mut continues =
        range.end < full.events.len() && native_prompt_text(&full.events[range.end]).is_none();
    if let Some(part) = answer_part {
        // Only Ask logs use nonzero base offsets.
        let save_tail = base != 0
            && part.number.get() == part.count
            && range.end == full.events.len()
            && matches!(full.events[range.start], TranscriptEvent::Agent { .. });
        let (text, selected) = shared.answer_window(&mut reader, range.clone(), part, save_tail)?;
        if boundary.is_none() && contains_terminal_controls(text.as_bytes()) {
            return Ok(None);
        }
        let prefix = &full.stream_bytes;
        let first = prefix.partition_point(|&n| n <= selected.start) - 1;
        let mut span = SteeringSpan::default();
        let references: Vec<_> = full
            .owners
            .iter()
            .enumerate()
            .filter_map(|(i, owner)| {
                (range.contains(owner) && image_history::reference(&full.events[i]).is_some())
                    .then_some(i)
            })
            .collect();
        continues |= selected.end < prefix[range.end];
        for i in range.clone() {
            // Every page needs the message's references, even when the
            // physical records follow the last chunk. Charge steering units
            // only on the page that actually contains those records.
            if prefix[i] >= selected.end && selected.end < prefix[range.end] {
                continue;
            }
            if prefix[i + 1] == prefix[i] {
                let units = full.body_len(i).max(1);
                if prefix[i] < selected.start {
                    preceding_bytes += units;
                } else if crate::tui::image_history::reference(&full.events[i]).is_none() {
                    span.skip(units);
                }
            } else {
                let left = selected.start.clamp(prefix[i], prefix[i + 1]);
                preceding_bytes += left - prefix[i];
                span.len += prefix[i + 1].min(selected.end) - left;
            }
        }
        anyhow::ensure!(
            boundary.is_some() || reader.get_ref().metadata()?.len() == size,
            "transcript changed during load, retry"
        );
        let mut event = full.events[first].clone();
        *event.body_mut() = span.sanitize(&text);
        let mut events = vec![event];
        let mut body_lengths = vec![span];
        let mut event_offsets = vec![base + full.offsets[first]];
        for i in references {
            events.push(full.events[i].clone());
            event_offsets.push(base + full.offsets[i]);
            body_lengths.push(SteeringSpan {
                len: usize::from(range.contains(&i) && selected.end == prefix[range.end]),
                ..Default::default()
            });
        }
        if fork && hidden_end == 0 {
            events.insert(0, full.events[0].clone());
            body_lengths.insert(0, SteeringSpan::default());
            event_offsets.insert(0, base);
        }
        return Ok(Some(SemanticTranscriptSource {
            window,
            includes_ask_answer: false,
            answer_part,
            preceding_prompt,
            preceding_bytes,
            continues,
            body_lengths,
            page_counts,
            event_offsets,
            indexes: vec![shared],
            events,
            terminal_bytes: None,
            warning,
        }));
    }
    let mut index = TranscriptIndex::default();
    let resolved = resolved_questions(&full.events);
    let later_turn = full.events[range.end..]
        .iter()
        .any(|e| native_prompt_text(e).is_some());
    for (i, &owner) in full.owners.iter().enumerate() {
        if range.contains(&owner) && !omitted.contains(&owner) {
            let source = full.corrections.get(&i).copied().flatten().unwrap_or(i);
            index.events.push(full.events[source].clone());
            index.offsets.push(full.offsets[i]);
            index.bodies.push(full.bodies[source].clone());
        }
    }
    let mut remaining = COPY_LIMIT;
    let mut charge = |bytes: u64| -> anyhow::Result<()> {
        if copying {
            remaining = remaining
                .checked_sub(usize::try_from(bytes)?)
                .context("transcript copy exceeds 16 MiB")?;
        }
        Ok(())
    };
    let terminal_candidate =
        boundary.is_none() && !copying && index.events.iter().all(is_terminal_record);
    for i in 0..index.events.len() {
        if transcript_message(&index.events[i]) {
            if full.redacted.contains(&index.offsets[i]) {
                *index.events[i].body_mut() = "[REDACTED]".into();
                continue;
            }
            if matches!(&index.events[i], TranscriptEvent::ToolCall { method, item_id: Some(id), status: Some(state), .. }
                if method == crate::user_questions::EXCHANGE && state == "pending" && resolved.contains(id))
            {
                if index.body_len(i) != 0 {
                    index.load(&shared, i, &mut reader, copying)?;
                }
                if let TranscriptEvent::ToolCall { status, .. } = &mut index.events[i] {
                    *status = Some("resolved".into());
                }
                continue;
            }
            let body = &index.bodies[i];
            charge(body.end - body.start)?;
            if matches!(index.events[i], TranscriptEvent::ToolCall { .. }) {
                charge(body.start - index.offsets[i] as u64)?;
            }
            let controls = index.load(&shared, i, &mut reader, copying)?;
            if later_turn
                && let TranscriptEvent::ToolCall { method, status, .. } = &mut index.events[i]
                && method == crate::user_questions::EXCHANGE
                && status.as_deref() == Some("pending")
            {
                // Keep pending retry metadata intact when the next prompt is off-page.
                *status = Some("interrupted".into());
            }
            if terminal_candidate && controls {
                // Preserve the bounded raw bytes for the terminal emulator.
                return Ok(None);
            }
        }
    }
    if let Some(record) = session {
        crate::tui::codex_session::project_saved_commands(record, &mut index.events);
    }
    let offsets = index
        .offsets
        .iter()
        .map(|offset| base + offset)
        .collect::<Vec<_>>();
    let mut display = folds.clone();
    display.groups = window
        .as_ref()
        .map(|w| w.groups.clone())
        .unwrap_or_default();
    let mut expanded = expanded_records(&index.events, &offsets, &display);
    // An approval is a message at its own position and also supplies details
    // to a call. Page an offscreen approval with that call, without emitting
    // a second copy of the message in this window.
    let mut approval_details = Vec::new();
    if let Some(window) = &mut window {
        let activity = shared.activity[usize::from(folds.turn_ended)]
            .get()
            .unwrap();
        for group in window.groups.values_mut() {
            for (call, approval) in &mut group.approvals {
                let Ok(slot) = expanded.binary_search_by_key(call, |(offset, _)| *offset) else {
                    continue;
                };
                let i = activity.approvals[call];
                let detail = index.events.len();
                index.events.push(full.events[i].clone());
                index.offsets.push(full.offsets[i]);
                index.bodies.push(full.bodies[i].clone());
                expanded[slot].1.insert(0, detail);
                approval_details.push((approval, detail));
            }
        }
    }
    // Bound the combined working set, even with every call expanded.
    // Deferred calls keep their headers and load as scrolling reaches them.
    let focus = folds
        .pages
        .get(&usize::MAX)
        .copied()
        .or(match folds.selected {
            Some(FoldId::Call(id)) => Some(id),
            _ => None,
        });
    let mut detail = 0;
    let mut used = 0;
    let mut selected_window = 0;
    let mut windows = Vec::new();
    for (call, records) in &expanded {
        let bytes = records
            .iter()
            .map(|&i| {
                let body = &index.bodies[i];
                (body.end - index.offsets[i] as u64).min(CHUNK_BYTES as u64) as usize
            })
            .sum::<usize>()
            .min(CHUNK_BYTES);
        if used + bytes > CHUNK_BYTES {
            detail += 1;
            used = 0;
        }
        used += bytes;
        if Some(*call) == focus {
            selected_window = detail;
        }
        windows.push(detail);
    }
    for ((call, records), window) in expanded.into_iter().zip(windows) {
        if !copying && window != selected_window {
            page_counts.insert(
                call,
                if window < selected_window {
                    DEFERRED_BEFORE
                } else {
                    DEFERRED_AFTER
                },
            );
            continue;
        }
        // Load parameter headers independently of result bodies. Oversized
        // parameters occupy their own pages before the first output page.
        let mut charged_command = false;
        let mut parameters = Vec::new();
        for &i in &records {
            if copying {
                break;
            }
            if (i < offsets.len() && transcript_message(&index.events[i]))
                || matches!(&index.events[i], TranscriptEvent::ToolOutput {method: Some(m),..} if m=="item/commandExecution/approved")
            {
                continue;
            }
            if let Some(ranges) = full.parameters.get(&index.offsets[i]) {
                parameters.extend(ranges.iter().map(|range| (i, range.clone())));
            } else if matches!(index.events[i], TranscriptEvent::ToolCall { .. })
                || full.long_commands.contains_key(&index.offsets[i])
            {
                let body = index.bodies[i].clone();
                index.bodies[i].end = body.start;
                index.load(&shared, i, &mut reader, false)?;
                index.bodies[i] = body;
            }
        }
        let length = records
            .iter()
            .map(|&i| index.bodies[i].end - index.bodies[i].start)
            .sum::<u64>();
        let parameter_pages = parameters
            .iter()
            .map(|(_, range)| ((range.end - range.start) as usize).div_ceil(CHUNK_BYTES))
            .sum::<usize>();
        let pages = parameter_pages + usize::try_from(length.div_ceil(CHUNK_BYTES as u64))?;
        let mut page = 0;
        if !copying && pages > 1 {
            page_counts.insert(call, pages);
            page = folds.pages.get(&call).copied().unwrap_or(0).min(pages - 1);
        }
        if page < parameter_pages {
            for (i, range) in parameters {
                let count = ((range.end - range.start) as usize).div_ceil(CHUNK_BYTES);
                if page < count {
                    let start = range.start + (page * CHUNK_BYTES) as u64;
                    let end = (start + CHUNK_BYTES as u64).min(range.end);
                    let text = shared.read_window(&mut reader, range, start, end)?;
                    *index.events[i].body_mut() = sanitize_plain_text(&text);
                    break;
                }
                page -= count;
            }
            continue;
        }
        let mut skip = (page - parameter_pages) as u64 * CHUNK_BYTES as u64;
        let mut wanted = CHUNK_BYTES as u64;
        for i in records {
            let body = index.bodies[i].clone();
            let len = body.end - body.start;
            if copying {
                if matches!(&index.events[i], TranscriptEvent::ToolOutput {method:Some(m),..} if m=="item/commandExecution/approved")
                {
                    continue;
                }
                charge(len)?;
                if matches!(index.events[i], TranscriptEvent::ToolCall { .. }) {
                    charge(body.start - index.offsets[i] as u64)?;
                } else if let Some(command) = index.events[i].command() {
                    if charged_command {
                        if let TranscriptEvent::ToolOutput { command, .. } = &mut index.events[i] {
                            *command = None;
                        }
                    } else {
                        charge(
                            full.long_commands
                                .get(&index.offsets[i])
                                .copied()
                                .unwrap_or(command.len()) as u64,
                        )?;
                        charged_command = true;
                    }
                }
                index.load(&shared, i, &mut reader, true)?;
                // Each output line is indented by nine bytes in Copy.
                let lines = index.events[i]
                    .body()
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count();
                charge(9 * lines as u64)?;
                continue;
            }
            if len <= skip {
                skip -= len;
                continue;
            }
            let start = body.start + skip;
            let end = (start + wanted).min(body.end);
            let text = shared.read_window(&mut reader, body, start, end)?;
            *index.events[i].body_mut() = sanitize_plain_text(&text);
            wanted -= end - start;
            skip = 0;
            if wanted == 0 {
                break;
            }
        }
    }
    anyhow::ensure!(
        boundary.is_some() || reader.get_ref().metadata()?.len() == size,
        "transcript changed during load, retry"
    );
    let mut events: Vec<TranscriptEvent> = Vec::new();
    let mut event_offsets = Vec::new();
    let mut body_lengths: Vec<SteeringSpan> = Vec::new();
    for (approval, detail) in approval_details {
        *approval = index.events[detail].clone().into();
    }
    let mut records = index.events.into_iter().zip(offsets);
    let mut gap = false;
    // Match the physical selection above, including earlier receipts
    // inherited by a revision in this window.
    for (i, &owner) in full.owners.iter().enumerate() {
        gap |= full.gaps.contains(&i);
        if !range.contains(&owner) || omitted.contains(&owner) {
            // Updates shown on an earlier page consume steering positions
            // here, where they occurred in the physical stream.
            if range.contains(&i) {
                if let Some(span) = body_lengths.last_mut() {
                    span.skip(full.body_len(i).max(1));
                } else {
                    preceding_bytes += full.body_len(i).max(1);
                }
            }
            continue;
        }
        let (event, offset) = records.next().unwrap();
        let streamed = streamed_message(&event);
        if let Some(last) = events.last_mut()
            && !gap
            && (streamed || owner != i)
            && last.coalesces_with(&event)
            && !matches!(&event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == "acp/tool" || m=="acp/tool/edit")
        {
            last.push_body(event.body());
        } else {
            body_lengths.push(SteeringSpan::default());
            events.push(event);
            event_offsets.push(offset);
        }
        gap = false;
        if range.contains(&i) {
            let span = body_lengths.last_mut().unwrap();
            if streamed && full.body_len(i) == 0 {
                span.skip(1);
            } else {
                span.len += full.body_len(i).max(1);
            }
        }
    }
    if fork
        && range.start > 0
        && (range.start == hidden_end || (hidden_end == 0 && folds.is_expanded(FoldId::Call(base))))
    {
        events.insert(0, full.events[0].clone());
        event_offsets.insert(0, base);
        body_lengths.insert(0, SteeringSpan::default());
    }
    for (event, span) in events.iter_mut().zip(&mut body_lengths) {
        if streamed_message(event) {
            *event.body_mut() = span.sanitize(event.body());
        }
    }
    Ok(Some(SemanticTranscriptSource {
        window,
        includes_ask_answer: false,
        answer_part,
        preceding_prompt,
        preceding_bytes,
        continues,
        body_lengths,
        page_counts,
        indexes: vec![shared],
        events,
        event_offsets,
        terminal_bytes: None,
        warning,
    }))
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
            |source| TranscriptAwareContent::Semantic(Box::new(source)),
        );
    TranscriptAwareRead {
        content,
        total_size,
        read_size,
        truncated: tail_start != 0,
        header_probe,
    }
}

fn is_terminal_record(event: &TranscriptEvent) -> bool {
    match event {
        TranscriptEvent::Agent { .. } => true,
        TranscriptEvent::ToolOutput { method, .. } => method.as_deref() == Some("harness/stderr"),
        TranscriptEvent::ToolCall { .. } => false,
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
    if decoded.is_none() && !header_has_semantic {
        return None;
    }

    let mut decoded = decoded.unwrap_or_default();
    decoded.had_omissions |= incomplete_character;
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

    // A terminal escape sequence can span stdout and stderr records. Keep
    // the original payload for the terminal parser only, before sanitizing
    // the semantic events used for copying and Markdown previews.
    let terminal_bytes = (!decoded.had_omissions
        && decoded.events.iter().all(is_terminal_record)
        && decoded
            .events
            .iter()
            .any(|event| contains_terminal_controls(event.body().as_bytes())))
    .then(|| {
        decoded
            .events
            .iter()
            .flat_map(|event| event.body().bytes())
            .collect()
    });

    for event in &mut decoded.events {
        *event.body_mut() = sanitize_plain_text(event.body());
    }
    Some(SemanticTranscriptSource {
        window: None,
        includes_ask_answer: false,
        answer_part: None,
        preceding_prompt: None,
        preceding_bytes: 0,
        continues: false,
        body_lengths: Vec::new(),
        page_counts: Default::default(),
        indexes: Vec::new(),
        events: decoded.events,
        event_offsets: decoded.event_offsets,
        terminal_bytes,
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

#[cfg(test)]
mod tests {
    use crate::artifacts::encode_transcript_event;
    use crate::test_support::temp_utf8_dir;

    use super::*;

    fn notice(body: &str) -> String {
        encode_transcript_event(&TranscriptEvent::tool_output(
            Some("warning".into()),
            None,
            body,
        ))
        .unwrap()
    }

    #[test]
    fn copy_reply_physical_ranges_and_integrity() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let encode = |event| encode_transcript_event(&event).unwrap();
        let prompt = encode(codex_session_prompt_marker_event(7, "ask").unwrap());
        let text = "  **Hello**\r\n~~~\n<!-- forgra:transcript-v3 -->\n~~~  \n";
        let mut log = prompt.clone() + &encode(TranscriptEvent::agent("previous"));
        log += &encode(TranscriptEvent::agent(&text[..5]));
        log += &notice(&"ignored".repeat(50000));
        log += &encode(TranscriptEvent::agent(&text[5..]));
        let boundary = log.len() as u64;
        use sha2::{Digest, Sha256};
        let marker = ReplyMarker::Message {
            boundary,
            source: ReplySource::Agent {},
            proposal: false,
            bytes: text.len(),
            digest: Sha256::digest(text).into(),
        };
        let read = |h, m| read_reply(&path, 7, h, false, m, None);
        fs::write(&path, &log).unwrap();
        assert!(read(InteractiveHarness::OpenCode, None).is_err());
        fs::write(&path, log.clone() + &prompt).unwrap();
        for h in [
            InteractiveHarness::Antigravity,
            InteractiveHarness::OpenCode,
        ] {
            assert_eq!(read(h, Some(&marker)).unwrap(), (false, text.to_owned()));
        }
        assert!(read(InteractiveHarness::Muse, Some(&marker)).is_err());
        for damaged in [
            log.replace("ello", "allo"),
            log[..log.len() - 1].to_string(),
        ] {
            fs::write(&path, damaged).unwrap();
            assert!(read(InteractiveHarness::OpenCode, Some(&marker)).is_err());
        }
        let mut invalid = log.into_bytes();
        invalid[boundary as usize - 2] = 255;
        fs::write(&path, invalid).unwrap();
        assert!(read(InteractiveHarness::OpenCode, Some(&marker)).is_err());
    }

    #[test]
    fn copy_reply_plan_and_assistant_revisions() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let encode = |event| encode_transcript_event(&event).unwrap();
        let prompt = encode(codex_session_prompt_marker_event(1, "ask").unwrap());
        for method in [
            codex_session::PLAN_STREAM,
            crate::codex_semantic::ASSISTANT_MESSAGE,
        ] {
            let event = |rev: &str, text: &str| {
                encode(
                    TranscriptEvent::tool_output(Some(method.into()), None, text)
                        .with_item_id(Some("key".into()))
                        .with_status(Some(rev.into())),
                )
            };
            let mut log = prompt.clone() + &event("0", "discard") + &event("1", "  final");
            for _ in 0..300 {
                log += &notice("tool");
            }
            log += &event("1", "!  ");
            fs::write(&path, log).unwrap();
            let plan = method == codex_session::PLAN_STREAM;
            assert_eq!(
                read_reply(&path, 1, InteractiveHarness::Codex, true, None, None).unwrap(),
                (plan, if plan { "final!" } else { "  final!  " }.into())
            );
        }
        fs::write(
            &path,
            prompt
                + &encode(TranscriptEvent::agent(
                    "intro <proposed_plan> # Plan </proposed_plan>",
                )),
        )
        .unwrap();
        assert_eq!(
            read_reply(&path, 1, InteractiveHarness::Muse, true, None, None).unwrap(),
            (true, "# Plan".into())
        );
    }

    #[test]
    fn copy_reply_legacy_interview_requires_a_final_continuation() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let read = || read_reply(&path, 1, InteractiveHarness::Codex, false, None, None);
        let encode = |event| encode_transcript_event(&event).unwrap();
        let message = |id: &str, revision: &str, text: &str| {
            encode(
                TranscriptEvent::tool_output(
                    Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                    None,
                    text,
                )
                .with_item_id(Some(id.into()))
                .with_status(Some(revision.into())),
            )
        };
        let mut log = encode(codex_session_prompt_marker_event(1, "ask").unwrap())
            + &message("early", "0", "before")
            + &encode(exchange(
                &ExplainIdentity::new(false),
                "Which?",
                Some("one"),
                false,
            ));
        fs::write(&path, &log).unwrap();
        assert!(read().is_err());
        log += &message("final", "1", "after");
        fs::write(&path, &log).unwrap();
        assert_eq!(read().unwrap().1, "after");
        log += &message("final", "0", "old");
        log += &message("final", "1", "ambiguous");
        fs::write(&path, log).unwrap();
        assert!(read().is_err());
    }

    #[test]
    fn copy_reply_size_limit() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        for n in [COPY_LIMIT, COPY_LIMIT + 1] {
            let mut log =
                encode_transcript_event(&codex_session_prompt_marker_event(7, "ask").unwrap())
                    .unwrap();
            log += &encode_transcript_event(&TranscriptEvent::agent("x".repeat(n))).unwrap();
            fs::write(&path, log).unwrap();
            let result = read_reply(&path, 7, InteractiveHarness::Muse, false, None, None);
            if n == COPY_LIMIT {
                assert_eq!(result.unwrap().1.len(), n);
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn workflow_transcript_sparse_windows_scroll_by_visible_message_rows() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let hidden = encode_transcript_event(&TranscriptEvent::tool_output(
            Some("initialize".into()),
            None,
            "",
        ))
        .unwrap()
        .repeat(SECTION_ITEMS - 1);
        let data: String = (0..12)
            .map(|i| notice(&format!("row {i}")) + &hidden)
            .collect();
        fs::write(&path, &data).unwrap();
        let mut folds = TranscriptFoldState::default().for_workflow();
        let mut current = None;
        let mut scroll = |delta: isize, height: usize| {
            folds.movement.shift(delta, delta.unsigned_abs());
            for _ in 0..15 {
                let history = read_step_history(&path, data.len() as u64, &folds).unwrap();
                assert!(history.events.len() <= 12);
                let mut render = render_semantic_at(
                    &history.events,
                    &folds,
                    ThemePalette::default(),
                    Default::default(),
                    |i| history.event_offsets[i],
                );
                let (text, _) = wrap_calls(
                    &render.text,
                    &[],
                    &[],
                    80,
                    &mut [],
                    &mut [],
                    &mut render.positions,
                );
                let old = (folds.section, folds.overlap);
                let max = text.lines.len().saturating_sub(height);
                current = folds.position_workflow(
                    history.window.as_ref().unwrap(),
                    &render.positions,
                    DetailPages {
                        headers: &[],
                        calls: &[],
                        counts: &history.page_counts,
                        height,
                    },
                    current,
                    max,
                    false,
                );
                if old == (folds.section, folds.overlap) {
                    assert!(!folds.movement.pending());
                    let top = current.unwrap_or(max);
                    return text.lines[top..top + height]
                        .iter()
                        .map(Line::to_string)
                        .collect::<Vec<_>>();
                }
            }
            panic!("window did not advance for {delta} at height {height}");
        };
        assert_eq!(scroll(0, 9)[0], "row 7");
        assert_eq!(scroll(-1, 9)[..2], ["", "row 7"]);
        assert_eq!(scroll(-1, 9)[0], "row 6");
        assert_eq!(scroll(-11, 9)[..2], ["", "row 1"]);
        assert_eq!(scroll(9, 9)[0], "row 5");
        assert_eq!(scroll(4, 9)[8], "row 11");
        assert_eq!(scroll(-22, 1)[0], "row 0");
        assert_eq!(scroll(22, 1)[0], "row 11");
    }

    #[test]
    fn workflow_transcript_distant_approval_turn_end_and_review_headers() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let approval = encode_transcript_event(
            &TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".into()),
                serde_json::json!({"reason": "from approval"}),
                "approved body",
            )
            .with_command(Some("cargo check".into()))
            .with_item_id(Some("cmd".into())),
        )
        .unwrap();
        let call = encode_transcript_event(
            &TranscriptEvent::tool_output(
                Some("item/started".into()),
                Some("command".into()),
                "call body",
            )
            .with_item_id(Some("cmd".into()))
            .with_status(Some("running".into())),
        )
        .unwrap();
        let review = |key: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(
                    Some("item/autoApprovalReview/completed".into()),
                    None,
                    "review\nwhy",
                )
                .with_item_id(Some(key.into())),
            )
            .unwrap()
        };
        let filler = notice("space").repeat(SECTION_ITEMS * 3);
        let mut data = approval;
        let earlier = data.len();
        data += &(review("first") + &filler);
        let id = data.len();
        data += &(call + &filler);
        let later = data.len();
        data += &review("last");
        let boundary = data.len() as u64;
        data += &encode_transcript_event(&TranscriptEvent::tool_output(
            Some("turn/completed".into()),
            None,
            "done",
        ))
        .unwrap();
        fs::write(&path, &data).unwrap();
        let mut folds = TranscriptFoldState::default().for_workflow();
        folds.toggle(FoldId::Group(id));
        folds.toggle(FoldId::Call(id));
        folds.anchor = Some((FoldId::Call(id), 0));
        for limit in [Some(boundary), Some(data.len() as u64), None] {
            let source = indexed_history(&path, &folds, false, limit)
                .unwrap()
                .unwrap();
            let window = source.window.unwrap();
            assert_eq!(window.earlier_header.unwrap().1, FoldId::Call(earlier));
            assert_eq!(window.later_header.unwrap().1, FoldId::Call(later));
            assert!(!source.event_offsets.contains(&0));
            folds.groups = window.groups;
            let rendered = render_semantic_at(
                &source.events,
                &folds,
                ThemePalette::default(),
                Default::default(),
                |i| source.event_offsets[i],
            );
            let text = rendered.text.to_string();
            assert!(text.contains("cargo check") && text.contains("from approval"));
            assert_eq!(text.matches("approved body").count(), 1);
            assert!(text.contains("call body"));
            assert_eq!(rendered.has_running_commands, limit == Some(boundary));
            assert_eq!(text.contains("interrupted"), limit != Some(boundary));
        }
    }

    #[test]
    fn workflow_transcript_revision_repacks_around_paused_record() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut messages = crate::codex_semantic::AssistantMessages::default();
        let mut revision = |text: String| {
            let params = serde_json::json!({"item":{"type":"agentMessage","id":"a","text":text}});
            messages
                .observe("item/completed", &params)
                .iter()
                .map(|event| encode_transcript_event(event).unwrap())
                .collect::<String>()
        };
        let mut data = revision("old".repeat(SECTION_BYTES));
        data.push_str(&notice("before").repeat(SECTION_ITEMS));
        let anchor = data.len();
        data.push_str(&notice("keep reading"));
        data.push_str(&notice("after").repeat(SECTION_ITEMS * 5));
        let boundary = data.len() as u64;
        data.push_str(&revision("replacement".into()));
        fs::write(&path, &data).unwrap();

        let mut folds = TranscriptFoldState::default().for_workflow();
        folds.section = Some(1);
        folds.anchor = Some((FoldId::Call(0), 0));
        let part = read_step_history(&path, boundary, &folds).unwrap();
        assert_eq!(part.answer_part.unwrap().number.get(), 2);

        folds.section = Some(7);
        folds.anchor = Some((FoldId::Call(anchor), 0));
        for limit in [Some(boundary), Some(data.len() as u64), None] {
            let source = indexed_history(&path, &folds, false, limit)
                .unwrap()
                .unwrap();
            assert!(source.event_offsets.contains(&anchor), "{limit:?}");
            assert!(source.events.len() <= SECTION_ITEMS * 3);
        }
    }

    #[test]
    fn workflow_transcript_overlapping_windows_keep_original_group() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut text = String::new();
        let mut offsets = Vec::new();
        for i in 0..1550 {
            offsets.push(text.len());
            text.push_str(
                &encode_transcript_event(
                    &TranscriptEvent::tool_output(
                        Some("acp/tool".into()),
                        Some(format!("task {i}")),
                        format!("result {i}"),
                    )
                    .with_item_id(Some(format!("id-{i}"))),
                )
                .unwrap(),
            );
        }
        fs::write(&path, &text).unwrap();
        let mut folds = TranscriptFoldState::default();
        let read =
            |f: &TranscriptFoldState| read_step_history(&path, text.len() as u64, f).unwrap();
        let collapsed = read(&folds);
        assert_eq!(
            collapsed.indexes[0]
                .body_reads
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        assert_eq!(collapsed.events.len(), 1);
        assert!(collapsed.events[0].body().is_empty());
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(offsets[900]));
        folds.section = Some(0);
        let mut visited = Vec::new();
        loop {
            let history = read(&folds);
            assert!(history.events.len() <= SECTION_ITEMS * 3);
            assert!(!history.page_counts.contains_key(&usize::MAX));
            let window = history.window.unwrap();
            assert_eq!(window.groups.values().next().unwrap().first, 0);
            if let Ok(i) = history.event_offsets.binary_search(&offsets[900]) {
                assert_eq!(history.events[i].body(), "result 900");
            }
            let count = visited.len();
            visited.extend(
                history
                    .event_offsets
                    .into_iter()
                    .filter(|&o| o >= offsets[count]),
            );
            if window.next.is_none() {
                break;
            }
            folds.section = window.next;
        }
        assert_eq!(visited, offsets);
        assert!(
            indexed_copy(&path, &folds, None)
                .unwrap()
                .contains("result 900")
        );
    }

    #[test]
    fn indexed_transcript_cross_section_command_and_append_share_details() {
        use std::io::Write;
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let call = |method: &str, body: &str, status: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), body)
                    .with_item_id(Some("cmd".into()))
                    .with_status(Some(status.into()))
                    .with_command(Some("cargo test".into())),
            )
            .unwrap()
        };
        let first = call("item/started", "initial", "running");
        let filler = notice("x");
        fs::write(&path, format!("{first}{}", filler.repeat(255))).unwrap();
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let old = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        folds.pin_section(&old.page_counts);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(
            file,
            "{}{}",
            call("item/completed", "final", "failed"),
            filler
        )
        .unwrap();
        let new = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(old.indexes[0].id, new.indexes[0].id);
        assert_eq!(new.events.last().unwrap().status(), Some("failed"));
        assert_eq!(new.events.last().unwrap().body(), "final");
        assert_eq!(
            new.indexes[0]
                .detail_reads
                .load(std::sync::atomic::Ordering::Relaxed),
            5
        );
        assert!(
            copy_folded_transcript(&path, &folds)
                .unwrap()
                .contains("initialfinal")
        );
        folds.section = Some(1);
        let tail = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(tail.events[0].body(), "x");
    }

    #[test]
    fn question_exchange_reflows_and_copies_across_history() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut id = ExplainIdentity::new(false);
        let pending = exchange(&id, "Which tests?", None, false);
        let answer = "Focused first.\n\n  测试 🎯 and a long line that wraps";
        let complete = exchange(&id, "Which tests?", Some(answer), false);
        assert!(
            complete
                .body()
                .starts_with("> **Model** Which tests?\n>\n> **You** Focused first.")
        );
        id.secret = true;
        let secret = exchange(&id, "Password?", Some("private-text"), false);
        assert!(
            !encode_transcript_event(&secret)
                .unwrap()
                .contains("private-text")
        );
        let events = [pending.clone(), TranscriptEvent::agent("Update"), complete];
        let encoded: String = events
            .iter()
            .map(|e| encode_transcript_event(e).unwrap())
            .collect();
        fs::write(&path, &encoded).unwrap();
        let folds = TranscriptFoldState::default();
        let saved = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        let expected = format!("Update\n\nModel Which tests?\nYou {answer}");
        assert_eq!(copy_folded_transcript(&path, &folds).unwrap(), expected);
        let narrow =
            super::super::transcript_replay::replay_at_width(&path, IconMode::Unicode, 0, 22);
        assert!(
            String::from_utf8(narrow.bytes)
                .unwrap()
                .replace("\r\n", "\n")
                .contains("│ Model \n│ Which tests?")
        );
        let replay = task_transcript_replay_render(&path, IconMode::Ascii, 0);
        assert!(
            String::from_utf8(replay.bytes)
                .unwrap()
                .contains("| Model  Which tests?")
        );
        #[cfg(feature = "tui-harness-tests")]
        let _guard = crate::tui::guarded_fs::forbid_io();
        for theme in crate::tui::config::THEME_INFOS {
            for width in [32, 33, 18, 80, 32] {
                for source in [events.as_slice(), &saved.events] {
                    let body = render_semantic_transcript_with_options(
                        source,
                        &folds,
                        (theme.palette)(),
                        SemanticTranscriptRenderOptions {
                            icon_mode: IconMode::Ascii,
                            ..Default::default()
                        },
                    )
                    .selectable_body(width);
                    assert!(body.rows.iter().skip(2).all(|r| r.text.starts_with("| ")));
                    assert_eq!(
                        body.rows[2].text.trim_end(),
                        if width < 33 {
                            "| Model"
                        } else {
                            "| Model  Which tests?"
                        }
                    );
                    let (anchor, focus) = body.select_all_positions().unwrap();
                    assert_eq!(
                        body.selected_text(SelectableTextRange { anchor, focus })
                            .unwrap(),
                        expected
                    );
                }
            }
        }
        for ended in [true, false] {
            let mut state = folds.clone();
            state.turn_ended = ended;
            let rendered = render_semantic_transcript(
                std::slice::from_ref(&pending),
                &state,
                ThemePalette::default(),
            );
            assert!(rendered.text.to_string().contains(if ended {
                "No answer recorded"
            } else {
                "Waiting for your answer"
            }));
        }
    }

    #[test]
    fn question_exchange_keeps_interrupted_status_across_turns_and_sections() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let pending = || exchange(&ExplainIdentity::new(false), "Choose?", None, false);
        let events = [
            pending(),
            transcript::codex_session_prompt_marker_event(2, "Next").unwrap(),
            pending(),
        ];
        let mut folds = TranscriptFoldState::default();
        let text = render_semantic_transcript(&events, &folds, ThemePalette::default())
            .text
            .to_string();
        assert_eq!(text.matches("No answer recorded").count(), 1);
        assert_eq!(text.matches("Waiting for your answer").count(), 1);
        let encode = |i: usize| encode_transcript_event(&events[i]).unwrap();
        fs::write(
            &path,
            encode(0) + &notice("working").repeat(SECTION_ITEMS - 1) + &encode(1) + &encode(2),
        )
        .unwrap();
        folds.section = Some(0);
        let page = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        let text = render_semantic_transcript(&page.events, &folds, ThemePalette::default())
            .text
            .to_string();
        assert!(text.contains("No answer recorded"));
        assert!(!text.contains("Waiting for your answer"));
    }

    #[test]
    fn question_exchange_packs_legacy_plan_pair_at_section_boundary() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let question = TranscriptEvent::tool_output(
            Some(codex_session::ACP_PLAN_QUESTION.into()),
            None,
            "Scope?",
        );
        let answer = transcript::codex_session_answer_marker_event(1, "Tests").unwrap();
        let log = notice("working").repeat(SECTION_ITEMS - 1)
            + &encode_transcript_event(&question).unwrap()
            + &encode_transcript_event(&answer).unwrap()
            + &notice("tail");
        fs::write(&path, log).unwrap();
        let mut folds = TranscriptFoldState::default();
        let mut count = 0;
        for section in [0, 1] {
            folds.section = Some(section);
            let page = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            let copy = copy_history(&page, &folds, InteractiveHarness::Antigravity, None).unwrap();
            count += copy.matches("Model Scope?\nYou Tests").count();
        }
        assert_eq!(count, 1);
    }

    #[test]
    fn question_exchange_remaps_partial_selection_after_tab_and_pins_later_call() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let id = ExplainIdentity::new(false);
        let events = [exchange(&id, "Q?", Some("a\txyz"), false)];
        let mut folds = TranscriptFoldState::default();
        let render = render_semantic_transcript(&events, &folds, ThemePalette::default());
        let wide = render.clone().selectable_body(50);
        let narrow = render.selectable_body(20);
        let anchor = SelectableTextPosition { row: 1, column: 12 };
        let focus = SelectableTextPosition { row: 1, column: 14 };
        assert_eq!(
            wide.selected_text(SelectableTextRange { anchor, focus })
                .unwrap(),
            "xy"
        );
        let range = SelectableTextRange {
            anchor: narrow.remap_position(&wide, anchor).unwrap(),
            focus: narrow.remap_position(&wide, focus).unwrap(),
        };
        assert_eq!(narrow.selected_text(range).unwrap(), "xy");

        let events = [
            exchange(&id, "Q?", None, true),
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".into()),
                Some("command".into()),
                "output\nmore",
            )
            .with_item_id(Some("command".into()))
            .with_command(Some("cargo test".into())),
        ];
        folds.toggle(FoldId::Group(1));
        folds.toggle(FoldId::Call(1));
        let render = render_semantic_transcript(&events, &folds, ThemePalette::default());
        let header = render
            .header_lines
            .iter()
            .find(|(_, id)| *id == FoldId::Call(1))
            .unwrap()
            .0;
        let body = render.selectable_body(80);
        let row = body.rows_for_exact_line(header)[0];
        assert!(body.rows[row].text.contains("cargo test"));
        assert_eq!(body.pinned_call_row(row + 1), Some(row));
    }

    #[test]
    fn question_exchange_resolves_across_sections_and_keeps_unrelated_pending() {
        use crate::user_questions::{ExplainIdentity, exchange};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let first = ExplainIdentity::new(true);
        let second = ExplainIdentity::new(true);
        let encode = |event| encode_transcript_event(&event).unwrap();
        let mut log = encode(exchange(&first, "Same?", None, false));
        log.push_str(&encode(exchange(&second, "Same?", None, false)));
        log.push_str(&notice("working").repeat(255));
        log.push_str(&encode(exchange(&first, "Same?", Some("Yes"), false)));
        fs::write(&path, &log).unwrap();
        let mut folds = TranscriptFoldState::default();
        let copy = copy_folded_transcript(&path, &folds).unwrap();
        assert_eq!(copy.matches("Model Same?").count(), 2);
        assert!(!copy.contains("Waiting for"));
        for section in [0, 1] {
            folds.section = Some(section);
            let page = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            let text = render_semantic_transcript(&page.events, &folds, ThemePalette::default())
                .text
                .to_string();
            assert_eq!(text.matches("Model Same?").count(), 1);
            assert_eq!(text.contains("Waiting for your answer"), section == 0);
            assert_eq!(text.contains("You Yes"), section == 1);
        }
    }

    #[test]
    fn workflow_codex_questions_live_indexed_replay_and_copy() {
        use crate::artifacts::{TRANSCRIPT_HARNESS_ANSWER_METHOD, TRANSCRIPT_HARNESS_ANSWER_NAME};
        use crate::codex_semantic::codex_request_transcript_event;
        use serde_json::json;

        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut events = Vec::new();
        for question in ["How to group?", "Keep gaps?", "Which first view?"] {
            events.push(codex_request_transcript_event(
                "item/tool/requestUserInput",
                &json!({
                    "autoResolutionMs":null, "isBlocking":true, "itemId":"exec-hidden",
                    "threadId":"hidden", "turnId":"hidden",
                    "questions":[{"header":"Grouping", "id":"difficulty_grouping",
                        "isOther":true, "isSecret":false, "question":question,
                        "options":[{"label":"Two spaced groups", "description":"hidden"}]}]
                }),
            ));
            events.push(TranscriptEvent::tool_output(
                Some(TRANSCRIPT_HARNESS_ANSWER_METHOD.into()),
                Some(TRANSCRIPT_HARNESS_ANSWER_NAME.into()),
                "> Yes\n",
            ));
        }
        events.push(codex_request_transcript_event(
            "request_user_input_async",
            &json!({"type":"agentMessage","delivery":"async","id":"hidden",
                "questions":[{"title":"First?", "options":["hidden"]},{"title":"Second?"}]}),
        ));
        for params in [json!({}), json!({"questions":[{},{"question":" "}]})] {
            events.push(codex_request_transcript_event(
                "item/tool/requestUserInput",
                &params,
            ));
        }
        let encoded: String = events
            .iter()
            .map(|e| encode_transcript_event(e).unwrap())
            .collect();
        fs::write(&path, &encoded).unwrap();
        let folds = TranscriptFoldState::default();
        let saved = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        let expected = "How to group?\n\n> Yes\n\nKeep gaps?\n\n> Yes\n\nWhich first view?\n\n> Yes\n\nFirst?\n\nSecond?\n\nCodex requested input.\n\nCodex requested input.\n\nCodex requested input.";
        {
            #[cfg(feature = "tui-harness-tests")]
            let _guard = crate::tui::guarded_fs::forbid_io();
            for _ in 0..2 {
                for source in [&events, &saved.events] {
                    let render =
                        render_semantic_transcript(source, &folds, ThemePalette::default());
                    assert!(render.header_lines.is_empty());
                    assert_eq!(render.text.to_string(), expected);
                }
            }
        }
        let replay = task_transcript_replay_render(&path, IconMode::default(), 0);
        for text in [
            read_copyable_artifact_text(&path).unwrap(),
            copy_folded_transcript(&path, &folds).unwrap(),
            String::from_utf8(replay.bytes).unwrap(),
        ] {
            assert_eq!(text.replace("\r\n", "\n").trim(), expected);
        }
        assert_eq!(fs::read_to_string(path).unwrap(), encoded);
    }

    #[test]
    fn indexed_transcript_redacts_at_boundary_and_recovers_torn_body() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let request = TranscriptEvent::tool_call(
            "item/tool/requestUserInput",
            None,
            serde_json::json!({"questions":[{"isSecret":true}]}),
            "",
        );
        let answer =
            TranscriptEvent::tool_output(Some(CODEX_SESSION_ANSWER_METHOD.into()), None, "private");
        let row = encode_transcript_event(&TranscriptEvent::agent("x")).unwrap();
        fs::write(
            &path,
            format!(
                "{}{}{}",
                notice("x").repeat(255),
                encode_transcript_event(&request).unwrap(),
                encode_transcript_event(&answer).unwrap()
            ),
        )
        .unwrap();
        let load = || {
            indexed_history(&path, &Default::default(), false, None)
                .unwrap()
                .unwrap()
        };
        assert_eq!(load().events[0].body(), "[REDACTED]");
        let copy = copy_folded_transcript(&path, &Default::default()).unwrap();
        assert!(!copy.contains("private"));
        for declared in [9, 999] {
            let partial = row.replace("\"body_bytes\":1", &format!("\"body_bytes\":{declared}"));
            let mut bytes = partial.trim_end().as_bytes().to_vec();
            bytes.push(0xf0);
            bytes.extend(
                encode_transcript_event(&TranscriptEvent::agent("fresh"))
                    .unwrap()
                    .as_bytes(),
            );
            fs::write(&path, bytes).unwrap();
            let source = load();
            assert!(source.warning.is_some());
            assert_eq!(
                source.events,
                [TranscriptEvent::agent("x"), TranscriptEvent::agent("fresh")]
            );
        }
    }

    #[test]
    fn indexed_transcript_caps_combined_details_and_command_capacity() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        let mut log = String::new();
        for i in 0..8 {
            folds.toggle(FoldId::Call(log.len()));
            let event = TranscriptEvent::tool_output(
                Some("item/completed".into()),
                Some("command".into()),
                "a\n".repeat(CHUNK_BYTES / 2),
            )
            .with_item_id(Some(i.to_string()))
            .with_command(Some("c".repeat(32768)));
            log.push_str(&encode_transcript_event(&event).unwrap());
        }
        fs::write(&path, log).unwrap();
        let source = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            source.events.iter().map(|e| e.body().len()).sum::<usize>(),
            CHUNK_BYTES
        );
        assert_eq!(
            source
                .page_counts
                .values()
                .filter(|&&v| v == DEFERRED_BEFORE)
                .count(),
            7
        );
        for event in &source.indexes[0].index.events {
            let TranscriptEvent::ToolOutput {
                command: Some(command),
                ..
            } = event
            else {
                panic!()
            };
            assert!(command.capacity() <= 4096);
        }
    }

    #[test]
    fn indexed_transcript_copy_rejects_aggregate_overflow() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let row =
            encode_transcript_event(&TranscriptEvent::agent("x".repeat(1024 * 1024))).unwrap();
        fs::write(&path, row.repeat(17)).unwrap();
        assert!(
            copy_folded_transcript(&path, &Default::default())
                .unwrap_err()
                .contains("16 MiB")
        );
    }

    #[test]
    fn indexed_transcript_recovers_gaps_and_larger_in_place_rewrites() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let message = |s: &str| encode_transcript_event(&TranscriptEvent::agent(s)).unwrap();
        let folds = TranscriptFoldState::default();
        let load = || {
            indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap()
        };
        fs::write(&path, message("old")).unwrap();
        let previous = load();
        fs::write(
            &path,
            format!(
                "{}<!-- forgra:transcript-v3 invalid -->\n{}{}",
                message("first"),
                message("last"),
                "<!-- forgra:transcript-v3 incomplete"
            ),
        )
        .unwrap();
        let source = load();
        assert!(source.warning.is_some());
        assert_eq!(
            source.events,
            [
                TranscriptEvent::agent("first"),
                TranscriptEvent::agent("last")
            ]
        );
        assert_eq!(source.indexes[0].totals().items, 2);
        assert_ne!(source.indexes[0].id, previous.indexes[0].id);
    }

    #[test]
    fn indexed_transcript_copy_does_not_charge_repeated_command_headers() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let event = TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".into()),
            Some("command".into()),
            "x",
        )
        .with_item_id(Some("run".into()))
        .with_command(Some("c".repeat(4096)));
        let row = encode_transcript_event(&event).unwrap();
        fs::write(&path, row.repeat(4096)).unwrap();
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let text = copy_folded_transcript(&path, &folds).unwrap();
        assert!(text.contains(&"x".repeat(4096)));
    }

    #[test]
    fn indexed_transcript_copy_includes_later_expanded_group() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut data = String::new();
        let mut folds = TranscriptFoldState::default();
        for i in 0..257 {
            if i == 256 {
                folds.toggle(FoldId::Group(data.len()));
                folds.toggle(FoldId::Call(data.len()));
            }
            let event = TranscriptEvent::tool_output(
                Some("acp/tool".into()),
                Some("read_file".into()),
                format!("output-{i}"),
            )
            .with_item_id(Some(i.to_string()));
            data.push_str(&encode_transcript_event(&event).unwrap());
        }
        fs::write(&path, data).unwrap();
        let text = copy_folded_transcript(&path, &folds).unwrap();
        assert!(text.contains("output-256") && !text.contains("output-255"));
    }

    #[test]
    fn indexed_transcript_image_history_preserves_verified_reply_and_offsets() {
        use sha2::{Digest, Sha256};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("chat.md");
        let mut log =
            encode_transcript_event(&codex_session_prompt_marker_event(7, "ask").unwrap()).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let text = format!("Before ![image](forgra:image/{id}) after");
        log += &encode_transcript_event(&TranscriptEvent::agent(&text)).unwrap();
        let offset = log.len();
        let event =
            TranscriptEvent::tool_output(Some(crate::tui::image_history::METHOD.into()), None, "")
                .with_item_id(Some(id));
        log += &encode_transcript_event(&event).unwrap();
        let marker = ReplyMarker::Message {
            boundary: log.len() as u64,
            source: ReplySource::Agent {},
            proposal: false,
            bytes: text.len(),
            digest: Sha256::digest(&text).into(),
        };
        fs::write(&path, log).unwrap();
        let source = indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap();
        assert_eq!(source.indexes[0].totals().items, 2);
        assert_eq!(source.event_offsets.last(), Some(&offset));
        assert_eq!(source.events.last(), Some(&event));
        assert_eq!(
            read_reply(
                &path,
                7,
                InteractiveHarness::OpenCode,
                false,
                Some(&marker),
                None
            )
            .unwrap(),
            (false, text)
        );
    }

    #[test]
    fn image_history_muse_reply_verifies_the_completed_revision() {
        use sha2::{Digest, Sha256};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let mut log =
            encode_transcript_event(&codex_session_prompt_marker_event(1, "ask").unwrap()).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let plan = format!("Use ![diagram](forgra:image/{id})");
        let text = format!("<proposed_plan>{plan}</proposed_plan>");
        for (rev, body) in [("1", "earlier"), ("2", text.as_str())] {
            let message = TranscriptEvent::tool_output(
                Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                None,
                body,
            )
            .with_item_id(Some("reply".into()))
            .with_status(Some(rev.into()));
            log += &encode_transcript_event(&message).unwrap();
        }
        log += &encode_transcript_event(
            &TranscriptEvent::tool_output(Some(crate::tui::image_history::METHOD.into()), None, "")
                .with_item_id(Some(id)),
        )
        .unwrap();
        fs::write(&path, &log).unwrap();
        for proposal in [false, true] {
            let marker = ReplyMarker::Message {
                boundary: log.len() as u64,
                source: ReplySource::Assistant {
                    key: "reply".into(),
                    revision: 2,
                },
                proposal,
                bytes: text.len(),
                digest: Sha256::digest(&text).into(),
            };
            assert_eq!(
                read_reply(
                    &path,
                    1,
                    InteractiveHarness::Muse,
                    proposal,
                    Some(&marker),
                    None
                )
                .unwrap(),
                (proposal, if proposal { plan.clone() } else { text.clone() })
            );
        }
    }

    #[test]
    fn indexed_transcript_image_history_keeps_references_on_every_answer_page() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("chat.md");
        let body = format!("![plot](plot.png){}", "a".repeat(SECTION_BYTES));
        let mut log = encode_transcript_event(&TranscriptEvent::agent(&body)).unwrap();
        let offset = log.len();
        let image =
            TranscriptEvent::tool_output(Some(crate::tui::image_history::METHOD.into()), None, "")
                .with_item_id(Some(uuid::Uuid::new_v4().to_string()));
        log += &encode_transcript_event(&image).unwrap();
        fs::write(&path, log).unwrap();
        let mut position = 0;
        let mut folds = TranscriptFoldState::default();
        for page in 0..body.len().div_ceil(CHUNK_BYTES) {
            folds.section = Some(page);
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            assert_eq!(source.events.last(), Some(&image));
            assert_eq!(source.event_offsets, [0, offset]);
            assert_eq!(source.preceding_bytes, position);
            position += source
                .body_lengths
                .iter()
                .map(|span| span.len)
                .sum::<usize>();
        }
        assert_eq!(position, body.len() + 1);
    }

    #[test]
    fn image_history_reply_receipts_stay_inside_the_verified_response() {
        use sha2::{Digest, Sha256};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let encode = |event| encode_transcript_event(&event).unwrap();
        let image = |id: uuid::Uuid, body| {
            encode(
                TranscriptEvent::tool_output(Some(image_history::METHOD.into()), None, body)
                    .with_item_id(Some(id.to_string())),
            )
        };
        let direct = uuid::Uuid::new_v4();
        let mut log = encode(codex_session_prompt_marker_event(7, "ask").unwrap());
        let early = uuid::Uuid::new_v4();
        log += &image(early, "");
        log += &encode(TranscriptEvent::tool_call(
            crate::user_questions::EXCHANGE,
            None,
            serde_json::Value::Null,
            "question",
        ));
        log += &image(uuid::Uuid::new_v4(), "not an image receipt");
        log += &image(direct, "");
        log += &encode(TranscriptEvent::agent("answer"));
        let marker = ReplyMarker::Message {
            boundary: log.len() as u64,
            source: ReplySource::Agent {},
            proposal: false,
            bytes: 6,
            digest: Sha256::digest("answer").into(),
        };
        log += &image(uuid::Uuid::new_v4(), "");
        fs::write(&path, log).unwrap();
        let read = |generation| {
            verified_reply(
                &path,
                generation,
                InteractiveHarness::OpenCode,
                false,
                Some(&marker),
                None,
            )
        };
        assert_eq!(read(7).unwrap().2, [early, direct]);
        let mut index = TranscriptIndex::default();
        index
            .extend(
                &fs::File::open(&path).unwrap(),
                &path,
                0..fs::metadata(&path).unwrap().len(),
            )
            .unwrap();
        assert_eq!(image_ids(&index, 0, InteractiveHarness::Codex)[0], direct);
        assert_eq!(image_ids(&index, 0, InteractiveHarness::OpenCode)[0], early);
        assert!(read(8).is_err());
    }

    #[test]
    fn image_history_copy_checks_legacy_fragments_before_scrubbing_payloads() {
        use sha2::{Digest, Sha256};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("reply.md");
        let parts = ["Before data:im", "age/png;base64,privatepayload after"];
        let mut log =
            encode_transcript_event(&codex_session_prompt_marker_event(7, "ask").unwrap()).unwrap();
        for part in parts {
            log += &encode_transcript_event(&TranscriptEvent::agent(part)).unwrap();
        }
        let text = parts.concat();
        let marker = ReplyMarker::Message {
            boundary: log.len() as u64,
            source: ReplySource::Agent {},
            proposal: false,
            bytes: text.len(),
            digest: Sha256::digest(&text).into(),
        };
        let read = || {
            read_reply(
                &path,
                7,
                InteractiveHarness::OpenCode,
                false,
                Some(&marker),
                None,
            )
        };
        fs::write(&path, &log).unwrap();
        assert_eq!(read().unwrap().1, "Before [image omitted] after");
        fs::write(&path, log.replace("privatepayload", "alteredpayload")).unwrap();
        assert!(read().is_err());
    }

    #[test]
    fn image_history_ask_copy_requires_a_complete_transcript() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let id = uuid::Uuid::new_v4();
        let event = TranscriptEvent::tool_output(Some(image_history::METHOD.into()), None, "")
            .with_item_id(Some(id.to_string()));
        let log = encode_transcript_event(&event).unwrap()
            + &encode_transcript_event(&TranscriptEvent::agent("Final")).unwrap();
        fs::write(&path, &log).unwrap();
        assert_eq!(
            execution_images(&path, InteractiveHarness::Codex).unwrap(),
            [id]
        );
        for torn in [
            log.trim_end().to_owned(),
            format!("{log}<!-- forgra:transcript-"),
        ] {
            fs::write(&path, torn).unwrap();
            assert!(execution_images(&path, InteractiveHarness::Codex).is_err());
        }
    }

    #[test]
    fn image_history_corrected_page_maps_receipt_before_window_and_final_event() {
        use crate::codex_semantic::ASSISTANT_MESSAGE;
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("chat.md");
        let revision = |status: &str, body: &str| {
            TranscriptEvent::tool_output(Some(ASSISTANT_MESSAGE.into()), None, body)
                .with_item_id(Some("reply".into()))
                .with_status(Some(status.into()))
        };
        let image = TranscriptEvent::tool_output(Some(image_history::METHOD.into()), None, "")
            .with_item_id(Some(Uuid::new_v4().to_string()));
        let mut log = encode_transcript_event(&revision("1", "Draft")).unwrap();
        let offset = log.len();
        log += &encode_transcript_event(&image).unwrap();
        log += &notice("notice").repeat(260);
        let end = log.len();
        let reply = revision("2", "Final");
        log += &encode_transcript_event(&reply).unwrap();
        fs::write(&path, log).unwrap();
        let source = indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap();
        assert_eq!(source.events.first(), Some(&image));
        assert_eq!(source.event_offsets.first(), Some(&offset));
        assert_eq!(source.events.last(), Some(&reply));
        assert_eq!(source.event_offsets.last(), Some(&end));
    }

    #[test]
    fn image_history_corrected_pages_keep_the_unchanged_receipt() {
        use crate::tui::image_history::{reference, tests::execution};
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("chat.md");
        let (store, chart) = execution(&root, "ask");
        let mut tracker = crate::codex_semantic::AssistantMessages::default();
        let mut log = String::new();
        let mut receipts = Vec::new();
        for text in [
            format!("Draft {chart}"),
            format!("Final {chart}\n\n{}", "a".repeat(SECTION_BYTES)),
        ] {
            let params = serde_json::json!({"item":{"id":"m","type":"agentMessage","text":text}});
            for event in tracker.observe_images("item/completed", &params, Some(&store)) {
                receipts.extend(reference(&event));
                log += &encode_transcript_event(&event).unwrap();
            }
        }
        assert_eq!(receipts.len(), 1);
        fs::write(&path, log).unwrap();
        let mut folds = TranscriptFoldState::default();
        for page in 0..=SECTION_BYTES / CHUNK_BYTES {
            folds.section = Some(page);
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            let ids = source.events.iter().filter_map(reference).collect();
            let current = store.metadata(ids).unwrap();
            assert_eq!(current.len(), 1);
            assert_eq!(current[0].id, receipts[0]);
            assert!(!source.events.iter().any(|e| e.body().contains("Draft")));
        }
    }

    #[test]
    fn indexed_transcript_codex_message_revisions_and_copy() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut messages = crate::codex_semantic::AssistantMessages::default();
        let mut data = String::new();
        for (id, text) in [
            ("a", "old".repeat(SECTION_BYTES)),
            ("b", "**ETA**".into()),
            ("a", "**ETA**".into()),
        ] {
            let params = serde_json::json!({"item":{"type":"agentMessage","id":id,"text":text}});
            for event in messages.observe("item/completed", &params) {
                data.push_str(&encode_transcript_event(&event).unwrap());
            }
        }
        fs::write(&path, data).unwrap();
        let source = indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap();
        assert_eq!(source.indexes[0].totals().items, 2);
        assert_eq!(source.events.len(), 2);
        let copy = copy_folded_transcript(&path, &Default::default()).unwrap();
        assert_eq!(copy.matches("ETA").count(), 2);
        assert!(!copy.contains("old") && !copy.contains("forgra/"));
    }

    #[test]
    fn indexed_transcript_joins_adjacent_plan_deltas_within_one_revision() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let plan = |revision: &str, text: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(Some(codex_session::PLAN_STREAM.into()), None, text)
                    .with_item_id(Some("turn".into()))
                    .with_status(Some(revision.into())),
            )
            .unwrap()
        };
        let table = "FirstWord\n\n| Name | Value |\n| --- | --- |\n| Entry | Text |\n".repeat(6);
        let mut data = plan("1", "obsolete");
        for ch in table.chars() {
            data.push_str(&plan("2", &ch.to_string()));
        }
        data.push_str(&notice("break"));
        data.push_str(&plan("2", "After"));
        fs::write(&path, data).unwrap();
        let source = indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap();
        assert_eq!(source.indexes[0].totals().items, 4);
        assert_eq!(
            source.indexes[0].totals().bytes,
            "obsoletebreakAfter".len() + table.len()
        );
        assert_eq!(source.events.len(), 4);
        assert_eq!(source.events[1].body(), table);
        let copy = copy_folded_transcript(&path, &Default::default()).unwrap();
        assert_eq!(copy.matches("FirstWord").count(), 6);
        assert!(copy.contains("Entry") && copy.contains("After") && !copy.contains("obsolete"));

        let oversized = plan("3", &"x".repeat(SECTION_BYTES)) + &plan("3", "end");
        fs::write(&path, oversized).unwrap();
        let last = indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap();
        assert_eq!(last.answer_part.unwrap().number.get(), 3);
        assert_eq!(last.events[0].body(), "end");
        assert_eq!(last.events[0].status(), Some("3"));
    }

    #[test]
    fn indexed_transcript_counts_messages_calls_and_real_boundaries() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let agent = encode_transcript_event(&TranscriptEvent::agent("x")).unwrap();
        let call = |id: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(Some("acp/tool".into()), None, "result")
                    .with_item_id(Some(id.into())),
            )
            .unwrap()
        };
        let mut data = call("first");
        data.push_str(&format!("{agent}{}", call("first")).repeat(400));
        data.push_str(&agent);
        data.push_str(&notice("notice"));
        data.push_str(&agent);
        data.push_str(
            &encode_transcript_event(&TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                None,
                serde_json::json!({}),
                "",
            ))
            .unwrap(),
        );
        data.push_str(&agent);
        data.push_str(&call("second"));
        data.push_str(&agent);
        for i in 8..255 {
            data.push_str(&call(&i.to_string()));
        }
        for count in 255..=257 {
            fs::write(&path, &data).unwrap();
            let source = indexed_history(&path, &Default::default(), false, None)
                .unwrap()
                .unwrap();
            let index = &source.indexes[0];
            assert_eq!(index.totals().items, count);
            assert_eq!(index.section_count(), count.div_ceil(256));
            assert!(source.answer_part.is_none());
            if count == 257 {
                assert_eq!(source.events.len(), 1);
                assert_eq!(source.events[0].item_id(), Some("256"));
            }
            data.push_str(&call(&count.to_string()));
        }
    }

    #[test]
    fn indexed_transcript_append_repacks_whole_messages_at_byte_limits() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let agent = |s: &str| encode_transcript_event(&TranscriptEvent::agent(s)).unwrap();
        let first = notice("x") + &agent(&"a".repeat(SECTION_BYTES - 1));
        let second = first.clone() + &agent("b");
        let third = second.clone() + &agent("c");
        fs::write(&path, &third).unwrap();
        let load = |s: &str| read_step_history(&path, s.len() as u64, &Default::default()).unwrap();
        let below = load(&first);
        assert!(below.page_counts.is_empty());
        assert_eq!(below.events[1].body().len(), SECTION_BYTES - 1);
        let exact = load(&second);
        assert_eq!(exact.indexes[0].section_count(), 2);
        assert!(!exact.page_counts.contains_key(&usize::MAX));
        assert_eq!(exact.events.len(), 2);
        assert_eq!(exact.events[1].body().len(), SECTION_BYTES);
        assert!(exact.events[1].body().ends_with('b'));
        assert!(exact.answer_part.is_none());
        let over = load(&third);
        assert_eq!(over.indexes[0].id, below.indexes[0].id);
        assert_eq!(over.indexes[0].section_count(), 4);
        assert_eq!(
            over.answer_part,
            Some(AnswerPart {
                number: NonZeroUsize::new(3).unwrap(),
                count: 3
            })
        );
        assert_eq!(over.events[0].body(), "c");
    }

    #[test]
    fn indexed_transcript_windows_join_fragments_across_updates_and_unicode() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let command = |method: &str, text: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), text)
                    .with_item_id(Some("run".into())),
            )
            .unwrap()
        };
        let fragments = [
            "a".repeat(CHUNK_BYTES - 1),
            "🦀".into(),
            "b".repeat(CHUNK_BYTES - 500),
            "\n".into(),
            String::new(),
            "z".repeat(1000),
        ];
        let answer = fragments.concat();
        let mut data = command("item/started", "");
        for fragment in &fragments {
            data.push_str(&encode_transcript_event(&TranscriptEvent::agent(fragment)).unwrap());
            data.push_str(&command("item/commandExecution/outputDelta", "tool"));
        }
        data.push_str(&notice("after"));
        fs::write(&path, &data).unwrap();
        let shared =
            IndexedFile::open(&fs::File::open(&path).unwrap(), &path, data.len() as u64).unwrap();
        assert_eq!(shared.totals().items, 3);
        assert_eq!(shared.totals().bytes, answer.len() + 5);
        assert_eq!(shared.section_count(), 5);
        let mut folds = TranscriptFoldState::default();
        let mut joined = String::new();
        let mut position = 1;
        for number in 1..=3 {
            folds.section = Some(number);
            let reads = || {
                shared
                    .detail_reads
                    .load(std::sync::atomic::Ordering::Relaxed)
            };
            let before = reads();
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            assert!(reads() - before <= CHUNK_BYTES + LOOKBACK);
            assert_eq!(
                source.answer_part,
                Some(AnswerPart {
                    number: NonZeroUsize::new(number).unwrap(),
                    count: 3
                })
            );
            assert_eq!(source.preceding_bytes, position);
            position += source.body_lengths[0].len;
            assert!(source.continues);
            assert_eq!(source.events.len(), 1);
            joined.push_str(source.events[0].body());
            if number == 1 {
                assert_eq!(joined.len(), CHUNK_BYTES - 1);
            } else if number == 2 {
                assert!(joined.ends_with('\n'));
            }
        }
        assert_eq!(joined, answer);
        assert_eq!(position, answer.len() + 1 + 6 * 4 + 1);
        let copy = copy_folded_transcript(&path, &folds).unwrap();
        // Copy preserves the original Markdown across page and event boundaries.
        assert_eq!(copy.matches(&answer).count(), 1);
        assert!(!copy.contains("Answer part"));
    }

    #[test]
    fn indexed_transcript_pages_a_single_long_message() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let message = format!(
            "{}{}end",
            "a".repeat(CHUNK_BYTES - 1) + "🦀",
            "large".repeat(CHUNK_BYTES)
        );
        fs::write(
            &path,
            encode_transcript_event(&TranscriptEvent::agent(&message)).unwrap(),
        )
        .unwrap();
        let mut folds = TranscriptFoldState::default();
        let mut reconstructed = String::new();
        for page in 0..message.len().div_ceil(CHUNK_BYTES) {
            folds.section = Some(page);
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            assert_eq!(source.preceding_bytes, reconstructed.len());
            assert_eq!(source.answer_part.unwrap().number.get(), page + 1);
            assert_eq!(
                source.continues,
                page + 1 < message.len().div_ceil(CHUNK_BYTES)
            );
            reconstructed.push_str(source.events[0].body());
        }
        assert_eq!(reconstructed, message);
    }

    #[test]
    fn indexed_transcript_sections_and_large_parameters_are_reachable() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let call = TranscriptEvent::tool_call(
            "test",
            Some("read_file".into()),
            serde_json::json!({"key":format!("{}finish","p".repeat(CHUNK_BYTES))}),
            "result",
        );
        let first = encode_transcript_event(&call).unwrap();
        let row = notice("line");
        fs::write(&path, format!("{first}{}", row.repeat(512))).unwrap();
        let mut folds = TranscriptFoldState::default();
        let load = |folds: &TranscriptFoldState| {
            indexed_history(&path, folds, false, None).unwrap().unwrap()
        };
        let newest = load(&folds);
        assert_eq!(newest.page_counts[&usize::MAX], 3);
        assert_eq!(newest.events[0].body(), "line");
        folds.section = Some(0);
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let page = load(&folds);
        assert_eq!(page.page_counts[&0], 3);
        assert_eq!(page.events[0].body().len(), CHUNK_BYTES);
        folds.pages.insert(0, 1);
        assert!(load(&folds).events[0].body().contains("finish"));
        folds.pages.insert(0, 2);
        assert_eq!(load(&folds).events[0].body(), "result");
        assert!(
            copy_folded_transcript(&path, &folds)
                .unwrap()
                .contains("finish")
        );
    }

    #[test]
    fn indexed_transcript_acp_diff_is_an_edit_before_and_after_expansion() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let event = TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some("Update config".into()),
            "--- old\n+++ new\n+enabled",
        );
        fs::write(&path, encode_transcript_event(&event).unwrap()).unwrap();
        let mut folds = TranscriptFoldState::default();
        for expanded in [false, true] {
            if expanded {
                folds.toggle(FoldId::Group(0));
                folds.toggle(FoldId::Call(0));
            }
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            assert_eq!(source.events[0].body().is_empty(), !expanded);
            assert!(
                copy_history(
                    &source,
                    &TranscriptFoldState::default(),
                    InteractiveHarness::Codex,
                    None,
                )
                .unwrap()
                .contains("edit")
            );
        }
    }

    #[test]
    fn indexed_transcript_copy_preserves_markdown_breaks() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let body = "# Result\n\nfirst\nsecond [link](./notes.md)\n\n```sh\n  echo ok\n```";
        fs::write(
            &path,
            encode_transcript_event(&TranscriptEvent::agent(body)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            indexed_copy(&path, &TranscriptFoldState::default(), None).unwrap(),
            body
        );
    }

    #[test]
    fn indexed_transcript_copy_loads_only_the_expanded_call() {
        use std::io::Write;
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let mut file = std::io::BufWriter::new(fs::File::create(&path).unwrap());
        let first = encode_transcript_event(&TranscriptEvent::agent("first message")).unwrap();
        let call = |id: &str, body: &str| {
            encode_transcript_event(
                &TranscriptEvent::tool_output(
                    Some("item/completed".into()),
                    Some("command".into()),
                    body,
                )
                .with_item_id(Some(id.into()))
                .with_command(Some("cargo test".into())),
            )
            .unwrap()
        };
        let small = call(
            "small",
            &format!("{}{}", "x".repeat(65535), "\u{1f980}details"),
        );
        file.write_all(first.as_bytes()).unwrap();
        file.write_all(small.as_bytes()).unwrap();
        let header = call("large", "").replace("\"body_bytes\":0", "\"body_bytes\":104857600");
        file.write_all(header.as_bytes()).unwrap();
        let block = vec![b'x'; 1024 * 1024];
        for _ in 0..100 {
            file.write_all(&block).unwrap();
        }
        writeln!(file).unwrap();
        let empty = encode_transcript_event(&TranscriptEvent::agent("")).unwrap();
        for _ in 0..99996 {
            file.write_all(empty.as_bytes()).unwrap();
        }
        file.write_all(
            encode_transcript_event(&TranscriptEvent::agent("last message"))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        file.flush().unwrap();
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(first.len()));
        let shared = IndexedFile::open(
            &fs::File::open(&path).unwrap(),
            &path,
            file.get_ref().metadata().unwrap().len(),
        )
        .unwrap();
        let compact = copy_folded_transcript(&path, &folds).unwrap();
        assert!(compact.contains("first message") && compact.contains("last message"));
        assert!(!compact.contains("details"));
        let reads = || {
            shared
                .detail_reads
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        assert_eq!(reads(), 0);
        assert_eq!(shared.index.events.len(), 100_000);
        folds.toggle(FoldId::Call(first.len()));
        assert!(
            copy_folded_transcript(&path, &folds)
                .unwrap()
                .contains("\u{1f980}details")
        );
        let initial = reads();
        assert!(initial > 65536 && initial <= small.len());
        copy_folded_transcript(&path, &folds).unwrap();
        assert_eq!(reads(), initial);
        folds.toggle(FoldId::Call(first.len() + small.len()));
        assert!(
            copy_folded_transcript(&path, &folds)
                .unwrap_err()
                .contains("16 MiB")
        );
    }

    #[test]
    fn indexed_transcript_pages_join_across_unicode_and_newlines() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let body = format!(
            "{}\u{1f980}{}\n{}",
            "a".repeat(65535),
            "b".repeat(65000),
            "c".repeat(4096)
        );
        let command =
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), &body);
        fs::write(&path, encode_transcript_event(&command).unwrap()).unwrap();
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let mut output = String::new();
        for page in 0..3 {
            folds.pages.insert(0, page);
            let source = indexed_history(&path, &folds, false, None)
                .unwrap()
                .unwrap();
            assert_eq!(source.page_counts[&0], 3);
            output.push_str(source.events[0].body());
        }
        assert_eq!(output, body);
    }

    #[test]
    fn indexed_transcript_boundary_excludes_later_events_and_rebuilds_after_truncation() {
        let (_temp, root) = temp_utf8_dir();
        let path = root.join("transcript.md");
        let first = encode_transcript_event(&TranscriptEvent::agent("one")).unwrap();
        let last = encode_transcript_event(&TranscriptEvent::agent("two")).unwrap();
        fs::write(&path, format!("{first}{last}")).unwrap();
        let folds = TranscriptFoldState::default();
        let initial = read_step_history(&path, first.len() as u64, &folds).unwrap();
        assert_eq!(initial.events[0].body(), "one");
        let all = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(all.events[0].body(), "onetwo");
        fs::write(&path, &last).unwrap();
        let replaced = indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(replaced.events[0].body(), "two");
        fs::write(&path, "<!-- forgra:transcript-v2 bad -->").unwrap();
        assert!(indexed_history(&path, &folds, false, None).is_err());
    }

    fn semantic(read: TranscriptAwareRead) -> SemanticTranscriptSource {
        let TranscriptAwareContent::Semantic(source) = read.content else {
            panic!("expected a semantic transcript");
        };
        *source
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
