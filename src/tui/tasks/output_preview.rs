use super::*;

#[derive(Debug, Default)]
pub(in crate::tui) struct TaskArtifactView {
    // None follows the tail. A paused view remembers its top wrapped row.
    pub(in crate::tui::tasks) scroll: Option<usize>,
    pub(in crate::tui::tasks) folds: TranscriptFoldState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct TaskArtifactPreviewCacheKey {
    pub(in crate::tui) path: Utf8PathBuf,
    pub(in crate::tui) file: FileSignature,
    pub(in crate::tui) palette: ThemePalette,
    pub(in crate::tui) icon_mode: IconMode,
    pub(in crate::tui) markdown_options: MarkdownPreviewOptions,
    pub(in crate::tui) transcript_fold_signature: u64,
    pub(in crate::tui) preview_width: u16,
    pub(in crate::tui) animation_frame: Option<usize>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct TaskArtifactPreviewCache {
    pub(in crate::tui) key: TaskArtifactPreviewCacheKey,
    pub(in crate::tui) text: Text<'static>,
    pub(in crate::tui) line_count: usize,
    pub(in crate::tui) semantic_header_lines: Vec<(usize, usize)>,
    pub(in crate::tui) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

pub(in crate::tui::tasks) struct ArtifactPreviewRender {
    pub(in crate::tui::tasks) text: Text<'static>,
    pub(in crate::tui::tasks) semantic_header_lines: Vec<(usize, usize)>,
    pub(in crate::tui::tasks) has_running_commands: bool,
    pub(in crate::tui::tasks) terminal_stream: bool,
}

pub(in crate::tui::tasks) struct ArtifactPreviewSource {
    pub(in crate::tui::tasks) content: TranscriptAwareContent,
    total_size: u64,
    tail_bytes: Option<u64>,
}

pub(in crate::tui::tasks) fn render_semantic_transcript_preview(
    events: &[crate::artifacts::TranscriptEvent],
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    icon_mode: IconMode,
    animation_frame: usize,
) -> SemanticTranscriptRender {
    render_semantic_transcript_with_options(
        events,
        fold_state,
        palette,
        SemanticTranscriptRenderOptions {
            agent_markdown: Some(markdown_options),
            icon_mode,
            animation_frame,
            ..SemanticTranscriptRenderOptions::default()
        },
    )
}

impl ArtifactPreviewSource {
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
    path: &Utf8Path,
    palette: ThemePalette,
    markdown_options: MarkdownPreviewOptions,
    fold_state: &TranscriptFoldState,
    icon_mode: IconMode,
    animation_frame: usize,
) -> ArtifactPreviewRender {
    fn plain(text: Text<'static>) -> ArtifactPreviewRender {
        ArtifactPreviewRender {
            text,
            semantic_header_lines: Vec::new(),
            has_running_commands: false,
            terminal_stream: false,
        }
    }
    let source = match read_artifact_preview_source(path, FILE_SIZE_LIMIT) {
        Ok(source) => source,
        Err(error) => return plain(Text::from(error)),
    };
    let tail_banner = source.tail_banner();
    let mut warning = None;
    let mut render = match source.content {
        TranscriptAwareContent::Semantic(semantic) => {
            warning = semantic.warning;
            let mut visible_folds = TranscriptFoldState::default();
            for (index, &offset) in semantic.event_offsets.iter().enumerate() {
                if fold_state.is_expanded(offset) {
                    visible_folds.toggle(index);
                }
            }
            let rendered = render_semantic_transcript_preview(
                &semantic.events,
                &visible_folds,
                palette,
                markdown_options,
                icon_mode,
                animation_frame,
            );
            ArtifactPreviewRender {
                text: rendered.text,
                semantic_header_lines: rendered
                    .header_lines
                    .into_iter()
                    .map(|(row, index)| (row, semantic.event_offsets[index]))
                    .collect(),
                has_running_commands: rendered.has_running_commands,
                terminal_stream: semantic.terminal_bytes.is_some()
                    && artifact_name_is_transcript(path.as_str()),
            }
        }
        TranscriptAwareContent::Plain(bytes) => {
            let source = String::from_utf8_lossy(&bytes);
            let marked = transcript_source_has_markers(&source);
            let mut preview = if marked {
                plain(transcript_artifact_preview_text(&source, palette))
            } else {
                let source_text = sanitize_plain_text(&source);
                let text = if path.extension() == Some("md") || path.extension() == Some("markdown")
                {
                    let lines = source_text.lines().map(str::to_owned).collect::<Vec<_>>();
                    markdown_preview_text(&lines, palette, markdown_options)
                } else {
                    let rendered = if path.extension() == Some("json") {
                        serde_json::from_str::<serde_json::Value>(&source_text)
                            .and_then(|value| serde_json::to_string_pretty(&value))
                            .unwrap_or(source_text)
                    } else {
                        source_text
                    };
                    let lines = rendered.lines().map(str::to_owned).collect::<Vec<_>>();
                    highlighted_file_text_without_line_numbers(path, &lines, palette)
                };
                plain(text)
            };
            preview.terminal_stream = artifact_name_is_transcript(path.as_str())
                && ((!marked
                    && source.contains("\"type\"")
                    && normalize_codex_jsonl_display_text(&source).is_some())
                    || contains_terminal_controls(&visible_transcript_bytes(bytes)));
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

pub(in crate::tui::tasks) fn read_artifact_preview_source(
    path: &Utf8Path,
    size_limit: u64,
) -> Result<ArtifactPreviewSource, String> {
    let source =
        read_transcript_aware_tail(path, size_limit, SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT)?;
    Ok(ArtifactPreviewSource {
        content: source.content,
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
    render.semantic_header_lines = render
        .semantic_header_lines
        .iter()
        .map(|(line, event)| (line.saturating_add(1), *event))
        .collect();
}

pub(in crate::tui) fn wrap_artifact_preview(
    text: &Text<'static>,
    headers: &[(usize, usize)],
    width: u16,
) -> (Text<'static>, Vec<(usize, usize)>) {
    let mut lines = Vec::new();
    let mut header_lines = Vec::new();
    let mut headers = headers.iter().peekable();
    let mut visual_line = 0_usize;
    for (source_line, line) in text.lines.iter().enumerate() {
        let wrapped = soft_wrap_line(line, width);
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
        visual_line = visual_line.saturating_add(wrapped.len());
        lines.extend(wrapped);
    }
    if lines.is_empty() {
        (Text::from(""), header_lines)
    } else {
        (Text::from(lines), header_lines)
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
