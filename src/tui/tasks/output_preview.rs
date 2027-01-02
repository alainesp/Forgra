use super::*;
use crate::artifacts::TranscriptEvent;

impl AnswerPart {
    pub(in crate::tui) fn render(self, frame: &mut Frame<'_>, area: Rect, palette: ThemePalette) {
        if area.height < 2 {
            return;
        }
        let available = usize::from(area.width.saturating_sub(2));
        let mut label = format!(" Answer part {} of {} ", self.number, self.count);
        if label.len() > available {
            label = format!("{}/{}", self.number, self.count);
        }
        if label.len() <= available {
            let width = label.len() as u16;
            let border = Rect::new(area.right() - 1 - width, area.bottom() - 1, width, 1);
            frame.render_widget(Span::styled(label, palette.muted_style()), border);
        }
    }
}

#[derive(Debug, Default)]
pub(in crate::tui) struct TaskArtifactView {
    pub(super) retry_after: Option<std::time::Instant>,
    pub(super) loaded: bool,
    pub(in crate::tui) request: Option<Uuid>,
    pub(super) requested: Option<(u64, u64)>,
    pub(super) source: Option<std::sync::Arc<ArtifactPreviewSource>>,
    pub(super) revision: u64,
    pub(super) navigation: preview_layout::Navigation,
    pub(super) live_suffix: Option<(usize, std::sync::Arc<[TranscriptEvent]>)>,
    // None follows the tail. A paused view remembers its top wrapped row.
    pub(in crate::tui::tasks) scroll: Option<usize>,
    pub(in crate::tui) folds: TranscriptFoldState,
}

impl TaskArtifactView {
    pub(super) fn indexed_workflow(&self) -> bool {
        matches!(self.source.as_deref(), Some(ArtifactPreviewSource {
            content: TranscriptAwareContent::Semantic(source), ..
        }) if source.window.is_some())
    }

    pub(in crate::tui) fn toggle(&mut self, id: FoldId) {
        if let Some(ArtifactPreviewSource {
            content: TranscriptAwareContent::Semantic(source),
            ..
        }) = self.source.as_deref()
        {
            self.folds.pin_section(&source.page_counts);
        }
        self.retry_after = None;
        self.folds.toggle(id);
    }

    pub(in crate::tui) fn change_page(
        &mut self,
        cache: &TaskArtifactPreviewCache,
        top: usize,
        height: usize,
        delta: isize,
    ) -> bool {
        let Some(ArtifactPreviewSource {
            content: TranscriptAwareContent::Semantic(source),
            ..
        }) = self.source.as_deref()
        else {
            return false;
        };
        if source.window.is_some() && self.request.is_some() {
            self.folds.movement.delta = self.folds.movement.delta.saturating_add(delta);
            return true;
        }
        if self.request.is_some() {
            if delta < 0 {
                self.folds.pin_section(&source.page_counts);
            }
            return false;
        }
        let paged = self.folds.change_page(
            &cache.semantic_header_lines,
            &cache.call_rows,
            &source.page_counts,
            cache.line_count,
            top..top.saturating_add(height),
            delta,
        );
        if !paged && source.window.is_some() {
            self.folds.movement.delta = self.folds.movement.delta.saturating_add(delta);
            return true;
        }
        paged
    }

    pub(in crate::tui) fn page_top(
        &mut self,
        cache: &TaskArtifactPreviewCache,
        height: usize,
    ) -> Option<usize> {
        if self.request.is_some() {
            return None;
        }
        self.folds
            .page_top(&cache.semantic_header_lines, &cache.call_rows, height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct TaskArtifactPreviewCacheKey {
    pub(super) workflow_fix_report: bool,
    pub(super) workflow_output: bool,
    pub(super) direct_offsets: BTreeMap<Uuid, usize>,
    pub(in crate::tui) path: Utf8PathBuf,
    pub(in crate::tui) file: FileSignature,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) markdown_options: MarkdownPreviewOptions,
    pub(in crate::tui) transcript_fold_signature: u64,
    pub(in crate::tui) preview_width: u16,
    pub(super) terminal_size: Option<HarnessTerminalSize>,
    pub(in crate::tui) animation_frame: Option<usize>,
}

pub(in crate::tui) struct TaskArtifactPreviewCache {
    pub(in crate::tui) images: model_images::Projection,
    pub(super) positions: WorkflowRows,
    pub(super) suffix_signatures: Vec<u64>,
    pub(super) terminal: Option<Box<vt100::Parser>>,
    pub(in crate::tui) links: Vec<DocumentLink>,
    pub(in crate::tui) answer_part: Option<AnswerPart>,
    pub(in crate::tui) call_rows: Vec<std::ops::Range<usize>>,
    pub(in crate::tui) key: TaskArtifactPreviewCacheKey,
    pub(in crate::tui) text: Text<'static>,
    pub(in crate::tui) line_count: usize,
    pub(in crate::tui) semantic_header_lines: Vec<(usize, FoldId)>,
    pub(in crate::tui) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

impl TaskArtifactPreviewCache {
    pub(in crate::tui) fn viewport_headers(&self, top: usize, height: u16) -> Vec<(usize, FoldId)> {
        let headers = &self.semantic_header_lines;
        let start = headers.partition_point(|(row, _)| *row < top);
        let end = headers.partition_point(|(row, _)| *row < top.saturating_add(height.into()));
        headers[start..end].to_vec()
    }
}

pub(in crate::tui::tasks) struct ArtifactPreviewRender {
    positions: WorkflowRows,
    pub(super) links: Vec<DocumentLink>,
    pub(super) answer_part: Option<AnswerPart>,
    pub(super) calls: Vec<std::ops::Range<usize>>,
    pub(super) messages: Vec<UserMessage>,
    pub(in crate::tui::tasks) text: Text<'static>,
    pub(in crate::tui::tasks) semantic_header_lines: Vec<(usize, FoldId)>,
    pub(in crate::tui::tasks) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

#[derive(Debug)]
pub(in crate::tui) struct ArtifactPreviewSource {
    pub(super) translated: Option<Box<TranscriptFoldState>>,
    pub(in crate::tui::tasks) content: TranscriptAwareContent,
    pub(super) replay: Option<Vec<u8>>,
    pub(super) total_size: u64,
    tail_bytes: Option<u64>,
}

impl ArtifactPreviewSource {
    pub(super) fn same_preview(&self, other: &Self) -> bool {
        self.total_size == other.total_size
            && self.tail_bytes == other.tail_bytes
            && self.replay == other.replay
            && match (&self.content, &other.content) {
                (TranscriptAwareContent::Plain(a), TranscriptAwareContent::Plain(b)) => a == b,
                (TranscriptAwareContent::Semantic(a), TranscriptAwareContent::Semantic(b)) => {
                    a.window == b.window
                        && a.events == b.events
                        && a.event_offsets == b.event_offsets
                        && a.answer_part == b.answer_part
                        && a.warning == b.warning
                        && a.page_counts == b.page_counts
                        && a.indexes.is_empty() == b.indexes.is_empty()
                        && a.terminal_bytes == b.terminal_bytes
                }
                _ => false,
            }
    }

    // Indexed transcripts already deliver bounded pages and have their own
    // fold and detail requests. Their on-disk length isn't the layout size.
    pub(super) fn needs_layout_worker(&self) -> bool {
        self.total_size > preview_layout::INLINE
            && !matches!(&self.content, TranscriptAwareContent::Semantic(source) if !source.indexes.is_empty())
    }

    pub(super) fn notice(message: String) -> Self {
        Self {
            translated: None,
            content: TranscriptAwareContent::Plain(message.into_bytes()),
            replay: None,
            total_size: 0,
            tail_bytes: None,
        }
    }

    pub(super) fn load(
        path: &Utf8Path,
        folds: &TranscriptFoldState,
        session: Option<&InteractiveSessionRecord>,
    ) -> Result<Self, String> {
        let total_size = fs::metadata(path).map_err(|error| error.to_string())?.len();
        if let Some(history) = indexed_session_history(path, folds, false, None, 0, session)
            .map_err(|error| format!("{error:#}"))?
        {
            return Ok(Self {
                translated: None,
                content: TranscriptAwareContent::Semantic(Box::new(history)),
                replay: None,
                total_size,
                tail_bytes: None,
            });
        }
        let mut source = read_artifact_preview_source(path, FILE_SIZE_LIMIT)?;
        if artifact_name_is_transcript(path.as_str()) {
            source.replay = Some(task_transcript_replay_render(path, IconMode::default(), 0).bytes);
        }
        Ok(source)
    }

    pub(in crate::tui) fn session(
        path: &Utf8Path,
        record: &InteractiveSessionRecord,
    ) -> Option<std::sync::Arc<Self>> {
        let mut source = read_artifact_preview_source(path, FILE_SIZE_LIMIT).ok()?;
        source.project_session(record)?;
        Some(std::sync::Arc::new(source))
    }

    pub(super) fn project_session(&mut self, record: &InteractiveSessionRecord) -> Option<()> {
        let TranscriptAwareContent::Semantic(history) = &mut self.content else {
            return None;
        };
        if record.needs_transcript_replay() {
            restore_preview_steering(history, record);
        }
        crate::tui::codex_session::project_saved_commands(record, &mut history.events);
        if let std::borrow::Cow::Owned(mut events) =
            crate::tui::codex_session::conversation_events(&history.events, record.harness)
        {
            // render_blocks projects named revisions after reading their
            // identities. Keep them intact until that point.
            for (projected, raw) in events.iter_mut().zip(&history.events) {
                if streamed_message(raw) && !matches!(raw, TranscriptEvent::Agent { .. }) {
                    projected.clone_from(raw);
                }
            }
            history.events = events;
        }
        Some(())
    }

    pub(in crate::tui::tasks) fn tail_banner(&self) -> Option<String> {
        self.tail_bytes.map(|tail_bytes| {
            format!(
                "Showing last {} of {}.",
                format_byte_size(tail_bytes),
                format_byte_size(self.total_size)
            )
        })
    }
}

pub(in crate::tui::tasks) fn renderable_artifact_text(
    key: &TaskArtifactPreviewCacheKey,
    snapshot: Option<&ArtifactPreviewSource>,
    fold_state: &mut TranscriptFoldState,
    animation_frame: usize,
    previous: &[(usize, FoldId)],
) -> ArtifactPreviewRender {
    fn plain(text: Text<'static>) -> ArtifactPreviewRender {
        ArtifactPreviewRender {
            positions: WorkflowRows::default(),
            links: vec![],
            answer_part: None,
            text,
            calls: Vec::new(),
            messages: Vec::new(),
            semantic_header_lines: Vec::new(),
            has_running_commands: false,
            terminal_stream: false,
        }
    }
    let path = key.path.as_path();
    let palette = key.palette;
    let markdown_options = key.markdown_options;
    let loaded;
    let source = if let Some(snapshot) = snapshot {
        snapshot
    } else {
        loaded = match read_artifact_preview_source(path, FILE_SIZE_LIMIT) {
            Ok(source) => source,
            Err(error) => return plain(Text::from(error)),
        };
        &loaded
    };
    let tail_banner = source.tail_banner();
    let mut warning = None;
    let mut render = match &source.content {
        TranscriptAwareContent::Semantic(semantic) => {
            if semantic.indexes.is_empty()
                && let Some(&start) = semantic.event_offsets.first()
            {
                fold_state.retain_from(start, previous);
            }
            warning = semantic.warning.clone();
            fold_state.groups = semantic
                .window
                .as_ref()
                .map(|w| w.groups.clone())
                .unwrap_or_default();
            let rendered = render_semantic_at(
                &semantic.events,
                fold_state,
                palette,
                SemanticTranscriptRenderOptions {
                    preceding_prompt: semantic.preceding_prompt.as_deref(),
                    direct_offsets: Some(&key.direct_offsets),
                    harness: None,
                    viewport_width: Some(usize::from(key.preview_width)),
                    copy_markdown: false,
                    agent_markdown: Some(markdown_options),
                    icon_mode: key.icon_mode,
                    animation_frame,
                },
                |index| semantic.event_offsets[index],
            );
            ArtifactPreviewRender {
                positions: rendered.positions,
                links: document_links(&rendered.documents),
                answer_part: semantic.answer_part,
                calls: rendered.call_lines,
                messages: rendered.messages,
                text: rendered.text,
                semantic_header_lines: rendered.header_lines,
                has_running_commands: rendered.has_running_commands,
                terminal_stream: semantic.terminal_bytes.is_some()
                    && artifact_name_is_transcript(path.as_str()),
            }
        }
        TranscriptAwareContent::Plain(bytes) => {
            let mut source = String::from_utf8_lossy(bytes);
            if key.workflow_fix_report && tail_banner.is_none() {
                crate::tui::fix::hide_legacy_workflow_retry(source.to_mut());
            }
            let marked = transcript_source_has_markers(&source);
            let mut preview = if marked {
                plain(transcript_artifact_preview_text(&source, palette))
            } else {
                let source_text = sanitize_plain_text(&source);
                let mut links = vec![];
                let mut slots = model_images::Slots::default();
                let text = if path.extension() == Some("md") || path.extension() == Some("markdown")
                {
                    let lines = source_text.lines().map(str::to_owned).collect::<Vec<_>>();
                    let mut doc =
                        markdown_preview_text_with_source_map(&lines, palette, markdown_options);
                    let text = std::mem::take(&mut doc.text);
                    let docs = [(0, doc)];
                    if key.workflow_output
                        && matches!(
                            path.file_name(),
                            Some("output.md" | "plan.md" | "replan.md")
                        )
                    {
                        slots.result = true;
                        slots.collect(&docs);
                    }
                    links = document_links(&docs);
                    text
                } else {
                    let pretty = if path.extension() == Some("json") {
                        serde_json::from_str::<serde_json::Value>(&source_text)
                            .and_then(|value| serde_json::to_string_pretty(&value))
                            .ok()
                    } else {
                        None
                    };
                    // Never interpret a truncated tail or a malformed artifact
                    // as model prose just because one line resembles a field.
                    let workflow_json = key.workflow_output
                        && path.file_name() == Some("output.json")
                        && pretty.is_some()
                        && tail_banner.is_none();
                    let rendered = pretty.unwrap_or(source_text);
                    let lines = rendered.lines().map(str::to_owned).collect::<Vec<_>>();
                    let mut text =
                        highlighted_file_text_without_line_numbers(path, &lines, palette);
                    if workflow_json {
                        let mut docs = Vec::new();
                        let highlighted = std::mem::take(&mut text.lines);
                        for (line, original) in lines.iter().zip(highlighted) {
                            if let Some((label, field)) = image_history::json_image_field(line) {
                                let mut doc = assistant_preview(&field, palette, markdown_options);
                                text.lines.push(Line::raw(format!("{label}:")));
                                let start = text.lines.len();
                                text.lines.append(&mut doc.text.lines);
                                docs.push((start, doc));
                            } else {
                                text.lines.push(original);
                            }
                        }
                        if !docs.is_empty() {
                            slots.result = true;
                            slots.collect(&docs);
                            links = document_links(&docs);
                        }
                    }
                    text
                };
                let mut result = plain(text);
                result.positions.images = slots;
                result.links = links;
                result
            };
            preview.terminal_stream = artifact_name_is_transcript(path.as_str())
                && ((!marked
                    && source.contains("\"type\"")
                    && normalize_codex_jsonl_display_text(&source).is_some())
                    || contains_terminal_controls(&visible_transcript_bytes(bytes.clone())));
            preview
        }
    };
    if let Some(warning) = warning {
        prepend_artifact_preview_banner(&mut render, warning, palette.warning);
    }
    if let Some(banner) = tail_banner {
        prepend_artifact_preview_banner(&mut render, banner, palette.muted);
    }
    render
}

#[cfg(test)]
#[test]
fn legacy_prompt_replacement_preserves_preview_offsets() {
    let dir = crate::test_support::TestTempDir::new().unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "test".into(),
        Utf8PathBuf::from_path_buf(dir.path().into()).unwrap(),
        None,
        vec![],
        vec![],
        1,
    );
    record.push_pending_turn(None, None);
    let turn = &mut record.turns[0];
    turn.turn_generation = Some(1);
    turn.acp_launch = Some(InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        skill_source: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        submitted: None,
        display_prompt: None,
        prompt: "original".into(),
        skill: None,
        preset: InteractivePreset::Plan,
        harness_options: Default::default(),
        image_attachments: vec![],
    });
    assert!(record.needs_transcript_replay());
    let mut source = SemanticTranscriptSource {
        window: None,
        includes_ask_answer: false,
        answer_part: None,
        preceding_prompt: None,
        preceding_bytes: 0,
        continues: false,
        body_lengths: Vec::new(),
        page_counts: Default::default(),
        indexes: Vec::new(),
        events: vec![
            codex_session_prompt_marker_event(1, "generated instructions and original").unwrap(),
            crate::artifacts::TranscriptEvent::agent("reply"),
        ],
        event_offsets: vec![20, 200],
        warning: None,
        terminal_bytes: None,
    };
    restore_preview_steering(&mut source, &record);
    assert_eq!(native_prompt_text(&source.events[0]), Some("original"));
    assert_eq!(source.event_offsets, [20, 200]);
}

pub(in crate::tui) fn restore_preview_steering(
    source: &mut SemanticTranscriptSource,
    record: &InteractiveSessionRecord,
) {
    // Steering is stored in session metadata. Replay can split a coalesced
    // event, so keep each original record's byte offset for its fold keys.
    let mut records = source
        .events
        .iter()
        .zip(&source.event_offsets)
        .filter(|(event, _)| !is_steering_event(event))
        .map(|(event, &offset)| (offset, event.body().len().max(1)))
        .collect::<Vec<_>>()
        .into_iter();
    let lengths = source
        .events
        .iter()
        .zip(&source.body_lengths)
        .filter(|(e, _)| !is_steering_event(e))
        .map(|(_, n)| n.clone())
        .collect::<Vec<_>>();
    source.events.retain(|event| !is_steering_event(event));
    record.replay_indexed_steering(
        &mut source.events,
        &lengths,
        source.preceding_prompt.as_deref(),
        source.preceding_bytes,
        source.continues,
    );
    source.event_offsets.clear();
    let (mut offset, mut remaining) = (0, 0);
    for event in &mut source.events {
        if is_steering_event(event) {
            *event.body_mut() = sanitize_plain_text(event.body());
            source.event_offsets.push(offset);
            continue;
        }
        if remaining == 0 {
            (offset, remaining) = records.next().expect("replayed event has a source record");
        }
        source.event_offsets.push(offset);
        // A replaced legacy marker consumes its whole source record,
        // regardless of the length of the displayed prompt.
        let len = if native_prompt_text(event).is_some() {
            remaining
        } else {
            event.body().len().max(1)
        };
        offset += len;
        remaining -= len;
    }
}

pub(in crate::tui::tasks) fn read_artifact_preview_source(
    path: &Utf8Path,
    size_limit: u64,
) -> Result<ArtifactPreviewSource, String> {
    let source =
        read_transcript_aware_tail(path, size_limit, SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT)?;
    Ok(ArtifactPreviewSource {
        translated: None,
        content: source.content,
        replay: None,
        total_size: source.total_size,
        tail_bytes: source.truncated.then_some(source.read_size),
    })
}

fn prepend_artifact_preview_banner(
    render: &mut ArtifactPreviewRender,
    banner: String,
    color: Color,
) {
    render.text.lines.insert(
        0,
        Line::from(Span::styled(banner, Style::default().fg(color))),
    );
    render.positions.images.map(|row| row + 1);
    for (row, _) in &mut render.positions.blocks {
        *row += 1;
    }
    for link in &mut render.links {
        link.row += 1;
        if let Some(row) = &mut link.anchor_row {
            *row += 1;
        }
    }
    for call in &mut render.calls {
        call.start += 1;
        call.end += 1;
    }
    for message in &mut render.messages {
        message.lines.start += 1;
        message.lines.end += 1;
    }
    render.semantic_header_lines = render
        .semantic_header_lines
        .iter()
        .map(|(line, event)| (line.saturating_add(1), *event))
        .collect();
}

#[cfg(test)]
pub(in crate::tui) fn wrap_artifact_preview(
    text: &Text<'static>,
    headers: &[(usize, FoldId)],
    messages: &[UserMessage],
    width: u16,
) -> (Text<'static>, Vec<(usize, FoldId)>) {
    wrap_calls(
        text,
        headers,
        messages,
        width,
        &mut [],
        &mut [],
        &mut WorkflowRows::default(),
    )
}

pub(in crate::tui) fn wrap_calls(
    text: &Text<'static>,
    headers: &[(usize, FoldId)],
    messages: &[UserMessage],
    width: u16,
    calls: &mut [std::ops::Range<usize>],
    links: &mut [DocumentLink],
    positions: &mut WorkflowRows,
) -> (Text<'static>, Vec<(usize, FoldId)>) {
    let mut row_map = Vec::new();
    let track = !positions.blocks.is_empty();
    let map_links = !links.is_empty() || track || !positions.images.empty();
    let mut source_offset = 0;
    let mut calls = calls.iter_mut().peekable();
    let mut inside = false;
    let mut lines = Vec::new();
    let mut header_lines = Vec::new();
    let mut headers = headers.iter().peekable();
    let mut messages = messages.iter().peekable();
    let mut visual_line = 0_usize;
    for (source_line, line) in text.lines.iter().enumerate() {
        if map_links {
            row_map.push(visual_line);
        }
        let mut record = |start| {
            if track {
                positions.offsets.push(source_offset + start);
            }
        };
        let wrapped =
            if let Some(message) = messages.peek().filter(|m| m.lines.contains(&source_line)) {
                let rows = if let Some(edge) = &message.edge {
                    exchange_preview_with_offsets(line, usize::from(width), edge, &mut record)
                } else {
                    wrap_user_preview(
                        line,
                        usize::from(width),
                        message.indent,
                        source_line == message.lines.start,
                        &mut record,
                    )
                };
                if source_line + 1 == message.lines.end {
                    messages.next();
                }
                rows
            } else if track {
                soft_wrap_with_offsets(line, width, record)
            } else {
                soft_wrap_line(line, width)
            };
        if track {
            // Empty lines have no wrap callback.
            let length = line
                .spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum::<usize>();
            positions
                .offsets
                .resize(visual_line + wrapped.len(), source_offset);
            source_offset += length + 1;
        }
        while headers
            .peek()
            .is_some_and(|(header_line, _)| *header_line == source_line)
        {
            if let Some((_, event_index)) = headers.next() {
                header_lines.extend(
                    (0..wrapped.len())
                        .map(|offset| (visual_line.saturating_add(offset), *event_index)),
                );
            }
        }
        if !inside
            && let Some(call) = calls.peek_mut()
            && call.start == source_line
        {
            inside = true;
            call.start = visual_line;
        }
        visual_line = visual_line.saturating_add(wrapped.len());
        if calls.peek().is_some_and(|call| call.end == source_line + 1) {
            calls.next().unwrap().end = visual_line;
            inside = false;
        }
        lines.extend(wrapped);
    }
    positions
        .images
        .map(|line| row_map.get(line).copied().unwrap_or(visual_line));
    for (row, _) in &mut positions.blocks {
        *row = row_map.get(*row).copied().unwrap_or(visual_line);
    }
    positions.blocks.sort_by_key(|p| p.0);
    for link in links {
        link.row = row_map[link.row];
        link.anchor_row = link.anchor_row.and_then(|r| row_map.get(r).copied());
    }
    if lines.is_empty() {
        (Text::from(""), header_lines)
    } else {
        (Text::from(lines), header_lines)
    }
}

pub(in crate::tui) fn pin_call_header(
    text: &mut Text<'static>,
    headers: &mut Vec<(usize, FoldId)>,
    full: &Text<'static>,
    all: &[(usize, FoldId)],
    ranges: &[std::ops::Range<usize>],
    scroll: usize,
) {
    if text.lines.len() > 1
        && let Some(range) = ranges.get(ranges.partition_point(|r| r.end <= scroll))
        && range.start < scroll
        && let Some(&(_, id)) = all
            .get(all.partition_point(|(line, _)| *line < range.start))
            .filter(|(line, _)| *line == range.start)
    {
        text.lines[0] = full.lines[range.start].clone();
        headers.insert(0, (scroll, id));
    }
}

pub(in crate::tui) fn artifact_preview_viewport_text(
    wrapped: &Text<'static>,
    scroll: usize,
    viewport_height: u16,
) -> Text<'static> {
    if viewport_height == 0 || wrapped.lines.is_empty() {
        return Text::from("");
    }
    let start = scroll.min(wrapped.lines.len().saturating_sub(1));
    let visible_rows =
        usize::from(viewport_height).saturating_add(TASK_ARTIFACT_PREVIEW_OVERSCAN_ROWS);
    let end = start.saturating_add(visible_rows).min(wrapped.lines.len());
    Text::from(wrapped.lines[start..end].to_vec())
}

fn transcript_source_has_markers(source: &str) -> bool {
    crate::artifacts::transcript_source_has_semantic_markers(source)
}

fn transcript_artifact_preview_text(source: &str, palette: ThemePalette) -> Text<'static> {
    let mut lines = Vec::new();
    crate::artifacts::for_each_visible_transcript_segment(source, |kind, text| {
        let style = kind.map_or_else(
            || Style::default().fg(palette.text),
            |kind| transcript_stream_preview_style(kind, palette),
        );
        push_transcript_preview_text(&mut lines, &sanitize_plain_text(text), style);
    });
    if lines.is_empty() {
        Text::from("")
    } else {
        Text::from(lines)
    }
}

fn push_transcript_preview_text(lines: &mut Vec<Line<'static>>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if lines.is_empty() {
        lines.push(Line::from(Vec::<Span<'static>>::new()));
    }
    for segment in text.split_inclusive('\n') {
        let line_text = segment.strip_suffix('\n').unwrap_or(segment);
        if !line_text.is_empty() {
            lines
                .last_mut()
                .expect("transcript preview has a current line")
                .spans
                .push(Span::styled(line_text.to_owned(), style));
        }
        if segment.ends_with('\n') {
            lines.push(Line::from(Vec::<Span<'static>>::new()));
        }
    }
}

fn transcript_stream_preview_style(
    kind: crate::artifacts::TranscriptStreamKind,
    palette: ThemePalette,
) -> Style {
    match kind {
        crate::artifacts::TranscriptStreamKind::Stdout => Style::default().fg(palette.accent),
        crate::artifacts::TranscriptStreamKind::Stderr => Style::default().fg(palette.warning),
    }
}

pub(super) fn prepare_artifact(
    key: TaskArtifactPreviewCacheKey,
    session: Option<&ArtifactPreviewSource>,
    fold_state: &mut TranscriptFoldState,
    animation_frame: usize,
    previous: &[(usize, FoldId)],
) -> TaskArtifactPreviewCache {
    let width = key.preview_width;
    let mut render = renderable_artifact_text(&key, session, fold_state, animation_frame, previous);
    let key = TaskArtifactPreviewCacheKey {
        transcript_fold_signature: fold_state.signature(),
        animation_frame: render.has_running_commands.then_some(animation_frame),
        ..key
    };
    let (text, semantic_header_lines) = wrap_calls(
        &render.text,
        &render.semantic_header_lines,
        &render.messages,
        width,
        &mut render.calls,
        &mut render.links,
        &mut render.positions,
    );
    let line_count = text.lines.len();
    let terminal = if render.terminal_stream
        && let Some(size) = key.terminal_size
        && let Some(bytes) = session.and_then(|source| source.replay.as_deref())
    {
        let mut parser = saved_task_parser(size);
        parser.process(bytes);
        Some(Box::new(parser))
    } else {
        None
    };
    TaskArtifactPreviewCache {
        images: Default::default(),
        positions: render.positions,
        suffix_signatures: if artifact_name_is_transcript(key.path.as_str()) {
            transcript_suffix_signatures(&text)
        } else {
            Vec::new()
        },
        terminal,
        answer_part: render.answer_part,
        links: render.links,
        call_rows: render.calls,
        key,
        text,
        line_count,
        semantic_header_lines,
        has_running_commands: render.has_running_commands,
        terminal_stream: render.terminal_stream,
    }
}

#[cfg(test)]
#[test]
fn preview_limit_artifact_and_replay_boundaries() {
    let dir = crate::test_support::TestTempDir::new().unwrap();
    let path = Utf8Path::from_path(dir.path())
        .unwrap()
        .join("transcript.md");
    for size in [262_145, 2_097_152, 2_097_153] {
        let bytes = format!("head\n{}\ntail", "x".repeat(size - 10));
        fs::write(&path, &bytes).unwrap();
        let preview = read_artifact_preview_source(&path, FILE_SIZE_LIMIT).unwrap();
        let replay = task_transcript_replay_render(&path, IconMode::default(), 0).bytes;
        if size <= 2_097_152 {
            assert!(preview.tail_banner().is_none());
            assert_eq!(replay, bytes.as_bytes());
        } else {
            assert!(preview.tail_banner().is_some());
            assert!(replay.starts_with(b"Showing last 2.0 MB"));
            assert!(replay.ends_with(b"tail"));
        }
    }
}

#[cfg(test)]
#[test]
fn image_history_session_preview_keeps_owning_message_for_reused_receipt() {
    let (temp, store) = crate::tui::image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let path = root.join("transcript.md");
    fs::write(
        root.join("plot.png"),
        crate::tui::image_history::tests::sample(image::ImageFormat::Png),
    )
    .unwrap();
    let mut tracker = crate::codex_semantic::AssistantMessages::default();
    let mut log = String::new();
    let mut key = None;
    for text in ["First ![chart](plot.png)", "Corrected ![chart](plot.png)"] {
        let params = serde_json::json!({"item":{"type":"agentMessage","id":"a","text":text}});
        for event in tracker.observe_images("item/completed", &params, Some(&store)) {
            if crate::codex_semantic::assistant_marker(&event) {
                key = event.item_id().map(str::to_owned);
            }
            log += &crate::artifacts::encode_transcript_event(&event).unwrap();
        }
    }
    assert_eq!(log.matches(crate::tui::image_history::METHOD).count(), 1);
    fs::write(&path, log).unwrap();
    let source = ArtifactPreviewSource::session(&path, &record).unwrap();
    let TranscriptAwareContent::Semantic(history) = &source.content else {
        panic!()
    };
    assert!(
        history
            .events
            .iter()
            .any(|e| e.body().starts_with("Corrected")
                && e.item_id() == key.as_deref()
                && e.item_id().is_some())
    );
}
