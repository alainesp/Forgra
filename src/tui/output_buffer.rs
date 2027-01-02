use std::collections::VecDeque;
use std::fmt;
#[cfg(not(test))]
use std::fs;
use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};

use crate::artifacts::TranscriptEvent;
#[cfg(test)]
use crate::tui::guarded_fs as fs;

mod semantic;

pub(super) use self::semantic::*;

pub(super) const OUTPUT_COALESCE_INTERVAL: Duration = Duration::from_millis(50);
pub(super) const OUTPUT_COALESCE_BYTES: usize = 16 * 1024;
pub(super) const VISIBLE_OUTPUT_CAP_BYTES: usize = 1024 * 1024;
pub(super) const TRANSCRIPT_FLUSH_INTERVAL: Duration = Duration::from_millis(250);
pub(super) const TRANSCRIPT_FLUSH_BYTES: usize = 64 * 1024;

const CURSOR_POSITION_QUERY: &[u8] = b"\x1b[6n";

pub(super) type OutputWakeSink = Arc<dyn Fn() + Send + Sync>;
pub(super) type SharedOutputBuffer = Arc<Mutex<BoundedOutputBuffer>>;
pub(super) type SharedCodexSessionOutputBuffer = Arc<Mutex<CodexSessionOutputBuffer>>;

#[derive(Debug, Default)]
struct CoalescedWakeState {
    pending: bool,
    scheduled: bool,
}

impl CoalescedWakeState {
    fn reset(&mut self) {
        self.pending = false;
        self.scheduled = false;
    }

    fn mark_ready(&mut self) -> bool {
        if self.pending {
            return false;
        }
        self.pending = true;
        self.scheduled = false;
        true
    }

    fn mark_scheduled(&mut self) -> bool {
        if self.pending || self.scheduled {
            return false;
        }
        self.scheduled = true;
        true
    }

    fn mark_scheduled_ready(&mut self) -> bool {
        if !self.scheduled || self.pending {
            return false;
        }
        self.mark_ready()
    }
}

trait CoalescedWakeTarget {
    fn wake_state(&mut self) -> &mut CoalescedWakeState;
    fn wake_sink(&self) -> OutputWakeSink;
}

fn mark_coalesced_ready(buffer: &mut impl CoalescedWakeTarget) -> Option<OutputWakeSink> {
    if buffer.wake_state().mark_ready() {
        Some(buffer.wake_sink())
    } else {
        None
    }
}

fn mark_coalesced_scheduled(buffer: &mut impl CoalescedWakeTarget) -> bool {
    buffer.wake_state().mark_scheduled()
}

fn mark_delayed_ready(buffer: &mut impl CoalescedWakeTarget) -> Option<OutputWakeSink> {
    if buffer.wake_state().mark_scheduled_ready() {
        Some(buffer.wake_sink())
    } else {
        None
    }
}

fn send_wake(wake_sink: OutputWakeSink) {
    wake_sink();
}

type DelayedWakeJob = Box<dyn FnOnce() + Send>;

struct DelayedWakeQueue {
    state: Mutex<Vec<(Instant, DelayedWakeJob)>>,
    condvar: Condvar,
}

impl DelayedWakeQueue {
    fn run(self: Arc<Self>) {
        loop {
            let mut jobs = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            if let Some(index) = jobs.iter().position(|(deadline, _)| *deadline <= now) {
                let (_, job) = jobs.swap_remove(index);
                drop(jobs);
                job();
                continue;
            }
            let Some(next) = jobs.iter().map(|(deadline, _)| *deadline).min() else {
                let _guard = self
                    .condvar
                    .wait(jobs)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            };
            let wait = next.saturating_duration_since(now);
            let _ = self
                .condvar
                .wait_timeout(jobs, wait)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

fn schedule_delayed_wake(delay: Duration, job: impl FnOnce() + Send + 'static) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            tokio::time::sleep(delay).await;
            job();
        });
        return;
    }
    static QUEUE: OnceLock<Arc<DelayedWakeQueue>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let queue = Arc::new(DelayedWakeQueue {
            state: Mutex::new(Vec::new()),
            condvar: Condvar::new(),
        });
        let worker = queue.clone();
        thread::spawn(move || worker.run());
        queue
    });
    queue
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((Instant::now() + delay, Box::new(job)));
    queue.condvar.notify_one();
}

fn push_coalesced<T>(
    buffer: &Arc<Mutex<T>>,
    push: impl FnOnce(&mut T),
    should_wake_immediately: impl FnOnce(&T) -> bool,
) where
    T: CoalescedWakeTarget + Send + 'static,
{
    let mut immediate = None;
    let mut schedule = false;
    {
        let Ok(mut buffer) = buffer.lock() else {
            return;
        };
        push(&mut buffer);
        if should_wake_immediately(&buffer) {
            immediate = mark_coalesced_ready(&mut *buffer);
        } else {
            schedule = mark_coalesced_scheduled(&mut *buffer);
        }
    }
    if let Some(wake_sink) = immediate {
        send_wake(wake_sink);
        return;
    }
    if schedule {
        let buffer = buffer.clone();
        schedule_delayed_wake(OUTPUT_COALESCE_INTERVAL, move || {
            let ready = {
                let Ok(mut buffer) = buffer.lock() else {
                    return;
                };
                mark_delayed_ready(&mut *buffer)
            };
            if let Some(wake_sink) = ready {
                send_wake(wake_sink);
            }
        });
    }
}

pub(super) struct BoundedOutputBuffer {
    transcript_path: Utf8PathBuf,
    wake_sink: OutputWakeSink,
    bytes: VecDeque<u8>,
    pending_status_queries: usize,
    pending_overflow_bytes: usize,
    pending_overflow_chunks: usize,
    wake: CoalescedWakeState,
    cap_bytes: usize,
}

impl fmt::Debug for BoundedOutputBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundedOutputBuffer")
            .field("transcript_path", &self.transcript_path)
            .field("bytes_len", &self.bytes.len())
            .field("pending_status_queries", &self.pending_status_queries)
            .field("pending_overflow_bytes", &self.pending_overflow_bytes)
            .field("pending_overflow_chunks", &self.pending_overflow_chunks)
            .field("wake", &self.wake)
            .field("cap_bytes", &self.cap_bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OutputBufferDrain {
    pub(super) bytes: Vec<u8>,
    pub(super) status_query_count: usize,
}

impl BoundedOutputBuffer {
    pub(super) fn new(
        transcript_path: Utf8PathBuf,
        wake_sink: OutputWakeSink,
        cap_bytes: usize,
    ) -> Self {
        Self {
            transcript_path,
            wake_sink,
            bytes: VecDeque::new(),
            pending_status_queries: 0,
            pending_overflow_bytes: 0,
            pending_overflow_chunks: 0,
            wake: CoalescedWakeState::default(),
            cap_bytes,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.pending_status_queries = self
            .pending_status_queries
            .saturating_add(count_cursor_position_queries(bytes));
        self.bytes.extend(bytes);
        self.trim_to_cap();
    }

    fn drain(&mut self) -> OutputBufferDrain {
        self.wake.reset();

        let mut bytes = Vec::new();
        if self.pending_overflow_bytes > 0 {
            bytes.extend_from_slice(
                visible_overflow_marker(
                    &self.transcript_path,
                    self.pending_overflow_bytes,
                    self.pending_overflow_chunks,
                )
                .as_bytes(),
            );
            self.pending_overflow_bytes = 0;
            self.pending_overflow_chunks = 0;
        }
        bytes.extend(self.bytes.drain(..));
        let status_query_count = std::mem::take(&mut self.pending_status_queries);
        OutputBufferDrain {
            bytes,
            status_query_count,
        }
    }

    fn trim_to_cap(&mut self) {
        if self.bytes.len() <= self.cap_bytes {
            return;
        }
        let drop_len = self.bytes.len().saturating_sub(self.cap_bytes);
        drop(self.bytes.drain(..drop_len));
        self.pending_overflow_bytes = self.pending_overflow_bytes.saturating_add(drop_len);
        self.pending_overflow_chunks = self.pending_overflow_chunks.saturating_add(1);
    }
}

impl CoalescedWakeTarget for BoundedOutputBuffer {
    fn wake_state(&mut self) -> &mut CoalescedWakeState {
        &mut self.wake
    }

    fn wake_sink(&self) -> OutputWakeSink {
        Arc::clone(&self.wake_sink)
    }
}

pub(super) fn shared_output_buffer_with_wake(
    transcript_path: Utf8PathBuf,
    wake_sink: OutputWakeSink,
) -> SharedOutputBuffer {
    shared_output_buffer_with_wake_and_cap(transcript_path, wake_sink, VISIBLE_OUTPUT_CAP_BYTES)
}

pub(super) fn shared_output_buffer_with_wake_and_cap(
    transcript_path: Utf8PathBuf,
    wake_sink: OutputWakeSink,
    cap_bytes: usize,
) -> SharedOutputBuffer {
    Arc::new(Mutex::new(BoundedOutputBuffer::new(
        transcript_path,
        wake_sink,
        cap_bytes,
    )))
}

pub(super) fn push_shared_output(buffer: &SharedOutputBuffer, bytes: &[u8]) {
    push_coalesced(
        buffer,
        |buffer| buffer.push(bytes),
        |buffer| buffer.bytes.len() >= OUTPUT_COALESCE_BYTES || buffer.pending_overflow_bytes > 0,
    );
}

pub(super) fn drain_shared_output(buffer: &SharedOutputBuffer) -> OutputBufferDrain {
    let Ok(mut buffer) = buffer.lock() else {
        return OutputBufferDrain {
            bytes: Vec::new(),
            status_query_count: 0,
        };
    };
    buffer.drain()
}

pub(super) fn count_cursor_position_queries(bytes: &[u8]) -> usize {
    bytes
        .windows(CURSOR_POSITION_QUERY.len())
        .filter(|window| *window == CURSOR_POSITION_QUERY)
        .count()
}

pub(super) fn visible_overflow_marker(
    transcript_path: &Utf8Path,
    dropped_bytes: usize,
    dropped_chunks: usize,
) -> String {
    format!(
        "\r\nForgra omitted older live output from this view (about {dropped_bytes} bytes across {dropped_chunks} chunks dropped; full transcript: {transcript_path}).\r\n"
    )
}

pub(super) struct BatchedTranscriptWriter {
    file: fs::File,
    pending_bytes: usize,
    last_flush: Instant,
}

impl BatchedTranscriptWriter {
    pub(super) fn new(file: fs::File) -> Self {
        Self {
            file,
            pending_bytes: 0,
            last_flush: Instant::now(),
        }
    }

    pub(super) fn boundary(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.len())
    }

    pub(super) fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.pending_bytes = self.pending_bytes.saturating_add(bytes.len());
        if self.pending_bytes >= TRANSCRIPT_FLUSH_BYTES
            || self.last_flush.elapsed() >= TRANSCRIPT_FLUSH_INTERVAL
        {
            self.flush()?;
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.pending_bytes = 0;
        self.last_flush = Instant::now();
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(super) struct CodexSessionOutputBatch {
    pub(super) boundary: Option<u64>,
    pub(super) turn_generation: u64,
    pub(super) output: Vec<u8>,
    pub(super) semantic_body_bytes: usize,
    pub(super) semantic_events: Vec<TranscriptEvent>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct CodexSessionOutputDrain {
    pub(super) batches: Vec<CodexSessionOutputBatch>,
}

pub(super) struct CodexSessionOutputBuffer {
    transcript_path: Utf8PathBuf,
    wake_sink: OutputWakeSink,
    batches: Vec<CodexSessionOutputBatch>,
    output_overflow_bytes: usize,
    output_overflow_chunks: usize,
    semantic_overflow: SemanticOverflowStats,
    wake: CoalescedWakeState,
}

impl fmt::Debug for CodexSessionOutputBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodexSessionOutputBuffer")
            .field("transcript_path", &self.transcript_path)
            .field("batches", &self.batches)
            .field("output_overflow_bytes", &self.output_overflow_bytes)
            .field("output_overflow_chunks", &self.output_overflow_chunks)
            .field("semantic_overflow", &self.semantic_overflow)
            .field("wake", &self.wake)
            .finish_non_exhaustive()
    }
}

impl CodexSessionOutputBuffer {
    pub(super) fn new(transcript_path: Utf8PathBuf, wake_sink: OutputWakeSink) -> Self {
        Self {
            transcript_path,
            wake_sink,
            batches: Vec::new(),
            output_overflow_bytes: 0,
            output_overflow_chunks: 0,
            semantic_overflow: SemanticOverflowStats::default(),
            wake: CoalescedWakeState::default(),
        }
    }

    fn push_output(&mut self, turn_generation: u64, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        self.batch_mut(turn_generation)
            .output
            .extend_from_slice(chunk.as_bytes());
        self.trim_output_to_cap();
    }

    fn push_semantic_event(&mut self, turn_generation: u64, event: TranscriptEvent) {
        let transcript_path = self.transcript_path.to_string();
        let batch_index = self.batch_index(turn_generation);
        // Empty command and question events still occupy a replay position.
        self.batches[batch_index].semantic_body_bytes += event.body().len().max(1);
        let mut semantic_events = std::mem::take(&mut self.batches[batch_index].semantic_events);
        append_bounded_semantic_event(
            &mut semantic_events,
            event,
            &mut self.semantic_overflow,
            &transcript_path,
        );
        self.batches[batch_index].semantic_events = semantic_events;
    }

    fn drain(&mut self) -> CodexSessionOutputDrain {
        self.wake.reset();
        if self.output_overflow_bytes > 0
            && let Some(batch) = self
                .batches
                .iter_mut()
                .find(|batch| !batch.output.is_empty())
        {
            let mut marker = visible_overflow_marker(
                &self.transcript_path,
                self.output_overflow_bytes,
                self.output_overflow_chunks,
            )
            .into_bytes();
            marker.append(&mut batch.output);
            batch.output = marker;
            self.output_overflow_bytes = 0;
            self.output_overflow_chunks = 0;
        }
        CodexSessionOutputDrain {
            batches: std::mem::take(&mut self.batches),
        }
    }

    fn pending_bytes(&self) -> usize {
        self.batches
            .iter()
            .map(|batch| {
                batch.output.len()
                    + batch
                        .semantic_events
                        .iter()
                        .map(semantic_event_approx_bytes)
                        .sum::<usize>()
            })
            .sum()
    }

    fn batch_mut(&mut self, turn_generation: u64) -> &mut CodexSessionOutputBatch {
        let index = self.batch_index(turn_generation);
        &mut self.batches[index]
    }

    fn batch_index(&mut self, turn_generation: u64) -> usize {
        if self
            .batches
            .last()
            .is_some_and(|batch| batch.turn_generation == turn_generation)
        {
            return self.batches.len().saturating_sub(1);
        }
        self.batches.push(CodexSessionOutputBatch {
            boundary: None,
            turn_generation,
            output: Vec::new(),
            semantic_body_bytes: 0,
            semantic_events: Vec::new(),
        });
        self.batches.len().saturating_sub(1)
    }

    fn trim_output_to_cap(&mut self) {
        while self.output_bytes() > VISIBLE_OUTPUT_CAP_BYTES {
            let Some(index) = self
                .batches
                .iter()
                .position(|batch| !batch.output.is_empty())
            else {
                break;
            };
            let excess = self.output_bytes().saturating_sub(VISIBLE_OUTPUT_CAP_BYTES);
            let drop_len = excess.min(self.batches[index].output.len());
            self.batches[index].output.drain(0..drop_len);
            self.output_overflow_bytes = self.output_overflow_bytes.saturating_add(drop_len);
            self.output_overflow_chunks = self.output_overflow_chunks.saturating_add(1);
            if self.batches[index].output.is_empty()
                && self.batches[index].semantic_events.is_empty()
            {
                self.batches.remove(index);
            }
        }
    }

    fn output_bytes(&self) -> usize {
        self.batches.iter().map(|batch| batch.output.len()).sum()
    }
}

impl CoalescedWakeTarget for CodexSessionOutputBuffer {
    fn wake_state(&mut self) -> &mut CoalescedWakeState {
        &mut self.wake
    }

    fn wake_sink(&self) -> OutputWakeSink {
        Arc::clone(&self.wake_sink)
    }
}

pub(super) fn shared_codex_session_output_buffer_with_wake(
    transcript_path: Utf8PathBuf,
    wake_sink: OutputWakeSink,
) -> SharedCodexSessionOutputBuffer {
    Arc::new(Mutex::new(CodexSessionOutputBuffer::new(
        transcript_path,
        wake_sink,
    )))
}

pub(super) fn push_codex_session_output(
    buffer: &SharedCodexSessionOutputBuffer,
    turn_generation: u64,
    chunk: &str,
) {
    push_codex_session_buffered(buffer, |buffer| {
        buffer.push_output(turn_generation, chunk);
    });
}

pub(super) fn push_persisted_event(
    writer: &BatchedTranscriptWriter,
    buffer: &SharedCodexSessionOutputBuffer,
    turn_generation: u64,
    event: TranscriptEvent,
) {
    // Capture the durable prefix on the producer thread before waking the UI.
    let boundary = writer.boundary().ok();
    push_codex_session_buffered(buffer, |buffer| {
        buffer.push_semantic_event(turn_generation, event);
        buffer.batch_mut(turn_generation).boundary = boundary;
    });
}

#[cfg(test)]
pub(super) fn push_codex_session_semantic_event(
    buffer: &SharedCodexSessionOutputBuffer,
    turn_generation: u64,
    event: TranscriptEvent,
) {
    push_codex_session_buffered(buffer, |buffer| {
        buffer.push_semantic_event(turn_generation, event);
    });
}

pub(super) fn drain_codex_session_output(
    buffer: &SharedCodexSessionOutputBuffer,
) -> CodexSessionOutputDrain {
    let Ok(mut buffer) = buffer.lock() else {
        return CodexSessionOutputDrain::default();
    };
    buffer.drain()
}

fn push_codex_session_buffered(
    buffer: &SharedCodexSessionOutputBuffer,
    push: impl FnOnce(&mut CodexSessionOutputBuffer),
) {
    push_coalesced(buffer, push, |buffer| {
        buffer.pending_bytes() >= OUTPUT_COALESCE_BYTES || buffer.output_overflow_bytes > 0
    });
}

mod tui_adapter {
    use std::sync::Arc;

    use camino::Utf8PathBuf;
    use tokio::sync::mpsc;

    use crate::tui::messages::{TuiMessage, TuiSessionMessage, TuiSessionOutputTarget};

    #[cfg(test)]
    use super::shared_output_buffer_with_wake_and_cap;
    use super::{
        OutputWakeSink, SharedCodexSessionOutputBuffer, SharedOutputBuffer,
        shared_codex_session_output_buffer_with_wake, shared_output_buffer_with_wake,
    };

    fn tui_output_wake_sink(
        app_tx: mpsc::UnboundedSender<TuiMessage>,
        target: TuiSessionOutputTarget,
    ) -> OutputWakeSink {
        Arc::new(move || {
            let _ = app_tx.send(TuiMessage::Session(TuiSessionMessage::OutputReady(target)));
        })
    }

    pub(in crate::tui) fn shared_output_buffer(
        tab_id: u64,
        transcript_path: Utf8PathBuf,
        app_tx: mpsc::UnboundedSender<TuiMessage>,
    ) -> SharedOutputBuffer {
        shared_output_buffer_with_wake(
            transcript_path,
            tui_output_wake_sink(app_tx, TuiSessionOutputTarget::Process { tab_id }),
        )
    }

    #[cfg(test)]
    pub(in crate::tui) fn shared_output_buffer_with_cap(
        tab_id: u64,
        transcript_path: Utf8PathBuf,
        app_tx: mpsc::UnboundedSender<TuiMessage>,
        cap_bytes: usize,
    ) -> SharedOutputBuffer {
        shared_output_buffer_with_wake_and_cap(
            transcript_path,
            tui_output_wake_sink(app_tx, TuiSessionOutputTarget::Process { tab_id }),
            cap_bytes,
        )
    }

    pub(in crate::tui) fn shared_codex_session_output_buffer(
        tab_id: u64,
        transcript_path: Utf8PathBuf,
        app_tx: mpsc::UnboundedSender<TuiMessage>,
    ) -> SharedCodexSessionOutputBuffer {
        shared_codex_session_output_buffer_with_wake(
            transcript_path,
            tui_output_wake_sink(app_tx, TuiSessionOutputTarget::Codex { tab_id }),
        )
    }
}

#[cfg(test)]
pub(super) use self::tui_adapter::shared_output_buffer_with_cap;
pub(super) use self::tui_adapter::{shared_codex_session_output_buffer, shared_output_buffer};

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, mpsc as std_mpsc};
    use std::time::Duration;

    use camino::Utf8PathBuf;
    use tokio::sync::mpsc;

    use crate::artifacts::TranscriptEvent;
    use crate::tui::guarded_fs as fs;
    use crate::tui::messages::{TuiMessage, TuiSessionMessage, TuiSessionOutputTarget};

    use super::{
        BatchedTranscriptWriter, OUTPUT_COALESCE_BYTES, SharedOutputBuffer, TRANSCRIPT_FLUSH_BYTES,
        VISIBLE_OUTPUT_CAP_BYTES, drain_codex_session_output, drain_shared_output,
        push_codex_session_output, push_codex_session_semantic_event, push_shared_output,
        shared_codex_session_output_buffer, shared_codex_session_output_buffer_with_wake,
        shared_output_buffer_with_cap, shared_output_buffer_with_wake,
        shared_output_buffer_with_wake_and_cap,
    };

    #[test]
    fn output_buffer_coalesces_wakes_and_keeps_bounded_tail() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let buffer = shared_output_buffer_with_cap(
            7,
            Utf8PathBuf::from(".forgra/terminal/test.log"),
            tx,
            10,
        );

        push_shared_output(&buffer, b"12345");
        assert!(rx.try_recv().is_err());
        push_shared_output(&buffer, b"6789012345\x1b[6n");

        assert!(matches!(
            rx.try_recv(),
            Ok(TuiMessage::Session(TuiSessionMessage::OutputReady(
                TuiSessionOutputTarget::Process { tab_id: 7 }
            )))
        ));
        assert!(rx.try_recv().is_err());

        let drain = drain_shared_output(&buffer);
        let text = String::from_utf8_lossy(&drain.bytes);
        assert!(text.contains("Forgra omitted older live output"));
        assert!(text.ends_with("\x1b[6n"));
        assert_eq!(drain.status_query_count, 1);
    }

    #[test]
    fn terminal_transcript_survives_visible_overflow() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let path = Utf8PathBuf::from_path_buf(temp.path().join("terminal.log")).unwrap();
        let mut writer = BatchedTranscriptWriter::new(fs::File::create(&path).unwrap());
        let (tx, _rx) = mpsc::unbounded_channel();
        let buffer = shared_output_buffer_with_cap(1, path.clone(), tx, 8);
        for chunk in ["early", "0123456789", "late"] {
            writer.write_all(chunk.as_bytes()).unwrap();
            push_shared_output(&buffer, chunk.as_bytes());
        }
        writer.flush().unwrap();
        let visible = String::from_utf8(drain_shared_output(&buffer).bytes).unwrap();
        assert!(visible.contains("Forgra omitted older live output"));
        assert!(!visible.contains("early"));
        assert!(visible.ends_with("late"));
        assert_eq!(fs::read_to_string(path).unwrap(), "early0123456789late");
    }

    #[test]
    fn batched_transcript_writer_preserves_exact_bytes() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let path = Utf8PathBuf::from_path_buf(temp.path().join("transcript.log")).unwrap();
        let file = fs::File::create(&path).unwrap();
        let mut writer = BatchedTranscriptWriter::new(file);
        let first = b"first line\r\n";
        let second = vec![b'x'; TRANSCRIPT_FLUSH_BYTES + 17];

        writer.write_all(first).unwrap();
        writer.write_all(&second).unwrap();
        writer.flush().unwrap();

        let mut expected = first.to_vec();
        expected.extend_from_slice(&second);
        assert_eq!(fs::read(path).unwrap(), expected);
    }

    #[test]
    fn codex_session_buffer_batches_output_semantics_and_visible_overflow() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let transcript_path = Utf8PathBuf::from(".forgra/codex/session.md");
        let buffer = shared_codex_session_output_buffer(42, transcript_path.clone(), tx);

        push_codex_session_output(&buffer, 1, "first turn output\n");
        push_codex_session_semantic_event(
            &buffer,
            1,
            crate::artifacts::TranscriptEvent::agent("first semantic"),
        );
        assert!(rx.try_recv().is_err());

        let large_output = "x".repeat(VISIBLE_OUTPUT_CAP_BYTES + 32);
        push_codex_session_output(&buffer, 2, &large_output);
        push_codex_session_semantic_event(
            &buffer,
            2,
            crate::artifacts::TranscriptEvent::tool_output(
                Some("method".to_owned()),
                Some("name".to_owned()),
                "second semantic",
            ),
        );

        assert!(matches!(
            rx.try_recv(),
            Ok(TuiMessage::Session(TuiSessionMessage::OutputReady(
                TuiSessionOutputTarget::Codex { tab_id: 42 }
            )))
        ));
        assert!(rx.try_recv().is_err());

        let drain = drain_codex_session_output(&buffer);
        assert_eq!(drain.batches.len(), 2);
        assert_eq!(drain.batches[0].turn_generation, 1);
        assert!(drain.batches[0].output.is_empty());
        assert_eq!(drain.batches[0].semantic_events.len(), 1);
        assert!(
            drain.batches[0].semantic_events[0]
                .body()
                .contains("first semantic")
        );

        assert_eq!(drain.batches[1].turn_generation, 2);
        let output = String::from_utf8_lossy(&drain.batches[1].output);
        assert!(output.starts_with("\r\nForgra omitted older live output"));
        assert!(output.contains(transcript_path.as_str()));
        assert!(output.ends_with('x'));
        assert_eq!(drain.batches[1].semantic_events.len(), 1);
        assert!(
            drain.batches[1].semantic_events[0]
                .body()
                .contains("second semantic")
        );
    }

    #[test]
    fn output_buffer_wake_sink_coalesces_delayed_wakes_without_tui_message() {
        let (tx, rx) = std_mpsc::channel();
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_count_cb = Arc::clone(&wake_count);
        let buffer = shared_output_buffer_with_wake(
            Utf8PathBuf::from(".forgra/terminal/delayed.log"),
            Arc::new(move || {
                wake_count_cb.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(());
            }),
        );
        assert!(format!("{buffer:?}").contains("BoundedOutputBuffer"));

        push_shared_output(&buffer, b"hello ");
        push_shared_output(&buffer, b"world");
        assert!(rx.try_recv().is_err());

        rx.recv_timeout(Duration::from_secs(2))
            .expect("delayed coalesced wake should fire");
        assert_eq!(wake_count.load(Ordering::SeqCst), 1);
        assert!(rx.try_recv().is_err());

        let drain = drain_shared_output(&buffer);
        assert_eq!(drain.bytes, b"hello world");

        push_shared_output(&buffer, b"next");
        rx.recv_timeout(Duration::from_secs(2))
            .expect("subsequent push after drain should wake again");
        assert_eq!(wake_count.load(Ordering::SeqCst), 2);
        assert_eq!(drain_shared_output(&buffer).bytes, b"next");
    }

    #[test]
    fn output_buffer_wake_sink_runs_outside_buffer_lock() {
        let (tx, rx) = std_mpsc::channel();
        let slot: Arc<OnceLock<SharedOutputBuffer>> = Arc::new(OnceLock::new());
        let drained: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
        let slot_for_wake = Arc::clone(&slot);
        let drained_for_wake = Arc::clone(&drained);

        let buffer = shared_output_buffer_with_wake_and_cap(
            Utf8PathBuf::from(".forgra/terminal/reentrant.log"),
            Arc::new(move || {
                let buffer = slot_for_wake
                    .get()
                    .expect("buffer should be installed before pushing");
                let drain = drain_shared_output(buffer);
                drained_for_wake.lock().unwrap().push(drain.bytes);
                let _ = tx.send(());
            }),
            OUTPUT_COALESCE_BYTES * 2,
        );
        slot.set(Arc::clone(&buffer)).unwrap();

        let payload = vec![b'a'; OUTPUT_COALESCE_BYTES];
        push_shared_output(&buffer, &payload);

        assert!(rx.try_recv().is_ok());
        {
            let captures = drained.lock().unwrap();
            assert_eq!(captures.len(), 1);
            assert_eq!(captures[0], payload);
        }
        assert!(drain_shared_output(&buffer).bytes.is_empty());

        push_shared_output(&buffer, b"delayed");
        rx.recv_timeout(Duration::from_secs(2))
            .expect("delayed wake should synchronously drain outside lock");
        let captures = drained.lock().unwrap();
        assert_eq!(captures.len(), 2);
        assert_eq!(captures[1], b"delayed");
    }

    #[test]
    fn codex_session_buffer_wake_sink_works_without_tui_message() {
        let (tx, rx) = std_mpsc::channel();
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_count_cb = Arc::clone(&wake_count);
        let transcript_path = Utf8PathBuf::from(".forgra/codex/wake-session.md");
        let buffer = shared_codex_session_output_buffer_with_wake(
            transcript_path.clone(),
            Arc::new(move || {
                wake_count_cb.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(());
            }),
        );
        assert!(format!("{buffer:?}").contains("CodexSessionOutputBuffer"));

        push_codex_session_output(&buffer, 1, "small output");
        push_codex_session_semantic_event(&buffer, 1, TranscriptEvent::agent("small semantic"));
        assert!(rx.try_recv().is_err());

        rx.recv_timeout(Duration::from_secs(2))
            .expect("delayed coalesced wake should fire for small codex pushes");
        assert_eq!(wake_count.load(Ordering::SeqCst), 1);
        assert!(rx.try_recv().is_err());

        let first_drain = drain_codex_session_output(&buffer);
        assert_eq!(first_drain.batches.len(), 1);
        assert_eq!(first_drain.batches[0].output, b"small output");
        assert_eq!(first_drain.batches[0].semantic_events.len(), 1);
        assert_eq!(
            first_drain.batches[0].semantic_events[0].body(),
            "small semantic"
        );

        let large_output = "y".repeat(VISIBLE_OUTPUT_CAP_BYTES + 16);
        push_codex_session_output(&buffer, 2, &large_output);
        assert!(rx.try_recv().is_ok());
        assert_eq!(wake_count.load(Ordering::SeqCst), 2);
        assert!(rx.try_recv().is_err());

        let second_drain = drain_codex_session_output(&buffer);
        assert_eq!(second_drain.batches.len(), 1);
        let output = String::from_utf8_lossy(&second_drain.batches[0].output);
        assert!(output.starts_with("\r\nForgra omitted older live output"));
        assert!(output.contains(transcript_path.as_str()));
        assert!(output.ends_with('y'));
    }
}
