use super::*;

#[derive(Clone, Copy)]
pub(super) enum SlotReservation {
    Until(tokio::time::Instant),
    // Ignore the pre-answer dashboard generation until the launch is visible.
    Handoff(u64),
    // A serial prompt or an answered continuation awaiting admission.
    Reserved,
}

pub(super) struct ActiveTask {
    pub(super) progress: crate::agent_progress::Progress,
    pub(super) phase: ActiveTaskPhase,
    pub(super) launch_id: Option<Uuid>,
    pub(super) worker_exited: bool,
    pub(super) reservation: Option<SlotReservation>,
    pub(super) answer_order: Option<u64>,
    pub(super) stop_requested: bool,
    pub(super) cancellation_token: CancellationToken,
    pub(super) tab_id: Option<u64>,
    pub(super) task_id: Option<Uuid>,
    pub(super) task_dir: Option<Utf8PathBuf>,
    pub(super) last_activity_at: Option<OffsetDateTime>,
    pub(super) rate_limit_started_at: Option<Instant>,
    pub(super) workflow_id: String,
    pub(super) prompt: Option<String>,
    pub(super) detached: bool,
    pub(super) diagnostic: bool,
    pub(super) fix_progress: Option<(Uuid, &'static str)>,
    pub(super) serial_predecessors: Vec<Uuid>,
    pub(super) log_tail: Vec<String>,
    pub(super) semantic_transcript: ActiveTaskSemanticTranscriptState,
    pub(super) terminal: ActiveTaskTerminalState,
    pub(super) steering: Option<crate::workflow_steering::Subscription>,
    pub(super) live_answer_sender: Option<mpsc::UnboundedSender<HarnessLiveAnswer>>,
    pub(super) pending_live_question: Option<LiveUserQuestion>,
    pub(super) submitted_live_question_path: Option<String>,
    pub(super) queued_live_questions: VecDeque<LiveUserQuestion>,
    pub(super) limit_risk_accepted: bool,
    pub(super) pending_limit_risk_confirmation: Option<String>,
    pub(super) error: Option<String>,
    pub(super) suppress_step_failure_dialog_on_finish: bool,
}

pub(super) struct TaskTranscriptReplayCache {
    pub(super) path: Utf8PathBuf,
    pub(super) file_len: u64,
    pub(super) modified: Option<SystemTime>,
    pub(super) terminal_size: HarnessTerminalSize,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: Option<usize>,
    pub(super) has_running_commands: bool,
    pub(super) parser: vt100::Parser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LiveSemanticTranscriptRenderCacheKey {
    pub(super) direct_offsets: BTreeMap<Uuid, usize>,
    pub(super) version: u64,
    pub(super) fold_signature: u64,
    pub(super) palette: ThemePalette,
    pub(super) viewport_width: u16,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: Option<usize>,
}

#[derive(Debug, Clone)]
pub(super) struct LiveSemanticTranscriptRenderCache {
    pub(super) images: model_images::Projection,
    pub(super) positions: WorkflowRows,
    pub(super) links: Vec<DocumentLink>,
    pub(super) call_rows: Vec<std::ops::Range<usize>>,
    pub(super) key: LiveSemanticTranscriptRenderCacheKey,
    pub(super) text: Text<'static>,
    pub(super) line_count: usize,
    pub(super) header_lines: Vec<(usize, FoldId)>,
    pub(super) rebuild_count: u64,
    pub(super) has_running_commands: bool,
}

#[derive(Debug, Clone)]
pub(super) struct LiveUserQuestion {
    pub(crate) explain: Option<Box<crate::user_questions::ExplainIdentity>>,
    pub(super) step_id: String,
    pub(super) question: String,
    pub(super) options: Vec<UserQuestionOption>,
    pub(super) kind: HarnessQuestionKind,
    pub(super) restored_indices: Vec<usize>,
}

pub(super) fn active_task_parser(size: HarnessTerminalSize) -> vt100::Parser {
    vt100::Parser::new(
        size.rows.max(1),
        size.cols.max(1),
        ACTIVE_TASK_SCROLLBACK_LIMIT,
    )
}

pub(super) struct ActiveTaskTerminalState {
    size: HarnessTerminalSize,
    parser: vt100::Parser,
    raw_bytes: Vec<u8>,
    pending_bytes: Vec<u8>,
    parser_dirty: bool,
}

impl ActiveTaskTerminalState {
    pub(super) fn new(size: HarnessTerminalSize) -> Self {
        Self {
            size,
            parser: active_task_parser(size),
            raw_bytes: Vec::new(),
            pending_bytes: Vec::new(),
            parser_dirty: false,
        }
    }

    #[cfg(test)]
    pub(super) fn size(&self) -> HarnessTerminalSize {
        self.size
    }

    #[cfg(test)]
    pub(super) fn pending_bytes(&self) -> &[u8] {
        &self.pending_bytes
    }

    #[cfg(test)]
    pub(super) fn raw_bytes(&self) -> &[u8] {
        &self.raw_bytes
    }

    #[cfg(test)]
    pub(super) fn parser_dirty(&self) -> bool {
        self.parser_dirty
    }

    pub(super) fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    pub(super) fn append_output(&mut self, bytes: &[u8]) {
        self.raw_bytes.extend_from_slice(bytes);
        if self.raw_bytes.len() > ACTIVE_TASK_RAW_BUFFER_LIMIT {
            let overflow = self.raw_bytes.len() - ACTIVE_TASK_RAW_BUFFER_LIMIT;
            self.raw_bytes.drain(0..overflow);
            self.mark_parser_dirty();
        }

        self.pending_bytes.extend_from_slice(bytes);
        if self.pending_bytes.len() > ACTIVE_TASK_RAW_BUFFER_LIMIT {
            self.pending_bytes.clear();
            self.mark_parser_dirty();
        }
    }

    pub(super) fn resize(&mut self, size: HarnessTerminalSize) {
        if self.size == size {
            return;
        }
        self.size = size;
        self.mark_parser_dirty();
    }

    pub(super) fn mark_dirty_if_parser_size_mismatch(&mut self) {
        let (rows, cols) = self.parser.screen().size();
        if rows != self.size.rows || cols != self.size.cols {
            self.mark_parser_dirty();
        }
    }

    pub(super) fn sync_parser(&mut self) {
        if self.parser_dirty {
            let mut parser = active_task_parser(self.size);
            parser.process(&self.raw_bytes);
            self.parser = parser;
            self.pending_bytes.clear();
            self.parser_dirty = false;
            return;
        }

        if !self.pending_bytes.is_empty() {
            self.parser.process(&self.pending_bytes);
            self.pending_bytes.clear();
        }
    }

    pub(super) fn set_scrollback(&mut self, scrollback: usize) {
        self.parser.screen_mut().set_scrollback(scrollback);
    }

    fn mark_parser_dirty(&mut self) {
        self.parser_dirty = true;
    }
}

pub(super) struct ActiveTaskSemanticTranscriptState {
    pub(super) boundary: u64,
    pub(super) request: Option<Uuid>,
    pub(super) queued_history: Option<TranscriptFoldState>,
    pub(super) retry_history: Option<std::time::Instant>,
    pub(super) history: Option<SemanticTranscriptSource>,
    events: Vec<crate::artifacts::TranscriptEvent>,
    overflow: SemanticOverflowStats,
    version: u64,
    pub(super) render_cache: Option<LiveSemanticTranscriptRenderCache>,
    pub(super) step_id: Option<String>,
    transcript_path: Option<Utf8PathBuf>,
}

impl ActiveTaskSemanticTranscriptState {
    pub(super) fn new() -> Self {
        Self {
            boundary: 0,
            request: None,
            queued_history: None,
            retry_history: None,
            history: None,
            events: Vec::new(),
            overflow: SemanticOverflowStats::default(),
            version: 0,
            render_cache: None,
            step_id: None,
            transcript_path: None,
        }
    }

    pub(super) fn bind(
        &mut self,
        step_id: String,
        transcript_path: Option<Utf8PathBuf>,
        source: Option<SemanticTranscriptSource>,
    ) {
        self.boundary = 0;
        self.request = None;
        self.queued_history = None;
        self.retry_history = None;
        self.history = None;
        self.events.clear();
        self.overflow = SemanticOverflowStats::default();
        self.render_cache = None;
        self.step_id = Some(step_id);
        self.transcript_path = transcript_path;
        self.version = self.version.wrapping_add(1);
        let Some(source) = source else {
            return;
        };
        let transcript_path = self.transcript_path_label();
        if let Some(warning) = source.warning {
            self.append_event(
                crate::artifacts::TranscriptEvent::agent(format!("{warning}\n\n")),
                &transcript_path,
            );
        }
        for event in source.events {
            self.append_event(event, &transcript_path);
        }
    }

    pub(super) fn accepts_step(&self, step_id: &str) -> bool {
        self.step_id.as_deref().is_none_or(|bound| bound == step_id)
    }

    pub(super) fn bind_unannounced_step(&mut self, step_id: &str) {
        if self.step_id.is_none() {
            self.step_id = Some(step_id.to_owned());
        }
    }

    pub(super) fn transcript_path(&self) -> Option<&Utf8Path> {
        self.transcript_path.as_deref()
    }

    pub(super) fn transcript_path_label(&self) -> String {
        self.transcript_path.as_ref().map_or_else(
            || "task transcript artifacts".to_owned(),
            ToString::to_string,
        )
    }

    pub(super) fn append_event(
        &mut self,
        event: crate::artifacts::TranscriptEvent,
        transcript_path: &str,
    ) {
        append_bounded_semantic_event(&mut self.events, event, &mut self.overflow, transcript_path);
        self.version = self.version.wrapping_add(1);
    }

    pub(super) fn detach_history(&mut self) {
        self.request = None;
        self.queued_history = None;
        self.retry_history = None;
        self.history = None;
        self.render_cache = None;
        self.version = self.version.wrapping_add(1);
    }

    pub(super) fn publish_history(&mut self, history: SemanticTranscriptSource) {
        self.history = Some(history);
        self.version = self.version.wrapping_add(1);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.history.is_none() && self.events.is_empty()
    }

    pub(super) fn events(&self) -> &[crate::artifacts::TranscriptEvent] {
        &self.events
    }

    // A newer announced boundary can still be loading when the tab is saved.
    // Number fallback events from the same persisted prefix we rendered.
    pub(super) fn live_event_start(&self) -> usize {
        let prefix = self.history.as_ref().map_or(0, |history| {
            history
                .window
                .as_ref()
                .map_or(self.boundary, |window| window.size)
        });
        prefix as usize + self.overflow.dropped_events
    }

    pub(super) fn version(&self) -> u64 {
        self.version
    }

    pub(super) fn overflow(&self) -> SemanticOverflowStats {
        self.overflow
    }

    pub(super) fn render_cache(&self) -> Option<&LiveSemanticTranscriptRenderCache> {
        self.render_cache.as_ref()
    }

    pub(super) fn render_cache_matches(
        &mut self,
        key: &LiveSemanticTranscriptRenderCacheKey,
    ) -> bool {
        if let Some(cache) = self.render_cache.as_mut()
            && let Some(frame) = key.animation_frame
            && cache.key.animation_frame != Some(frame)
            && cache.key.icon_mode == key.icon_mode
        {
            animate_headers(&mut cache.text, &cache.header_lines, key.icon_mode, frame);
            cache.key.animation_frame = Some(frame);
        }
        self.render_cache
            .as_ref()
            .is_some_and(|cache| cache.key == *key)
    }

    pub(super) fn next_render_cache_rebuild_count(&self) -> u64 {
        self.render_cache
            .as_ref()
            .map_or(1, |cache| cache.rebuild_count.saturating_add(1))
    }

    pub(super) fn update_render_cache(&mut self, cache: LiveSemanticTranscriptRenderCache) {
        self.render_cache = Some(cache);
    }
}

impl ActiveTask {
    pub(super) fn slot_reserved(&self) -> bool {
        match self.reservation {
            Some(SlotReservation::Until(deadline)) => tokio::time::Instant::now() < deadline,
            Some(SlotReservation::Handoff(_) | SlotReservation::Reserved) => true,
            None => false,
        }
    }

    pub(super) fn has_worker(&self) -> bool {
        !self.worker_exited
            && (self.phase == ActiveTaskPhase::Running || self.live_answer_sender.is_some())
    }

    pub(super) fn occupies_slot(&self) -> bool {
        self.slot_reserved() || self.has_worker()
    }

    pub(super) fn is_starting(&self, run: Option<&RecentTask>) -> bool {
        self.live_answer_sender.is_some()
            && !self.worker_exited
            && self.pending_limit_risk_confirmation.is_none()
            && run.is_none_or(|run| run.metadata.status == TaskStatus::Queued)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queued(
        task_id: Uuid,
        task_dir: Utf8PathBuf,
        workflow_id: String,
        prompt: Option<String>,
        tab_id: Option<u64>,
        terminal_size: HarnessTerminalSize,
        detached: bool,
    ) -> Self {
        Self {
            phase: ActiveTaskPhase::Queued,
            launch_id: None,
            worker_exited: false,
            reservation: None,
            answer_order: None,
            stop_requested: false,
            cancellation_token: CancellationToken::new(),
            tab_id,
            task_id: Some(task_id),
            task_dir: Some(task_dir),
            last_activity_at: None,
            rate_limit_started_at: None,
            workflow_id,
            prompt,
            detached,
            diagnostic: false,
            fix_progress: None,
            serial_predecessors: Vec::new(),
            log_tail: Vec::new(),
            progress: Default::default(),
            semantic_transcript: ActiveTaskSemanticTranscriptState::new(),
            terminal: ActiveTaskTerminalState::new(terminal_size),
            steering: None,
            live_answer_sender: None,
            pending_live_question: None,
            submitted_live_question_path: None,
            queued_live_questions: VecDeque::new(),
            limit_risk_accepted: false,
            pending_limit_risk_confirmation: None,
            error: None,
            suppress_step_failure_dialog_on_finish: false,
        }
    }

    pub(super) fn cancel(&mut self) {
        self.rate_limit_started_at = None;
        self.cancellation_token.cancel();
    }

    pub(super) fn append_semantic_transcript_event(
        &mut self,
        step_id: &str,
        event: crate::artifacts::TranscriptEvent,
    ) {
        if !self.semantic_transcript.accepts_step(step_id) {
            return;
        }
        self.semantic_transcript.bind_unannounced_step(step_id);
        let transcript_path = self.semantic_transcript.transcript_path_label();
        self.semantic_transcript
            .append_event(event, &transcript_path);
    }

    #[cfg(test)]
    pub(super) fn running_for_test(
        workflow_id: String,
        prompt: Option<String>,
        tab_id: Option<u64>,
        terminal_size: HarnessTerminalSize,
        detached: bool,
    ) -> Self {
        let mut active = Self::queued(
            Uuid::nil(),
            Utf8PathBuf::from(".forgra/test-active-task"),
            workflow_id,
            prompt,
            tab_id,
            terminal_size,
            detached,
        );
        active.phase = ActiveTaskPhase::Running;
        active.task_id = None;
        active.task_dir = None;
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::TranscriptEvent;

    fn terminal_size(rows: u16, cols: u16) -> HarnessTerminalSize {
        HarnessTerminalSize { rows, cols }
    }

    #[test]
    fn terminal_append_trims_buffers_and_marks_parser_dirty() {
        let mut terminal = ActiveTaskTerminalState::new(terminal_size(10, 80));
        let bytes = vec![b'x'; ACTIVE_TASK_RAW_BUFFER_LIMIT + 32];

        terminal.append_output(&bytes);

        assert_eq!(terminal.raw_bytes().len(), ACTIVE_TASK_RAW_BUFFER_LIMIT);
        assert!(terminal.pending_bytes().is_empty());
        assert!(terminal.parser_dirty());
    }

    #[test]
    fn terminal_resize_updates_size_and_marks_parser_dirty() {
        let initial = terminal_size(10, 80);
        let resized = terminal_size(16, 100);
        let mut terminal = ActiveTaskTerminalState::new(initial);

        terminal.resize(resized);

        assert_eq!(terminal.size(), resized);
        assert!(terminal.parser_dirty());
    }

    #[test]
    fn terminal_parser_sync_processes_pending_or_rebuilds_dirty_parser() {
        let mut terminal = ActiveTaskTerminalState::new(terminal_size(10, 80));
        terminal.append_output(b"first chunk\r\n");

        terminal.sync_parser();

        assert!(terminal.pending_bytes().is_empty());
        assert!(!terminal.parser_dirty());
        assert!(terminal.screen().contents().contains("first chunk"));

        terminal.append_output(b"second chunk\r\n");
        assert!(!terminal.screen().contents().contains("second chunk"));

        terminal.sync_parser();

        assert!(terminal.pending_bytes().is_empty());
        assert!(!terminal.parser_dirty());
        assert!(terminal.screen().contents().contains("second chunk"));

        let resized = terminal_size(12, 72);
        terminal.resize(resized);
        terminal.append_output(b"third chunk\r\n");

        terminal.sync_parser();

        assert!(terminal.pending_bytes().is_empty());
        assert!(!terminal.parser_dirty());
        assert_eq!(terminal.screen().size(), (resized.rows, resized.cols));
        assert!(terminal.screen().contents().contains("third chunk"));
    }

    #[test]
    fn semantic_transcript_append_bumps_version_and_preserves_overflow() {
        let mut transcript = ActiveTaskSemanticTranscriptState::new();

        transcript.append_event(TranscriptEvent::agent("first event"), "test transcript");

        assert_eq!(transcript.version(), 1);
        assert_eq!(transcript.events().len(), 1);

        for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
            transcript.append_event(
                TranscriptEvent::tool_output(
                    Some(format!("method-{index}")),
                    Some(format!("name-{index}")),
                    format!("semantic event {index}"),
                ),
                "test transcript",
            );
        }

        assert_eq!(
            transcript.version(),
            SEMANTIC_TRANSCRIPT_EVENT_LIMIT as u64 + 6
        );
        assert!(transcript.events().len() <= SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 1);
        assert!(transcript.overflow().dropped_events > 0);
        assert!(semantic_overflow_marker_body(&transcript.events()[0]).is_some());
    }
}
