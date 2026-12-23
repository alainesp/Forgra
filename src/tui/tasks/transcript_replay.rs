use super::*;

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

#[cfg(all(test, feature = "tui-harness-tests"))]
pub(in crate::tui) fn task_transcript_replay_bytes(
    _run: &RecentTask,
    transcript_path: &Utf8Path,
    _file_len: u64,
) -> Vec<u8> {
    task_transcript_replay_render(transcript_path, IconMode::default(), 0).bytes
}

pub(in crate::tui::tasks) struct TaskTranscriptReplayRender {
    pub(in crate::tui::tasks) bytes: Vec<u8>,
    pub(in crate::tui::tasks) has_running_commands: bool,
}

pub(in crate::tui::tasks) fn task_transcript_replay_render(
    transcript_path: &Utf8Path,
    icon_mode: IconMode,
    animation_frame: usize,
) -> TaskTranscriptReplayRender {
    replay_at_width(transcript_path, icon_mode, animation_frame, usize::MAX / 2)
}

pub(super) fn replay_at_width(
    transcript_path: &Utf8Path,
    icon_mode: IconMode,
    animation_frame: usize,
    width: usize,
) -> TaskTranscriptReplayRender {
    let Ok(source) = read_transcript_aware_tail(
        transcript_path,
        SAVED_TASK_REPLAY_SIZE_LIMIT,
        SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT,
    ) else {
        return TaskTranscriptReplayRender {
            bytes: Vec::new(),
            has_running_commands: false,
        };
    };
    match source.content {
        TranscriptAwareContent::Semantic(semantic) => {
            if let Some(mut bytes) = semantic.terminal_bytes {
                if source.truncated {
                    let mut replay = tail_banner_bytes(source.total_size, source.read_size);
                    replay.append(&mut bytes);
                    bytes = replay;
                }
                return TaskTranscriptReplayRender {
                    bytes,
                    has_running_commands: false,
                };
            }
            let (text, has_running_commands) = semantic_transcript_replay_text(
                *semantic,
                source
                    .truncated
                    .then_some((source.read_size, source.total_size)),
                icon_mode,
                animation_frame,
                Some(width),
            );
            TaskTranscriptReplayRender {
                bytes: plain_text_terminal_bytes(&text),
                has_running_commands,
            }
        }
        TranscriptAwareContent::Plain(bytes) if !source.truncated && !bytes.is_empty() => {
            if let Some(bytes) = full_task_transcript_replay_bytes(bytes) {
                return TaskTranscriptReplayRender {
                    bytes,
                    has_running_commands: false,
                };
            }
            TaskTranscriptReplayRender {
                bytes: Vec::new(),
                has_running_commands: false,
            }
        }
        TranscriptAwareContent::Plain(bytes) if source.truncated => {
            if !is_oversized_header_only_harness_transcript_bytes(&source.header_probe, &bytes) {
                return TaskTranscriptReplayRender {
                    bytes: tail_task_transcript_replay_bytes(
                        bytes,
                        source.total_size,
                        source.read_size,
                    ),
                    has_running_commands: false,
                };
            }
            TaskTranscriptReplayRender {
                bytes: Vec::new(),
                has_running_commands: false,
            }
        }
        TranscriptAwareContent::Plain(_) => TaskTranscriptReplayRender {
            bytes: Vec::new(),
            has_running_commands: false,
        },
    }
}

fn semantic_transcript_replay_text(
    semantic: SemanticTranscriptSource,
    tail_sizes: Option<(u64, u64)>,
    icon_mode: IconMode,
    animation_frame: usize,
    width: Option<usize>,
) -> (String, bool) {
    let mut parts = Vec::new();
    if let Some((tail_size, total_size)) = tail_sizes {
        parts.push(format!(
            "Showing last {} of {} saved transcript. Earlier output omitted.",
            format_byte_size(tail_size),
            format_byte_size(total_size)
        ));
    }
    if let Some(warning) = semantic.warning {
        parts.push(warning);
    }
    let mut rendered = render_semantic_transcript_with_options(
        &semantic.events,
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
    if !text.is_empty() {
        parts.push(text);
    }
    (parts.join("\n\n"), rendered.has_running_commands)
}

pub(in crate::tui::tasks) fn contains_terminal_controls(bytes: &[u8]) -> bool {
    bytes.iter().enumerate().any(|(i, &byte)| {
        matches!(byte, 0x08 | 0x1b) || (byte == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
    })
}

pub(in crate::tui::tasks) fn visible_transcript_bytes(bytes: Vec<u8>) -> Vec<u8> {
    let source = String::from_utf8_lossy(&bytes);
    if !crate::artifacts::transcript_source_has_semantic_markers(&source) {
        return bytes;
    }
    let mut payload = Vec::with_capacity(bytes.len());
    crate::artifacts::for_each_visible_transcript_segment(&source, |_, segment| {
        payload.extend_from_slice(segment.as_bytes());
    });
    payload
}

fn full_task_transcript_replay_bytes(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let bytes = visible_transcript_bytes(bytes);
    if contains_terminal_controls(&bytes) {
        return Some(bytes);
    }
    if !is_header_only_harness_transcript_bytes(&bytes) {
        if let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(normalized) = normalize_codex_jsonl_display_text(text)
        {
            return Some(plain_text_terminal_bytes(&sanitize_plain_text(&normalized)));
        }
        return Some(bytes);
    }
    None
}

fn tail_banner_bytes(total_len: u64, tail_len: u64) -> Vec<u8> {
    let marker = format!(
        "Showing last {} of {} saved transcript. Earlier output omitted.\n\n",
        format_byte_size(tail_len),
        format_byte_size(total_len)
    );
    plain_text_terminal_bytes(&marker)
}

fn tail_task_transcript_replay_bytes(bytes: Vec<u8>, total_len: u64, tail_len: u64) -> Vec<u8> {
    let mut replay = tail_banner_bytes(total_len, tail_len);
    let bytes = visible_transcript_bytes(bytes);
    if contains_terminal_controls(&bytes) {
        replay.extend(bytes);
        return replay;
    }
    if let Ok(text) = std::str::from_utf8(&bytes)
        && let Some(normalized) = normalize_codex_jsonl_display_text(text)
    {
        replay.extend(plain_text_terminal_bytes(&sanitize_plain_text(&normalized)));
    } else {
        replay.extend(bytes);
    }
    replay
}

fn is_header_only_harness_transcript_bytes(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(is_header_only_harness_transcript)
}

fn is_oversized_header_only_harness_transcript_bytes(header_probe: &[u8], tail: &[u8]) -> bool {
    let Ok(header_probe) = std::str::from_utf8(header_probe) else {
        return false;
    };
    if !header_probe.contains("=== Harness attempt ===") {
        return false;
    }
    std::str::from_utf8(tail).is_ok_and(|text| {
        text.rsplit_once("Harness output:")
            .is_some_and(|(_, body)| body.trim().is_empty())
    })
}

fn plain_text_terminal_bytes(text: &str) -> Vec<u8> {
    let mut terminal_text = String::with_capacity(text.len());
    let mut previous_was_cr = false;
    for ch in text.chars() {
        if ch == '\n' && !previous_was_cr {
            terminal_text.push('\r');
        }
        terminal_text.push(ch);
        previous_was_cr = ch == '\r';
    }
    terminal_text.into_bytes()
}

pub(in crate::tui) fn task_transcript_text_for(run: &RecentTask) -> String {
    latest_execution_transcript_path(run)
        .as_deref()
        .map(read_transcript_file)
        .unwrap_or_default()
}

fn is_header_only_harness_transcript(transcript: &str) -> bool {
    transcript.contains("=== Harness attempt ===")
        && transcript
            .rsplit_once("Harness output:")
            .is_some_and(|(_, body)| body.trim().is_empty())
}

pub(in crate::tui::tasks) fn read_or_empty_transcript(task_dir: &Utf8Path) -> String {
    let latest = fs::read_dir(task_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Utf8PathBuf::from_path_buf(entry.path()).ok())
        .map(|path| path.join("transcript.md"))
        .filter(|path| path.is_file())
        .max();
    latest
        .as_ref()
        .map(|path| read_transcript_file(path))
        .unwrap_or_default()
}

fn read_transcript_file(path: &Utf8Path) -> String {
    let Ok(source) = read_transcript_aware_tail(
        path,
        SAVED_TASK_REPLAY_SIZE_LIMIT,
        SAVED_TASK_REPLAY_HEADER_PROBE_LIMIT,
    ) else {
        return String::new();
    };
    match source.content {
        TranscriptAwareContent::Semantic(semantic) => {
            semantic_transcript_replay_text(
                *semantic,
                source
                    .truncated
                    .then_some((source.read_size, source.total_size)),
                IconMode::default(),
                0,
                None,
            )
            .0
        }
        TranscriptAwareContent::Plain(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let text = normalize_codex_jsonl_display_text(&text).unwrap_or(text);
            sanitize_log_text(&text)
        }
    }
}

pub(in crate::tui::tasks) fn transcript_max_scroll_for_height(
    text: &str,
    visible_height: usize,
) -> usize {
    let line_count = text.lines().count().max(1);
    line_count.saturating_sub(visible_height.max(1))
}

pub(in crate::tui::tasks) fn live_tail_relative_scroll_to_top(
    scrollback: usize,
    follow_tail: bool,
    max_scroll: usize,
) -> usize {
    if follow_tail {
        max_scroll
    } else {
        max_scroll.saturating_sub(scrollback.min(max_scroll))
    }
}

pub(in crate::tui) fn sanitize_log_text(text: &str) -> String {
    sanitize_plain_text(text)
}
