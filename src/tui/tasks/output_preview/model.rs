use std::borrow::Cow;
use std::collections::BTreeMap;
#[cfg(not(test))]
use std::fs;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use camino::Utf8Path;
use uuid::Uuid;

use crate::artifacts::{
    TranscriptEvent, TranscriptStreamKind, for_each_visible_transcript_segment,
    transcript_source_has_semantic_markers,
};
use crate::harness_adapters::normalize_codex_jsonl_display_text;
use crate::tui::codex_session;
use crate::tui::config::IconMode;
use crate::tui::explorer::FILE_SIZE_LIMIT;
use crate::tui::fix;
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::image_history;
use crate::tui::interactive_sessions::{InteractiveSessionRecord, is_steering_event};
use crate::tui::markdown::{DocumentLink, MarkdownPreviewOptions};
use crate::tui::preview_layout;
use crate::tui::shared::{format_byte_size, sanitize_plain_text};
use crate::tui::transcript::{FoldId, TranscriptFoldState, WorkflowRows, native_prompt_text};

use super::super::transcript_reader::{
    AnswerPart, SemanticTranscriptSource, TranscriptAwareContent, indexed_session_history,
    read_transcript_aware_tail, streamed_message,
};
use super::super::transcript_replay::{
    contains_terminal_controls, task_transcript_replay_render, visible_transcript_bytes,
};
use super::super::{SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT, artifact_name_is_transcript};

#[derive(Debug, Default)]
pub(in crate::tui) struct TaskArtifactView {
    pub(in crate::tui::tasks) retry_after: Option<Instant>,
    pub(in crate::tui::tasks) loaded: bool,
    pub(in crate::tui) request: Option<Uuid>,
    pub(in crate::tui::tasks) requested: Option<(u64, u64)>,
    pub(in crate::tui::tasks) source: Option<Arc<ArtifactPreviewSource>>,
    pub(in crate::tui::tasks) revision: u64,
    pub(in crate::tui::tasks) navigation: preview_layout::Navigation,
    pub(in crate::tui::tasks) live_suffix: Option<(usize, Arc<[TranscriptEvent]>)>,
    // None follows the tail. A paused view remembers its top wrapped row.
    pub(in crate::tui::tasks) scroll: Option<usize>,
    pub(in crate::tui) folds: TranscriptFoldState,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct ArtifactPreviewPageMetrics<'a> {
    pub(in crate::tui) semantic_header_lines: &'a [(usize, FoldId)],
    pub(in crate::tui) call_rows: &'a [Range<usize>],
    pub(in crate::tui) line_count: usize,
}

impl TaskArtifactView {
    pub(in crate::tui::tasks) fn indexed_workflow(&self) -> bool {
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

    pub(in crate::tui) fn change_page_with_metrics(
        &mut self,
        metrics: ArtifactPreviewPageMetrics<'_>,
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
            metrics.semantic_header_lines,
            metrics.call_rows,
            &source.page_counts,
            metrics.line_count,
            top..top.saturating_add(height),
            delta,
        );
        if !paged && source.window.is_some() {
            self.folds.movement.delta = self.folds.movement.delta.saturating_add(delta);
            return true;
        }
        paged
    }

    pub(in crate::tui) fn page_top_with_metrics(
        &mut self,
        metrics: ArtifactPreviewPageMetrics<'_>,
        height: usize,
    ) -> Option<usize> {
        if self.request.is_some() {
            return None;
        }
        self.folds
            .page_top(metrics.semantic_header_lines, metrics.call_rows, height)
    }
}

pub(in crate::tui) fn viewport_headers_for_lines(
    headers: &[(usize, FoldId)],
    top: usize,
    height: usize,
) -> Vec<(usize, FoldId)> {
    let start = headers.partition_point(|(row, _)| *row < top);
    let end = headers.partition_point(|(row, _)| *row < top.saturating_add(height));
    headers[start..end].to_vec()
}

#[derive(Debug)]
pub(in crate::tui) struct ArtifactPreviewSource {
    pub(in crate::tui::tasks) translated: Option<Box<TranscriptFoldState>>,
    pub(in crate::tui::tasks) content: TranscriptAwareContent,
    pub(in crate::tui::tasks) replay: Option<Vec<u8>>,
    pub(in crate::tui::tasks) total_size: u64,
    tail_bytes: Option<u64>,
}

impl ArtifactPreviewSource {
    pub(in crate::tui::tasks) fn same_preview(&self, other: &Self) -> bool {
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
    pub(in crate::tui::tasks) fn needs_layout_worker(&self) -> bool {
        self.total_size > preview_layout::INLINE
            && !matches!(&self.content, TranscriptAwareContent::Semantic(source) if !source.indexes.is_empty())
    }

    pub(in crate::tui::tasks) fn notice(message: String) -> Self {
        Self {
            translated: None,
            content: TranscriptAwareContent::Plain(message.into_bytes()),
            replay: None,
            total_size: 0,
            tail_bytes: None,
        }
    }

    pub(in crate::tui::tasks) fn load(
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
    ) -> Option<Arc<Self>> {
        let mut source = read_artifact_preview_source(path, FILE_SIZE_LIMIT).ok()?;
        source.project_session(record)?;
        Some(Arc::new(source))
    }

    pub(in crate::tui::tasks) fn project_session(
        &mut self,
        record: &InteractiveSessionRecord,
    ) -> Option<()> {
        let TranscriptAwareContent::Semantic(history) = &mut self.content else {
            return None;
        };
        if record.needs_transcript_replay() {
            restore_preview_steering(history, record);
        }
        codex_session::project_saved_commands(record, &mut history.events);
        if let Cow::Owned(mut events) =
            codex_session::conversation_events(&history.events, record.harness)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui::tasks) enum PreviewTone {
    Default,
    Accent,
    Warning,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::tasks) struct PreviewBanner {
    pub(in crate::tui::tasks) text: String,
    pub(in crate::tui::tasks) tone: PreviewTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::tasks) struct PreviewSpan {
    pub(in crate::tui::tasks) text: String,
    pub(in crate::tui::tasks) tone: PreviewTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::tasks) struct PreviewLine {
    pub(in crate::tui::tasks) spans: Vec<PreviewSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::tasks) enum WorkflowJsonLine {
    SourceLine(usize),
    ImageField { label: String, field: String },
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui::tasks) struct ArtifactPreviewRequest<'a> {
    pub(in crate::tui::tasks) path: &'a Utf8Path,
    pub(in crate::tui::tasks) workflow_fix_report: bool,
    pub(in crate::tui::tasks) workflow_output: bool,
    pub(in crate::tui::tasks) direct_offsets: &'a BTreeMap<Uuid, usize>,
    pub(in crate::tui::tasks) icon_mode: IconMode,
    pub(in crate::tui::tasks) markdown_options: MarkdownPreviewOptions,
    pub(in crate::tui::tasks) preview_width: u16,
}

pub(in crate::tui::tasks) enum ResolvedPreviewSource<'a> {
    Borrowed(&'a ArtifactPreviewSource),
    Owned(ArtifactPreviewSource),
}

impl ResolvedPreviewSource<'_> {
    pub(in crate::tui::tasks) fn as_ref(&self) -> &ArtifactPreviewSource {
        match self {
            Self::Borrowed(source) => source,
            Self::Owned(source) => source,
        }
    }
}

pub(in crate::tui::tasks) fn resolve_preview_source<'a>(
    path: &Utf8Path,
    snapshot: Option<&'a ArtifactPreviewSource>,
) -> Result<ResolvedPreviewSource<'a>, String> {
    if let Some(snapshot) = snapshot {
        Ok(ResolvedPreviewSource::Borrowed(snapshot))
    } else {
        read_artifact_preview_source(path, FILE_SIZE_LIMIT).map(ResolvedPreviewSource::Owned)
    }
}

pub(in crate::tui::tasks) enum ArtifactPreviewBody<'a> {
    Semantic {
        source: &'a SemanticTranscriptSource,
        answer_part: Option<AnswerPart>,
        terminal_stream: bool,
    },
    MarkedTranscript {
        lines: Vec<PreviewLine>,
        terminal_stream: bool,
    },
    Markdown {
        lines: Vec<String>,
        collect_workflow_images: bool,
        terminal_stream: bool,
    },
    HighlightedCode {
        lines: Vec<String>,
        workflow_json_fields: Option<Vec<WorkflowJsonLine>>,
        terminal_stream: bool,
    },
}

pub(in crate::tui::tasks) struct ArtifactPreviewPlan<'a> {
    pub(in crate::tui::tasks) banners: Vec<PreviewBanner>,
    pub(in crate::tui::tasks) body: ArtifactPreviewBody<'a>,
}

pub(in crate::tui::tasks) fn plan_artifact_preview<'a>(
    request: ArtifactPreviewRequest<'a>,
    source: &'a ArtifactPreviewSource,
    fold_state: &mut TranscriptFoldState,
    previous: &[(usize, FoldId)],
) -> ArtifactPreviewPlan<'a> {
    let tail_banner = source.tail_banner();
    let mut banners = Vec::new();
    if let Some(banner) = tail_banner.clone() {
        banners.push(PreviewBanner {
            text: banner,
            tone: PreviewTone::Muted,
        });
    }
    let body = match &source.content {
        TranscriptAwareContent::Semantic(semantic) => {
            if semantic.indexes.is_empty()
                && let Some(&start) = semantic.event_offsets.first()
            {
                fold_state.retain_from(start, previous);
            }
            if let Some(warning) = semantic.warning.clone() {
                banners.push(PreviewBanner {
                    text: warning,
                    tone: PreviewTone::Warning,
                });
            }
            fold_state.groups = semantic
                .window
                .as_ref()
                .map(|w| w.groups.clone())
                .unwrap_or_default();
            ArtifactPreviewBody::Semantic {
                source: semantic,
                answer_part: semantic.answer_part,
                terminal_stream: semantic.terminal_bytes.is_some()
                    && artifact_name_is_transcript(request.path.as_str()),
            }
        }
        TranscriptAwareContent::Plain(bytes) => {
            let mut raw = String::from_utf8_lossy(bytes);
            if request.workflow_fix_report && tail_banner.is_none() {
                fix::hide_legacy_workflow_retry(raw.to_mut());
            }
            let marked = transcript_source_has_semantic_markers(&raw);
            let terminal_stream = artifact_name_is_transcript(request.path.as_str())
                && ((!marked
                    && raw.contains("\"type\"")
                    && normalize_codex_jsonl_display_text(&raw).is_some())
                    || contains_terminal_controls(&visible_transcript_bytes(bytes.clone())));
            if marked {
                ArtifactPreviewBody::MarkedTranscript {
                    lines: marked_transcript_preview_lines(&raw),
                    terminal_stream,
                }
            } else {
                let source_text = sanitize_plain_text(&raw);
                if matches!(request.path.extension(), Some("md" | "markdown")) {
                    let lines = source_text.lines().map(str::to_owned).collect();
                    let collect_workflow_images = request.workflow_output
                        && matches!(
                            request.path.file_name(),
                            Some("output.md" | "plan.md" | "replan.md")
                        );
                    ArtifactPreviewBody::Markdown {
                        lines,
                        collect_workflow_images,
                        terminal_stream,
                    }
                } else {
                    let pretty = if request.path.extension() == Some("json") {
                        serde_json::from_str::<serde_json::Value>(&source_text)
                            .and_then(|value| serde_json::to_string_pretty(&value))
                            .ok()
                    } else {
                        None
                    };
                    // Never interpret a truncated tail or a malformed artifact
                    // as model prose just because one line resembles a field.
                    let workflow_json = request.workflow_output
                        && request.path.file_name() == Some("output.json")
                        && pretty.is_some()
                        && tail_banner.is_none();
                    let rendered = pretty.unwrap_or(source_text);
                    let lines = rendered.lines().map(str::to_owned).collect::<Vec<_>>();
                    let workflow_json_fields = workflow_json.then(|| {
                        lines
                            .iter()
                            .enumerate()
                            .map(
                                |(index, line)| match image_history::json_image_field(line) {
                                    Some((label, field)) => WorkflowJsonLine::ImageField {
                                        label: label.to_owned(),
                                        field,
                                    },
                                    None => WorkflowJsonLine::SourceLine(index),
                                },
                            )
                            .collect()
                    });
                    ArtifactPreviewBody::HighlightedCode {
                        lines,
                        workflow_json_fields,
                        terminal_stream,
                    }
                }
            }
        }
    };
    ArtifactPreviewPlan { banners, body }
}

pub(in crate::tui::tasks) fn marked_transcript_preview_lines(source: &str) -> Vec<PreviewLine> {
    let mut lines = Vec::new();
    for_each_visible_transcript_segment(source, |kind, text| {
        let tone = kind.map_or(PreviewTone::Default, |kind| match kind {
            TranscriptStreamKind::Stdout => PreviewTone::Accent,
            TranscriptStreamKind::Stderr => PreviewTone::Warning,
        });
        push_preview_text(&mut lines, &sanitize_plain_text(text), tone);
    });
    lines
}

fn push_preview_text(lines: &mut Vec<PreviewLine>, text: &str, tone: PreviewTone) {
    if text.is_empty() {
        return;
    }
    if lines.is_empty() {
        lines.push(PreviewLine { spans: Vec::new() });
    }
    for segment in text.split_inclusive('\n') {
        let line_text = segment.strip_suffix('\n').unwrap_or(segment);
        if !line_text.is_empty() {
            lines
                .last_mut()
                .expect("transcript preview has a current line")
                .spans
                .push(PreviewSpan {
                    text: line_text.to_owned(),
                    tone,
                });
        }
        if segment.ends_with('\n') {
            lines.push(PreviewLine { spans: Vec::new() });
        }
    }
}

pub(in crate::tui::tasks) fn shift_preview_row_metadata<'a>(
    banner_count: usize,
    positions: &mut WorkflowRows,
    links: &mut [DocumentLink],
    calls: &mut [Range<usize>],
    semantic_header_lines: &mut [(usize, FoldId)],
    message_ranges: impl IntoIterator<Item = &'a mut Range<usize>>,
) {
    if banner_count == 0 {
        return;
    }
    positions.images.map(|row| row + banner_count);
    for (row, _) in &mut positions.blocks {
        *row += banner_count;
    }
    for link in links {
        link.row += banner_count;
        if let Some(row) = &mut link.anchor_row {
            *row += banner_count;
        }
    }
    for call in calls {
        call.start += banner_count;
        call.end += banner_count;
    }
    for range in message_ranges {
        range.start += banner_count;
        range.end += banner_count;
    }
    for (line, _) in semantic_header_lines {
        *line = line.saturating_add(banner_count);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use camino::{Utf8Path, Utf8PathBuf};
    use uuid::Uuid;

    use crate::artifacts::{TranscriptEvent, encode_transcript_event};
    use crate::codex_semantic::{AssistantMessages, assistant_marker};
    use crate::harness_config::ModelQuestionMode;
    use crate::test_support::TestTempDir;
    use crate::tui::composer::InteractiveLaunchOptions;
    use crate::tui::config::IconMode;
    use crate::tui::explorer::FILE_SIZE_LIMIT;
    use crate::tui::guarded_fs as fs;
    use crate::tui::image_history;
    use crate::tui::interactive::{InteractiveHarness, InteractivePreset};
    use crate::tui::interactive_sessions::{InteractiveSessionRecord, load_interactive_sessions};
    use crate::tui::markdown::{DocumentLink, MarkdownLink, MarkdownPreviewOptions};
    use crate::tui::transcript::{
        FoldId, TranscriptFoldState, WorkflowRows, codex_session_prompt_marker_event,
        native_prompt_text,
    };

    use super::super::super::transcript_reader::{
        AnswerPart, SemanticTranscriptSource, TranscriptAwareContent, WorkflowWindow,
    };
    use super::super::super::transcript_replay::task_transcript_replay_render;
    use super::{
        ArtifactPreviewBody, ArtifactPreviewPageMetrics, ArtifactPreviewRequest,
        ArtifactPreviewSource, PreviewBanner, PreviewLine, PreviewSpan, PreviewTone,
        TaskArtifactView, WorkflowJsonLine, plan_artifact_preview, read_artifact_preview_source,
        restore_preview_steering, shift_preview_row_metadata, viewport_headers_for_lines,
    };

    fn preview_request<'a>(
        path: &'a Utf8Path,
        direct_offsets: &'a BTreeMap<Uuid, usize>,
    ) -> ArtifactPreviewRequest<'a> {
        ArtifactPreviewRequest {
            path,
            workflow_fix_report: false,
            workflow_output: false,
            direct_offsets,
            icon_mode: IconMode::Ascii,
            markdown_options: MarkdownPreviewOptions::default(),
            preview_width: 80,
        }
    }

    #[test]
    fn legacy_prompt_replacement_preserves_preview_offsets() {
        let dir = TestTempDir::new().unwrap();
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
            question_auto_answer: ModelQuestionMode::WaitForUser,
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
                codex_session_prompt_marker_event(1, "generated instructions and original")
                    .unwrap(),
                TranscriptEvent::agent("reply"),
            ],
            event_offsets: vec![20, 200],
            warning: None,
            terminal_bytes: None,
        };
        restore_preview_steering(&mut source, &record);
        assert_eq!(native_prompt_text(&source.events[0]), Some("original"));
        assert_eq!(source.event_offsets, [20, 200]);
    }

    #[test]
    fn preview_limit_artifact_and_replay_boundaries() {
        let dir = TestTempDir::new().unwrap();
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

    #[test]
    fn image_history_session_preview_keeps_owning_message_for_reused_receipt() {
        let (temp, store) = image_history::tests::session();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let record = load_interactive_sessions(root).unwrap().remove(0);
        let path = root.join("transcript.md");
        fs::write(
            root.join("plot.png"),
            image_history::tests::sample(image::ImageFormat::Png),
        )
        .unwrap();
        let mut tracker = AssistantMessages::default();
        let mut log = String::new();
        let mut key = None;
        for text in ["First ![chart](plot.png)", "Corrected ![chart](plot.png)"] {
            let params = serde_json::json!({"item":{"type":"agentMessage","id":"a","text":text}});
            for event in tracker.observe_images("item/completed", &params, Some(&store)) {
                if assistant_marker(&event) {
                    key = event.item_id().map(str::to_owned);
                }
                log += &encode_transcript_event(&event).unwrap();
            }
        }
        assert_eq!(log.matches(image_history::METHOD).count(), 1);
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

    #[test]
    fn answer_part_label_for_width_formats_full_compact_and_none() {
        let part = AnswerPart {
            number: NonZeroUsize::new(2).unwrap(),
            count: 10,
        };
        assert_eq!(part.number().get(), 2);
        assert_eq!(part.count(), 10);
        assert_eq!(
            part.label_for_width(21).as_deref(),
            Some(" Answer part 2 of 10 ")
        );
        assert_eq!(part.label_for_width(20).as_deref(), Some("2/10"));
        assert_eq!(part.label_for_width(4).as_deref(), Some("2/10"));
        assert_eq!(part.label_for_width(3), None);
        assert_eq!(part.label_for_width(0), None);
    }

    #[test]
    fn plan_artifact_preview_marked_transcript_maps_stream_tones_and_sanitizes() {
        let stdout_event =
            encode_transcript_event(&TranscriptEvent::agent("ok\x1b[31m!\n")).unwrap();
        let stderr_event = encode_transcript_event(&TranscriptEvent::tool_output(
            Some("harness/stderr".into()),
            None,
            "warn",
        ))
        .unwrap();
        let raw = format!("{stdout_event}{stderr_event}");
        let source = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Plain(raw.into_bytes()),
            replay: None,
            total_size: 0,
            tail_bytes: None,
        };
        let offsets = BTreeMap::new();
        let mut folds = TranscriptFoldState::default();
        let plan = plan_artifact_preview(
            preview_request(Utf8Path::new("01-plan/transcript.md"), &offsets),
            &source,
            &mut folds,
            &[],
        );
        assert!(plan.banners.is_empty());
        let ArtifactPreviewBody::MarkedTranscript {
            lines,
            terminal_stream,
        } = plan.body
        else {
            panic!("expected MarkedTranscript");
        };
        assert!(terminal_stream);
        assert_eq!(
            lines,
            vec![
                PreviewLine {
                    spans: vec![PreviewSpan {
                        text: "ok!".into(),
                        tone: PreviewTone::Accent,
                    }],
                },
                PreviewLine {
                    spans: vec![PreviewSpan {
                        text: "warn".into(),
                        tone: PreviewTone::Warning,
                    }],
                },
            ]
        );
    }

    #[test]
    fn plan_artifact_preview_markdown_collects_workflow_images_only_for_output_files() {
        let source = ArtifactPreviewSource::notice("# Heading\n\n![img](chart.png)\n".into());
        let offsets = BTreeMap::new();
        let mut folds = TranscriptFoldState::default();
        for (path, workflow_output, expected) in [
            ("01-plan/output.md", true, true),
            ("01-plan/plan.md", true, true),
            ("01-plan/replan.md", true, true),
            ("01-plan/notes.md", true, false),
            ("01-plan/output.md", false, false),
            ("01-plan/readme.markdown", true, false),
        ] {
            let mut request = preview_request(Utf8Path::new(path), &offsets);
            request.workflow_output = workflow_output;
            let plan = plan_artifact_preview(request, &source, &mut folds, &[]);
            let ArtifactPreviewBody::Markdown {
                lines,
                collect_workflow_images,
                terminal_stream,
            } = plan.body
            else {
                panic!("expected Markdown for {path}");
            };
            assert_eq!(collect_workflow_images, expected, "{path}");
            assert!(!terminal_stream);
            assert_eq!(lines[0], "# Heading");
        }
    }

    #[test]
    fn plan_artifact_preview_json_pretty_prints_and_gates_workflow_image_fields() {
        let offsets = BTreeMap::new();
        let mut folds = TranscriptFoldState::default();
        let json = r#"{"summary":"See ![chart](plot.png)","count":2}"#;
        let complete = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Plain(json.as_bytes().to_vec()),
            replay: None,
            total_size: json.len() as u64,
            tail_bytes: None,
        };
        let mut request = preview_request(Utf8Path::new("01-impl/output.json"), &offsets);
        request.workflow_output = true;
        let plan = plan_artifact_preview(request, &complete, &mut folds, &[]);
        assert!(plan.banners.is_empty());
        let ArtifactPreviewBody::HighlightedCode {
            lines,
            workflow_json_fields,
            ..
        } = plan.body
        else {
            panic!("expected HighlightedCode");
        };
        assert_eq!(lines[0], "{");
        let fields = workflow_json_fields.expect("complete output.json splits image fields");
        assert_eq!(fields.len(), lines.len());
        assert!(fields.contains(&WorkflowJsonLine::SourceLine(0)));
        assert!(fields.iter().any(|entry| matches!(
            entry,
            WorkflowJsonLine::ImageField { label, field }
                if label.trim() == "\"summary\"" && field == "See ![chart](plot.png)"
        )));

        let truncated = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Plain(json.as_bytes().to_vec()),
            replay: None,
            total_size: 4096,
            tail_bytes: Some(json.len() as u64),
        };
        let truncated_plan = plan_artifact_preview(request, &truncated, &mut folds, &[]);
        assert_eq!(truncated_plan.banners.len(), 1);
        assert_eq!(truncated_plan.banners[0].tone, PreviewTone::Muted);
        let ArtifactPreviewBody::HighlightedCode {
            workflow_json_fields,
            ..
        } = truncated_plan.body
        else {
            panic!("expected HighlightedCode");
        };
        assert!(workflow_json_fields.is_none());

        let malformed = ArtifactPreviewSource::notice("{invalid".into());
        let malformed_plan = plan_artifact_preview(request, &malformed, &mut folds, &[]);
        let ArtifactPreviewBody::HighlightedCode {
            lines,
            workflow_json_fields,
            ..
        } = malformed_plan.body
        else {
            panic!("expected HighlightedCode");
        };
        assert_eq!(lines, vec!["{invalid"]);
        assert!(workflow_json_fields.is_none());

        let mut non_output = preview_request(Utf8Path::new("01-impl/other.json"), &offsets);
        non_output.workflow_output = true;
        let other_plan = plan_artifact_preview(non_output, &complete, &mut folds, &[]);
        let ArtifactPreviewBody::HighlightedCode {
            workflow_json_fields,
            ..
        } = other_plan.body
        else {
            panic!("expected HighlightedCode");
        };
        assert!(workflow_json_fields.is_none());
    }

    #[test]
    fn plan_artifact_preview_hides_fix_report_retry_only_when_complete() {
        let report = "Shift+F Try Again | Ask follow-up | Esc Close\n\n## Details\nBody\n";
        let complete = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Plain(report.as_bytes().to_vec()),
            replay: None,
            total_size: report.len() as u64,
            tail_bytes: None,
        };
        let truncated = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Plain(report.as_bytes().to_vec()),
            replay: None,
            total_size: 8192,
            tail_bytes: Some(report.len() as u64),
        };
        let offsets = BTreeMap::new();
        let mut folds = TranscriptFoldState::default();
        let mut request = preview_request(Utf8Path::new("fix-report.md"), &offsets);
        request.workflow_fix_report = true;

        let ArtifactPreviewBody::Markdown { lines, .. } =
            plan_artifact_preview(request, &complete, &mut folds, &[]).body
        else {
            panic!("expected Markdown");
        };
        assert_eq!(lines[0], "Ask follow-up | Esc Close");

        let ArtifactPreviewBody::Markdown { lines, .. } =
            plan_artifact_preview(request, &truncated, &mut folds, &[]).body
        else {
            panic!("expected Markdown");
        };
        assert_eq!(lines[0], "Shift+F Try Again | Ask follow-up | Esc Close");
    }

    #[test]
    fn plan_artifact_preview_orders_tail_banner_above_warning_and_shifts_metadata() {
        let mut semantic =
            SemanticTranscriptSource::from_replay(vec![TranscriptEvent::agent("ok")]);
        semantic.warning = Some("omitted content".into());
        let source = ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Semantic(Box::new(semantic)),
            replay: None,
            total_size: 4096,
            tail_bytes: Some(1024),
        };
        let offsets = BTreeMap::new();
        let mut folds = TranscriptFoldState::default();
        let plan = plan_artifact_preview(
            preview_request(Utf8Path::new("01-plan/transcript.md"), &offsets),
            &source,
            &mut folds,
            &[],
        );
        assert_eq!(
            plan.banners,
            vec![
                PreviewBanner {
                    text: "Showing last 1.0 KB of 4.0 KB.".into(),
                    tone: PreviewTone::Muted,
                },
                PreviewBanner {
                    text: "omitted content".into(),
                    tone: PreviewTone::Warning,
                },
            ]
        );

        let receipt_id = Uuid::new_v4();
        let mut positions = WorkflowRows::default();
        positions.images.receipts.push((1, receipt_id));
        positions.blocks.push((3, FoldId::Call(10)));
        let mut links = vec![
            DocumentLink {
                row: 2,
                columns: 0..4,
                link: Arc::new(MarkdownLink {
                    range: 0..4,
                    destination: "#top".into(),
                    definition: None,
                }),
                anchor_row: Some(0),
            },
            DocumentLink {
                row: 5,
                columns: 1..3,
                link: Arc::new(MarkdownLink {
                    range: 1..3,
                    destination: "https://example.com".into(),
                    definition: None,
                }),
                anchor_row: None,
            },
        ];
        let mut calls = vec![4..7, 10..12];
        let mut headers = vec![(4, FoldId::Call(10)), (usize::MAX, FoldId::Group(20))];
        let mut messages = vec![0..2, 3..5];

        shift_preview_row_metadata(
            0,
            &mut positions,
            &mut links,
            &mut calls,
            &mut headers,
            messages.iter_mut(),
        );
        assert_eq!(positions.blocks[0].0, 3);

        shift_preview_row_metadata(
            plan.banners.len(),
            &mut positions,
            &mut links,
            &mut calls,
            &mut headers,
            messages.iter_mut(),
        );
        assert_eq!(positions.images.receipts, vec![(3, receipt_id)]);
        assert_eq!(positions.blocks, vec![(5, FoldId::Call(10))]);
        assert_eq!(links[0].row, 4);
        assert_eq!(links[0].anchor_row, Some(2));
        assert_eq!(links[1].row, 7);
        assert_eq!(links[1].anchor_row, None);
        assert_eq!(calls, vec![6..9, 12..14]);
        assert_eq!(
            headers,
            vec![(6, FoldId::Call(10)), (usize::MAX, FoldId::Group(20))]
        );
        assert_eq!(messages, vec![2..4, 5..7]);
    }

    #[test]
    fn viewport_headers_and_task_artifact_view_page_metrics() {
        let headers = [
            (2, FoldId::Group(10)),
            (5, FoldId::Call(20)),
            (9, FoldId::Call(30)),
            (12, FoldId::Call(40)),
        ];
        assert_eq!(
            viewport_headers_for_lines(&headers, 5, 5),
            vec![(5, FoldId::Call(20)), (9, FoldId::Call(30))]
        );
        assert!(viewport_headers_for_lines(&headers, 5, 0).is_empty());
        assert_eq!(
            viewport_headers_for_lines(&headers, usize::MAX - 1, 10),
            vec![]
        );

        let call_range = 5..10;
        let metrics = ArtifactPreviewPageMetrics {
            semantic_header_lines: &headers,
            call_rows: std::slice::from_ref(&call_range),
            line_count: 20,
        };
        let mut view = TaskArtifactView::default();
        assert!(!view.change_page_with_metrics(metrics, 0, 5, -1));

        let mut semantic = SemanticTranscriptSource::from_replay(vec![TranscriptEvent::agent("x")]);
        semantic.page_counts.insert(usize::MAX, 3);
        view.source = Some(Arc::new(ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Semantic(Box::new(semantic)),
            replay: None,
            total_size: 100,
            tail_bytes: None,
        }));
        view.request = Some(Uuid::new_v4());
        assert!(!view.change_page_with_metrics(metrics, 0, 5, -1));
        assert_eq!(view.folds.section, Some(2));
        assert_eq!(view.page_top_with_metrics(metrics, 5), None);

        view.request = None;
        assert!(view.change_page_with_metrics(metrics, 0, 5, -1));
        assert_eq!(view.folds.section, Some(1));
        assert_eq!(view.page_top_with_metrics(metrics, 5), Some(usize::MAX - 1));
        assert_eq!(view.page_top_with_metrics(metrics, 5), None);

        view.folds.page_jump = Some((20, false));
        assert_eq!(view.page_top_with_metrics(metrics, 3), Some(7));
        view.folds.page_jump = Some((20, true));
        assert_eq!(view.page_top_with_metrics(metrics, 3), Some(5));

        let mut windowed = SemanticTranscriptSource::from_replay(vec![TranscriptEvent::agent("x")]);
        windowed.window = Some(WorkflowWindow {
            groups: BTreeMap::new(),
            size: 10,
            extent: (0, 10),
            remote_change: None,
            earlier_header: None,
            later_header: None,
            previous: Some(0),
            next: None,
            explicit: false,
            before_part: false,
            after_part: false,
        });
        view.source = Some(Arc::new(ArtifactPreviewSource {
            translated: None,
            content: TranscriptAwareContent::Semantic(Box::new(windowed)),
            replay: None,
            total_size: 10,
            tail_bytes: None,
        }));
        view.request = Some(Uuid::new_v4());
        assert!(view.change_page_with_metrics(metrics, 0, 5, 2));
        assert_eq!(view.folds.movement.delta, 2);
    }
}
