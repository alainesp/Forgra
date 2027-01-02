mod model;

use std::collections::BTreeMap;
use std::ops::Range;

use camino::Utf8PathBuf;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use uuid::Uuid;

use crate::artifacts::TranscriptEvent;
use crate::harness_adapters::HarnessTerminalSize;
use crate::tui::active_task::ActiveTask;
use crate::tui::config::{IconMode, ThemePalette};
use crate::tui::image_history;
use crate::tui::interactive::InteractiveHarness;
use crate::tui::markdown::{
    DocumentLink, MarkdownPreviewOptions, assistant_preview, document_links,
    markdown_preview_text_with_source_map,
};
use crate::tui::model_images;
use crate::tui::selectable_text::{
    exchange_preview, exchange_preview_with_offsets, wrap_user_preview,
};
use crate::tui::shared::{soft_wrap_line, soft_wrap_with_offsets};
use crate::tui::state::SAVED_TASK_SCROLLBACK_LIMIT;
use crate::tui::transcript::{
    FoldId, SemanticTranscriptRenderOptions, TranscriptFoldState, UserMessage, WorkflowRows,
    render_semantic_at, render_semantic_transcript_with_options, transcript_suffix_signatures,
};

pub(in crate::tui::tasks) use self::model::read_artifact_preview_source;
use self::model::{
    ArtifactPreviewBody, ArtifactPreviewPageMetrics, ArtifactPreviewRequest, PreviewTone,
    WorkflowJsonLine, plan_artifact_preview, resolve_preview_source, shift_preview_row_metadata,
    viewport_headers_for_lines,
};
pub(in crate::tui) use self::model::{
    ArtifactPreviewSource, TaskArtifactView, restore_preview_steering,
};
use super::output_entries::FileSignature;
use super::transcript_reader::{AnswerPart, SemanticTranscriptSource};
use super::{
    TASK_ARTIFACT_PREVIEW_OVERSCAN_ROWS, artifact_name_is_transcript,
    highlighted_file_text_without_line_numbers,
};

impl AnswerPart {
    pub(in crate::tui) fn render(self, frame: &mut Frame<'_>, area: Rect, palette: ThemePalette) {
        if area.height < 2 {
            return;
        }
        let available = usize::from(area.width.saturating_sub(2));
        if let Some(label) = self.label_for_width(available) {
            let width = label.len() as u16;
            let border = Rect::new(area.right() - 1 - width, area.bottom() - 1, width, 1);
            frame.render_widget(Span::styled(label, palette.muted_style()), border);
        }
    }
}

impl TaskArtifactView {
    pub(in crate::tui) fn change_page(
        &mut self,
        cache: &TaskArtifactPreviewCache,
        top: usize,
        height: usize,
        delta: isize,
    ) -> bool {
        self.change_page_with_metrics(
            ArtifactPreviewPageMetrics {
                semantic_header_lines: &cache.semantic_header_lines,
                call_rows: &cache.call_rows,
                line_count: cache.line_count,
            },
            top,
            height,
            delta,
        )
    }

    pub(in crate::tui) fn page_top(
        &mut self,
        cache: &TaskArtifactPreviewCache,
        height: usize,
    ) -> Option<usize> {
        self.page_top_with_metrics(
            ArtifactPreviewPageMetrics {
                semantic_header_lines: &cache.semantic_header_lines,
                call_rows: &cache.call_rows,
                line_count: cache.line_count,
            },
            height,
        )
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

impl TaskArtifactPreviewCacheKey {
    fn request(&self) -> ArtifactPreviewRequest<'_> {
        ArtifactPreviewRequest {
            path: self.path.as_path(),
            workflow_fix_report: self.workflow_fix_report,
            workflow_output: self.workflow_output,
            direct_offsets: &self.direct_offsets,
            icon_mode: self.icon_mode,
            markdown_options: self.markdown_options,
            preview_width: self.preview_width,
        }
    }
}

pub(in crate::tui) struct TaskArtifactPreviewCache {
    pub(in crate::tui) images: model_images::Projection,
    pub(super) positions: WorkflowRows,
    pub(super) suffix_signatures: Vec<u64>,
    pub(super) terminal: Option<Box<vt100::Parser>>,
    pub(in crate::tui) links: Vec<DocumentLink>,
    pub(in crate::tui) answer_part: Option<AnswerPart>,
    pub(in crate::tui) call_rows: Vec<Range<usize>>,
    pub(in crate::tui) key: TaskArtifactPreviewCacheKey,
    pub(in crate::tui) text: Text<'static>,
    pub(in crate::tui) line_count: usize,
    pub(in crate::tui) semantic_header_lines: Vec<(usize, FoldId)>,
    pub(in crate::tui) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

impl TaskArtifactPreviewCache {
    pub(in crate::tui) fn viewport_headers(&self, top: usize, height: u16) -> Vec<(usize, FoldId)> {
        viewport_headers_for_lines(&self.semantic_header_lines, top, usize::from(height))
    }
}

pub(in crate::tui::tasks) struct ArtifactPreviewRender {
    positions: WorkflowRows,
    pub(super) links: Vec<DocumentLink>,
    pub(super) answer_part: Option<AnswerPart>,
    pub(super) calls: Vec<Range<usize>>,
    pub(super) messages: Vec<UserMessage>,
    pub(in crate::tui::tasks) text: Text<'static>,
    pub(in crate::tui::tasks) semantic_header_lines: Vec<(usize, FoldId)>,
    pub(in crate::tui::tasks) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

pub(in crate::tui::tasks) fn task_terminal_size_for_content_area(
    area: Rect,
) -> HarnessTerminalSize {
    HarnessTerminalSize {
        rows: area.height.max(1),
        cols: area.width.max(1),
    }
}

pub(in crate::tui::tasks) fn sync_active_task_terminal_parser(active: &mut ActiveTask) {
    active.terminal.sync_parser();
}

pub(in crate::tui::tasks) fn terminal_screen_has_visible_content(screen: &vt100::Screen) -> bool {
    screen
        .contents()
        .chars()
        .any(|ch| !ch.is_control() && !ch.is_whitespace())
}

pub(in crate::tui::tasks) fn saved_task_parser(size: HarnessTerminalSize) -> vt100::Parser {
    vt100::Parser::new(
        size.rows.max(1),
        size.cols.max(1),
        SAVED_TASK_SCROLLBACK_LIMIT,
    )
}

pub(in crate::tui::tasks) fn visit_semantic_copy_lines(
    source: &SemanticTranscriptSource,
    folds: &TranscriptFoldState,
    harness: InteractiveHarness,
    direct_offsets: Option<&BTreeMap<Uuid, usize>>,
    images: Option<(
        anyhow::Result<image_history::display::Catalog>,
        image_history::display::Scope,
    )>,
    mut push: impl FnMut(&str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut rendered = render_semantic_at(
        &source.events,
        folds,
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            direct_offsets,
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
    for (i, line) in rendered.text.lines.iter().enumerate() {
        if i != 0 {
            push("\n")?;
        }
        for span in &line.spans {
            push(span.content.as_ref())?;
        }
    }
    Ok(())
}

pub(in crate::tui::tasks) fn render_semantic_replay_plain_text(
    events: &[TranscriptEvent],
    icon_mode: IconMode,
    animation_frame: usize,
    width: Option<usize>,
) -> (String, bool) {
    let mut rendered = render_semantic_transcript_with_options(
        events,
        &TranscriptFoldState::default(),
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            icon_mode,
            animation_frame,
            ..SemanticTranscriptRenderOptions::default()
        },
    );
    if let Some(width) = width {
        // Message ranges refer to logical lines. Expand them in reverse so a
        // narrow exchange never moves the next range we still need to visit.
        for message in rendered.messages.into_iter().rev() {
            if let Some(edge) = message.edge {
                let rows = rendered.text.lines[message.lines.clone()]
                    .iter()
                    .flat_map(|line| exchange_preview(line, width, &edge))
                    .collect::<Vec<_>>();
                rendered.text.lines.splice(message.lines, rows);
            } else {
                for line in &mut rendered.text.lines[message.lines.start + 1..message.lines.end] {
                    line.spans.insert(0, Span::raw(" ".repeat(message.indent)));
                }
            }
        }
    } else {
        rendered.omit_waiting_cues();
    }
    let text = rendered
        .text
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (text, rendered.has_running_commands)
}

fn preview_tone_color(tone: PreviewTone, palette: ThemePalette) -> Color {
    match tone {
        PreviewTone::Default => palette.text,
        PreviewTone::Accent => palette.accent,
        PreviewTone::Warning => palette.warning,
        PreviewTone::Muted => palette.muted,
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
    let request = key.request();
    let palette = key.palette;
    let resolved = match resolve_preview_source(request.path, snapshot) {
        Ok(source) => source,
        Err(error) => return plain(Text::from(error)),
    };
    let plan = plan_artifact_preview(request, resolved.as_ref(), fold_state, previous);
    let mut render = match plan.body {
        ArtifactPreviewBody::Semantic {
            source: semantic,
            answer_part,
            terminal_stream,
        } => {
            let rendered = render_semantic_at(
                &semantic.events,
                fold_state,
                palette,
                SemanticTranscriptRenderOptions {
                    preceding_prompt: semantic.preceding_prompt.as_deref(),
                    direct_offsets: Some(request.direct_offsets),
                    harness: None,
                    viewport_width: Some(usize::from(request.preview_width)),
                    copy_markdown: false,
                    agent_markdown: Some(request.markdown_options),
                    icon_mode: request.icon_mode,
                    animation_frame,
                },
                |index| semantic.event_offsets[index],
            );
            ArtifactPreviewRender {
                positions: rendered.positions,
                links: document_links(&rendered.documents),
                answer_part,
                calls: rendered.call_lines,
                messages: rendered.messages,
                text: rendered.text,
                semantic_header_lines: rendered.header_lines,
                has_running_commands: rendered.has_running_commands,
                terminal_stream,
            }
        }
        ArtifactPreviewBody::MarkedTranscript {
            lines,
            terminal_stream,
        } => {
            let text = if lines.is_empty() {
                Text::from("")
            } else {
                Text::from(
                    lines
                        .into_iter()
                        .map(|line| {
                            Line::from(
                                line.spans
                                    .into_iter()
                                    .map(|span| {
                                        Span::styled(
                                            span.text,
                                            Style::default()
                                                .fg(preview_tone_color(span.tone, palette)),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            };
            let mut result = plain(text);
            result.terminal_stream = terminal_stream;
            result
        }
        ArtifactPreviewBody::Markdown {
            lines,
            collect_workflow_images,
            terminal_stream,
        } => {
            let mut slots = model_images::Slots::default();
            let mut doc =
                markdown_preview_text_with_source_map(&lines, palette, request.markdown_options);
            let text = std::mem::take(&mut doc.text);
            let docs = [(0, doc)];
            if collect_workflow_images {
                slots.result = true;
                slots.collect(&docs);
            }
            let links = document_links(&docs);
            let mut result = plain(text);
            result.positions.images = slots;
            result.links = links;
            result.terminal_stream = terminal_stream;
            result
        }
        ArtifactPreviewBody::HighlightedCode {
            lines,
            workflow_json_fields,
            terminal_stream,
        } => {
            let mut links = Vec::new();
            let mut slots = model_images::Slots::default();
            let mut text =
                highlighted_file_text_without_line_numbers(request.path, &lines, palette);
            if let Some(fields) = workflow_json_fields {
                let mut docs = Vec::new();
                let mut highlighted = std::mem::take(&mut text.lines)
                    .into_iter()
                    .map(Some)
                    .collect::<Vec<_>>();
                for entry in fields {
                    match entry {
                        WorkflowJsonLine::ImageField { label, field } => {
                            let mut doc =
                                assistant_preview(&field, palette, request.markdown_options);
                            text.lines.push(Line::raw(format!("{label}:")));
                            let start = text.lines.len();
                            text.lines.append(&mut doc.text.lines);
                            docs.push((start, doc));
                        }
                        WorkflowJsonLine::SourceLine(index) => {
                            if let Some(original) =
                                highlighted.get_mut(index).and_then(Option::take)
                            {
                                text.lines.push(original);
                            }
                        }
                    }
                }
                if !docs.is_empty() {
                    slots.result = true;
                    slots.collect(&docs);
                    links = document_links(&docs);
                }
            }
            let mut result = plain(text);
            result.positions.images = slots;
            result.links = links;
            result.terminal_stream = terminal_stream;
            result
        }
    };
    if !plan.banners.is_empty() {
        let banner_count = plan.banners.len();
        let banner_lines = plan.banners.into_iter().map(|banner| {
            Line::from(Span::styled(
                banner.text,
                Style::default().fg(preview_tone_color(banner.tone, palette)),
            ))
        });
        render.text.lines.splice(0..0, banner_lines);
        shift_preview_row_metadata(
            banner_count,
            &mut render.positions,
            &mut render.links,
            &mut render.calls,
            &mut render.semantic_header_lines,
            render.messages.iter_mut().map(|message| &mut message.lines),
        );
    }
    render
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
    calls: &mut [Range<usize>],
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
    ranges: &[Range<usize>],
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
