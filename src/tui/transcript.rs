use super::*;
use crate::artifacts::{
    TRANSCRIPT_CONTEXT_COMPACTION_METHOD, TRANSCRIPT_CONTEXT_COMPACTION_NAME,
    TRANSCRIPT_HARNESS_ANSWER_METHOD, TRANSCRIPT_HARNESS_ANSWER_NAME, TranscriptEvent,
    TranscriptEventKind,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const CODEX_SESSION_PROMPT_METHOD: &str = "forgra/codex-session-prompt";
const CODEX_SESSION_PROMPT_NAME: &str = "codex_prompt";
const CODEX_SESSION_ANSWER_METHOD: &str = "forgra/codex-session-answer";
const CODEX_SESSION_ANSWER_NAME: &str = "codex_answer";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TranscriptFoldState {
    expanded: BTreeSet<usize>,
}

impl TranscriptFoldState {
    pub(super) fn toggle(&mut self, event_index: usize) {
        if !self.expanded.remove(&event_index) {
            self.expanded.insert(event_index);
        }
    }

    pub(super) fn is_expanded(&self, event_index: usize) -> bool {
        self.expanded.contains(&event_index)
    }

    pub(super) fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.expanded.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Debug, Clone)]
pub(super) struct SemanticTranscriptRender {
    pub(super) text: Text<'static>,
    pub(super) header_lines: Vec<(usize, usize)>,
    pub(super) has_running_commands: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SemanticTranscriptRenderOptions {
    pub(super) agent_markdown: Option<MarkdownPreviewOptions>,
    pub(super) group_commands: bool,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: usize,
}

impl Default for SemanticTranscriptRenderOptions {
    fn default() -> Self {
        Self {
            agent_markdown: None,
            group_commands: true,
            icon_mode: IconMode::default(),
            animation_frame: 0,
        }
    }
}

pub(super) fn native_prompt_text(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method: Some(method),
            body,
            ..
        } if method == CODEX_SESSION_PROMPT_METHOD => Some(body),
        _ => None,
    }
}

pub(super) fn codex_session_prompt_marker_event(
    turn_generation: u64,
    prompt: &str,
) -> Option<TranscriptEvent> {
    codex_session_user_marker_event(
        CODEX_SESSION_PROMPT_METHOD,
        CODEX_SESSION_PROMPT_NAME,
        turn_generation,
        prompt,
    )
}

pub(super) fn codex_session_answer_marker_event(
    turn_generation: u64,
    answer: &str,
) -> Option<TranscriptEvent> {
    codex_session_user_marker_event(
        CODEX_SESSION_ANSWER_METHOD,
        CODEX_SESSION_ANSWER_NAME,
        turn_generation,
        answer,
    )
}

fn codex_session_user_marker_event(
    method: &str,
    name: &str,
    turn_generation: u64,
    body: &str,
) -> Option<TranscriptEvent> {
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    Some(
        TranscriptEvent::tool_output(
            Some(method.to_owned()),
            Some(name.to_owned()),
            body.to_owned(),
        )
        .with_item_id(Some(format!("codex-turn:{turn_generation}"))),
    )
}

#[cfg(test)]
pub(super) fn render_semantic_transcript(
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
) -> SemanticTranscriptRender {
    render_semantic_transcript_with_options(
        events,
        fold_state,
        palette,
        SemanticTranscriptRenderOptions::default(),
    )
}

pub(super) fn fully_expanded_semantic_transcript_text(events: &[TranscriptEvent]) -> String {
    let fold_state = TranscriptFoldState {
        expanded: (0..events.len()).collect(),
    };
    let rendered = render_semantic_transcript_with_options(
        events,
        &fold_state,
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            group_commands: false,
            ..SemanticTranscriptRenderOptions::default()
        },
    );
    rendered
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
        .join("\n")
}

pub(super) fn render_semantic_transcript_with_options(
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) -> SemanticTranscriptRender {
    let mut lines = Vec::new();
    let mut header_lines = Vec::new();
    let mut consumed_command_events = BTreeSet::new();
    let mut has_running_commands = false;
    let mut event_index = 0;
    while event_index < events.len() {
        if consumed_command_events.contains(&event_index) {
            event_index += 1;
            continue;
        }
        if options.group_commands
            && let Some(group) =
                collect_command_group(events, event_index, &consumed_command_events)
        {
            if !lines.is_empty() {
                lines.push(Line::raw(""));
            }
            let header_line = lines.len();
            header_lines.push((header_line, group.event_index));
            header_lines.push((header_line.saturating_add(1), group.event_index));
            consumed_command_events.extend(group.consumed_event_indices.iter().copied());
            has_running_commands |= group.lifecycle() == CommandLifecycle::Running;
            push_command_group(&mut lines, &group, fold_state, palette, options);
            event_index = group.next_index;
            continue;
        }
        let event = &events[event_index];
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        if let Some(body) = codex_session_user_marker_body(event) {
            push_codex_session_user_marker_lines(&mut lines, body, palette);
            event_index += 1;
            continue;
        }
        if let Some(body) = harness_answer_quote_body(event) {
            push_harness_answer_quote_lines(&mut lines, body, Style::default().fg(palette.text));
            event_index += 1;
            continue;
        }
        if let Some(body) = semantic_overflow_marker_body(event) {
            push_semantic_overflow_marker_lines(&mut lines, body, palette);
            event_index += 1;
            continue;
        }
        if let Some(body) = context_compaction_notice_body(event) {
            push_context_compaction_notice_lines(&mut lines, body, palette);
            event_index += 1;
            continue;
        }
        match event {
            TranscriptEvent::Agent { body } => {
                push_human_body_lines_with_options(
                    &mut lines,
                    body,
                    Style::default().fg(palette.text),
                    palette,
                    options,
                );
            }
            TranscriptEvent::ToolCall { params, body, .. } => {
                header_lines.push((lines.len(), event_index));
                push_tool_header(&mut lines, event, event_index, fold_state, palette);
                if fold_state.is_expanded(event_index) {
                    push_json_params(&mut lines, params, palette);
                    push_body_lines(&mut lines, body, Style::default().fg(palette.text));
                }
            }
            TranscriptEvent::ToolOutput { body, .. } => {
                if let Some(body) = structured_stdout_body(event) {
                    push_agent_body_lines(&mut lines, &body, Style::default().fg(palette.text));
                    event_index += 1;
                    continue;
                }
                header_lines.push((lines.len(), event_index));
                push_tool_header(&mut lines, event, event_index, fold_state, palette);
                if fold_state.is_expanded(event_index) {
                    push_body_lines(&mut lines, body, Style::default().fg(palette.text));
                }
            }
        }
        event_index += 1;
    }
    if lines.is_empty() {
        lines.push(Line::raw(""));
    }
    SemanticTranscriptRender {
        text: Text::from(lines),
        header_lines,
        has_running_commands,
    }
}

fn codex_session_user_marker_body(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method: Some(method),
            name: Some(name),
            body,
            ..
        } if (method == CODEX_SESSION_PROMPT_METHOD && name == CODEX_SESSION_PROMPT_NAME)
            || (method == CODEX_SESSION_ANSWER_METHOD && name == CODEX_SESSION_ANSWER_NAME) =>
        {
            Some(body)
        }
        _ => None,
    }
}

fn push_codex_session_user_marker_lines(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    palette: ThemePalette,
) {
    let marker_style = Style::default().fg(palette.accent);
    let text_style = Style::default().fg(palette.text);
    for line in body.lines() {
        lines.push(Line::from(vec![
            Span::styled("> ", marker_style),
            Span::styled(line.to_owned(), text_style),
        ]));
    }
}

fn push_harness_answer_quote_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    push_body_lines(lines, body.strip_suffix('\n').unwrap_or(body), style);
}

fn push_semantic_overflow_marker_lines(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    palette: ThemePalette,
) {
    push_body_lines(lines, body, Style::default().fg(palette.muted));
}

fn harness_answer_quote_body(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method, name, body, ..
        } if method.as_deref() == Some(TRANSCRIPT_HARNESS_ANSWER_METHOD)
            || name.as_deref() == Some(TRANSCRIPT_HARNESS_ANSWER_NAME) =>
        {
            Some(body)
        }
        _ => None,
    }
}

fn context_compaction_notice_body(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method, name, body, ..
        } if method.as_deref() == Some(TRANSCRIPT_CONTEXT_COMPACTION_METHOD)
            || name.as_deref() == Some(TRANSCRIPT_CONTEXT_COMPACTION_NAME) =>
        {
            Some(body)
        }
        _ => None,
    }
}

fn push_context_compaction_notice_lines(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    palette: ThemePalette,
) {
    push_body_lines(
        lines,
        body.strip_suffix('\n').unwrap_or(body),
        Style::default().fg(palette.muted),
    );
}

#[derive(Debug)]
struct CommandTranscriptGroup {
    event_index: usize,
    next_index: usize,
    command: String,
    output: String,
    status: Option<String>,
    consumed_event_indices: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandLifecycle {
    Running,
    Successful,
    Failed,
}

impl CommandTranscriptGroup {
    fn lifecycle(&self) -> CommandLifecycle {
        command_lifecycle(self.status.as_deref())
    }
}

fn command_lifecycle(status: Option<&str>) -> CommandLifecycle {
    let status = status.map(str::trim).filter(|status| !status.is_empty());
    let Some(status) = status else {
        return CommandLifecycle::Running;
    };
    let normalized = status.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "started" | "running" | "pending" | "in_progress"
    ) {
        return CommandLifecycle::Running;
    }
    if matches!(normalized.as_str(), "completed" | "success" | "succeeded")
        || parse_command_exit_code(&normalized) == Some(0)
    {
        return CommandLifecycle::Successful;
    }
    CommandLifecycle::Failed
}

fn parse_command_exit_code(status: &str) -> Option<i64> {
    status
        .strip_prefix("exit ")
        .and_then(|code| code.trim().parse().ok())
}

fn collect_command_group(
    events: &[TranscriptEvent],
    start: usize,
    consumed_command_events: &BTreeSet<usize>,
) -> Option<CommandTranscriptGroup> {
    if consumed_command_events.contains(&start) {
        return None;
    }
    let first = events.get(start)?;
    if !is_command_transcript_event(first) {
        return None;
    }
    if let Some(stable_key) = stable_command_group_key(first) {
        let mut group = new_command_group(first, start);
        for (index, event) in events.iter().enumerate().skip(start) {
            if index != start && consumed_command_events.contains(&index) {
                continue;
            }
            if !is_command_transcript_event(event) {
                continue;
            }
            if stable_command_group_key(event).as_deref() != Some(stable_key.as_str()) {
                continue;
            }
            merge_command_group_event(&mut group, event);
            if index != start {
                group.consumed_event_indices.push(index);
            }
        }
        group.next_index = start.saturating_add(1);
        return Some(group);
    }

    let key = contiguous_command_group_key(first);
    let mut group = new_command_group(first, start);
    let mut index = start;
    while let Some(event) = events.get(index) {
        if consumed_command_events.contains(&index)
            || !command_event_matches_contiguous_group(event, key.as_deref(), index == start)
        {
            break;
        }
        merge_command_group_event(&mut group, event);
        index += 1;
    }
    group.next_index = index;
    Some(group)
}

fn new_command_group(first: &TranscriptEvent, event_index: usize) -> CommandTranscriptGroup {
    CommandTranscriptGroup {
        event_index,
        next_index: event_index,
        command: command_text(first).unwrap_or_else(|| "command".to_owned()),
        output: String::new(),
        status: first.status().map(str::to_owned),
        consumed_event_indices: Vec::new(),
    }
}

fn command_event_matches_contiguous_group(
    event: &TranscriptEvent,
    key: Option<&str>,
    first: bool,
) -> bool {
    if first {
        return true;
    }
    if !is_command_transcript_event(event) {
        return false;
    }
    if stable_command_group_key(event).is_some() {
        return false;
    }
    match (key, contiguous_command_group_key(event)) {
        (Some(left), Some(right)) => left == right,
        (Some(_), None) | (None, Some(_)) | (None, None) => true,
    }
}

fn merge_command_group_event(group: &mut CommandTranscriptGroup, event: &TranscriptEvent) {
    if let Some(command) = command_text(event)
        && group.command == "command"
    {
        group.command = command;
    }
    if let Some(status) = event.status() {
        group.status = Some(status.to_owned());
    }
    match event {
        TranscriptEvent::ToolOutput { body, .. } => {
            if !body.is_empty() {
                group.output.push_str(body);
            }
        }
        TranscriptEvent::ToolCall { .. } => {}
        TranscriptEvent::Agent { .. } => {}
    }
}

fn push_command_group(
    lines: &mut Vec<Line<'static>>,
    group: &CommandTranscriptGroup,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) {
    let expanded = fold_state.is_expanded(group.event_index);
    let lifecycle = group.lifecycle();
    let (status_icon, status_color) = match lifecycle {
        CommandLifecycle::Running => (
            tui_running_status_icon(options.icon_mode, options.animation_frame),
            palette.accent,
        ),
        CommandLifecycle::Successful => {
            (tui_success_status_icon(options.icon_mode), palette.success)
        }
        CommandLifecycle::Failed => (command_failure_icon(options.icon_mode), palette.error),
    };
    let marker_style = Style::default()
        .fg(status_color)
        .add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::styled(format!("{status_icon} "), marker_style)];
    spans.extend(command_header_spans(&group.command, palette));
    lines.push(Line::from(spans));

    let (connector, fold_marker) = match (options.icon_mode, expanded) {
        (IconMode::Ascii, false) => ("\\- ", ">"),
        (IconMode::Ascii, true) => ("\\- ", "v"),
        (IconMode::Unicode | IconMode::Nerd, false) => ("└─ ", "▸"),
        (IconMode::Unicode | IconMode::Nerd, true) => ("└─ ", "▾"),
    };
    let output_lines = logical_line_count(&group.output);
    let noun = if output_lines == 1 { "line" } else { "lines" };
    let mut summary = format!("{fold_marker} {output_lines} output {noun}");
    if lifecycle == CommandLifecycle::Failed
        && let Some(status) = group
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        summary.push_str(" · ");
        summary.push_str(status);
    }
    lines.push(Line::from(vec![
        Span::styled(connector, Style::default().fg(palette.muted)),
        Span::styled(summary, Style::default().fg(palette.muted)),
    ]));
    if !expanded {
        return;
    }
    if !group.output.is_empty() {
        push_indented_body_lines(lines, &group.output, Style::default().fg(palette.text));
    }
}

fn command_failure_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "x",
        IconMode::Unicode => "✗",
        IconMode::Nerd => tui_failure_status_icon(mode),
    }
}

fn logical_line_count(body: &str) -> usize {
    body.lines().count()
}

fn push_indented_body_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    let body = normalize_codex_powershell_wrapper_lines(body);
    for line in body.lines() {
        lines.push(Line::from(vec![
            Span::styled("   ", style),
            Span::styled(line.to_owned(), style),
        ]));
    }
    if body.ends_with('\n') {
        lines.push(Line::from(Span::styled("   ", style)));
    }
}

fn stable_command_group_key(event: &TranscriptEvent) -> Option<String> {
    is_command_transcript_event(event)
        .then(|| event.item_id().map(|item_id| format!("id:{item_id}")))
        .flatten()
}

fn contiguous_command_group_key(event: &TranscriptEvent) -> Option<String> {
    command_text(event).map(|command| format!("cmd:{command}"))
}

fn command_text(event: &TranscriptEvent) -> Option<String> {
    event
        .command()
        .map(normalize_shell_command_display)
        .or_else(|| match event {
            TranscriptEvent::ToolOutput {
                name: Some(name), ..
            }
            | TranscriptEvent::ToolCall {
                name: Some(name), ..
            } if name != "command" && name != "command_approval" => {
                Some(normalize_shell_command_display(name))
            }
            _ => None,
        })
}

fn is_command_transcript_event(event: &TranscriptEvent) -> bool {
    event.command().is_some()
        || event.item_id().is_some() && is_command_method_or_name(event)
        || is_command_method_or_name(event)
}

fn is_command_method_or_name(event: &TranscriptEvent) -> bool {
    match event {
        TranscriptEvent::ToolCall { method, name, .. } => {
            method.contains("commandExecution")
                || method.contains("execCommand")
                || matches!(name.as_deref(), Some("command" | "command_approval"))
        }
        TranscriptEvent::ToolOutput { method, name, .. } => {
            method.as_deref().is_some_and(|method| {
                method.contains("commandExecution") || method.contains("exec")
            }) || matches!(name.as_deref(), Some("command" | "command_approval"))
        }
        TranscriptEvent::Agent { .. } => false,
    }
}

fn push_tool_header(
    lines: &mut Vec<Line<'static>>,
    event: &TranscriptEvent,
    event_index: usize,
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
) {
    let expanded = fold_state.is_expanded(event_index);
    let marker = if expanded { "- " } else { "+ " };
    let style = match event.kind() {
        TranscriptEventKind::ToolCall => Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
        TranscriptEventKind::ToolOutput => Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD),
        TranscriptEventKind::Agent => Style::default().fg(palette.text),
    };
    let mut spans = vec![
        Span::styled(marker, style),
        Span::styled(tool_summary(event), style),
    ];
    let summary = tool_header_summary(event);
    if !summary.is_empty() {
        spans.push(Span::styled(
            format!("  {}", summary.join(", ")),
            Style::default().fg(palette.muted),
        ));
    }
    lines.push(Line::from(spans));
}

fn tool_summary(event: &TranscriptEvent) -> String {
    match event {
        TranscriptEvent::Agent { .. } => "agent".to_owned(),
        TranscriptEvent::ToolCall { method, name, .. } => {
            format!("call {}", name.as_deref().unwrap_or(method))
        }
        TranscriptEvent::ToolOutput { method, name, .. } => {
            let label = name.as_deref().or(method.as_deref()).unwrap_or("tool");
            format!("{label} output")
        }
    }
}

fn tool_header_summary(event: &TranscriptEvent) -> Vec<String> {
    let mut summary = Vec::new();
    if let Some(lines) = line_count_summary(event.body().lines().count()) {
        summary.push(lines);
    }
    if let Some(status) = event.status().filter(|status| !status.trim().is_empty()) {
        summary.push(status.to_owned());
    }
    summary
}

fn line_count_summary(line_count: usize) -> Option<String> {
    match line_count {
        0 => None,
        1 => Some("1 line".to_owned()),
        count => Some(format!("{count} lines")),
    }
}

fn command_header_spans(command: &str, palette: ThemePalette) -> Vec<Span<'static>> {
    let mut spans = vec![
        Span::styled("$", Style::default().fg(palette.muted)),
        Span::styled(" ", Style::default().fg(palette.text)),
    ];
    let executable_style = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let parameter_style = Style::default().fg(palette.warning);
    let normal_style = Style::default().fg(palette.text);
    let mut saw_executable = false;
    for segment in command_segments(command) {
        if segment.chars().all(char::is_whitespace) {
            spans.push(Span::styled(segment, normal_style));
        } else if !saw_executable {
            spans.push(Span::styled(segment, executable_style));
            saw_executable = true;
        } else if is_command_option_token(&segment) {
            spans.push(Span::styled(segment, parameter_style));
        } else {
            spans.push(Span::styled(segment, normal_style));
        }
    }
    spans
}

fn command_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut start = None;
    let mut current_whitespace = false;
    for (index, ch) in command.char_indices() {
        let whitespace = ch.is_whitespace();
        match start {
            None => {
                start = Some(index);
                current_whitespace = whitespace;
            }
            Some(segment_start) if whitespace != current_whitespace => {
                segments.push(command[segment_start..index].to_owned());
                start = Some(index);
                current_whitespace = whitespace;
            }
            Some(_) => {}
        }
    }
    if let Some(segment_start) = start {
        segments.push(command[segment_start..].to_owned());
    }
    segments
}

fn is_command_option_token(token: &str) -> bool {
    let token = token.trim();
    token.starts_with('-') && token.len() > 1 || token.starts_with("/p:")
}

fn push_json_params(
    lines: &mut Vec<Line<'static>>,
    params: &serde_json::Value,
    palette: ThemePalette,
) {
    lines.push(Line::from(Span::styled(
        "params:",
        Style::default()
            .fg(palette.muted)
            .add_modifier(Modifier::BOLD),
    )));
    let pretty = serde_json::to_string_pretty(params).unwrap_or_else(|_| params.to_string());
    for line in pretty.lines() {
        lines.push(json_syntax_line(line, palette));
    }
}

fn json_syntax_line(line: &str, palette: ThemePalette) -> Line<'static> {
    let mut spans = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch == '"' {
            let mut end = start + ch.len_utf8();
            let mut escaped = false;
            for (index, next) in chars.by_ref() {
                end = index + next.len_utf8();
                if escaped {
                    escaped = false;
                    continue;
                }
                if next == '\\' {
                    escaped = true;
                } else if next == '"' {
                    break;
                }
            }
            let token = &line[start..end];
            let after = line[end..].trim_start();
            let color = if after.starts_with(':') {
                palette.accent
            } else {
                palette.success
            };
            spans.push(Span::styled(token.to_owned(), Style::default().fg(color)));
        } else if ch.is_ascii_digit() || ch == '-' {
            let mut end = start + ch.len_utf8();
            while let Some((index, next)) = chars.peek().copied() {
                if next.is_ascii_digit() || matches!(next, '.' | 'e' | 'E' | '+' | '-') {
                    chars.next();
                    end = index + next.len_utf8();
                } else {
                    break;
                }
            }
            spans.push(Span::styled(
                line[start..end].to_owned(),
                Style::default().fg(palette.warning),
            ));
        } else {
            let mut end = start + ch.len_utf8();
            while let Some((index, next)) = chars.peek().copied() {
                if next == '"' || next.is_ascii_digit() || next == '-' {
                    break;
                }
                chars.next();
                end = index + next.len_utf8();
            }
            spans.push(Span::styled(
                line[start..end].to_owned(),
                Style::default().fg(palette.muted),
            ));
        }
    }
    Line::from(spans)
}

fn push_body_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    if body.is_empty() {
        return;
    }
    for line in body.lines() {
        lines.push(Line::from(Span::styled(line.to_owned(), style)));
    }
    if body.ends_with('\n') {
        lines.push(Line::raw(""));
    }
}

fn push_agent_body_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    for line in normalized_agent_body_lines(body) {
        lines.push(Line::from(Span::styled(line, style)));
    }
}

fn push_human_body_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => push_agent_body_lines(lines, &body, style),
        Some(StructuredTranscriptBody::UnknownJson) => push_body_lines(lines, body, style),
        None => push_agent_body_lines(lines, body, style),
    }
}

fn push_human_body_lines_with_options(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    style: Style,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) {
    if options.agent_markdown.is_none() {
        push_human_body_lines(lines, body, style);
        return;
    }
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => {
            push_agent_body_lines_with_options(lines, &body, style, palette, options);
        }
        Some(StructuredTranscriptBody::UnknownJson) => push_body_lines(lines, body, style),
        None => push_agent_body_lines_with_options(lines, body, style, palette, options),
    }
}

fn push_agent_body_lines_with_options(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    style: Style,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) {
    let body = normalize_codex_powershell_wrapper_lines(body);
    let Some(markdown_options) = options.agent_markdown else {
        push_agent_body_lines(lines, &body, style);
        return;
    };
    let source = body.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut rendered = markdown_preview_text(&source, palette, markdown_options);
    trim_empty_edge_lines(&mut rendered.lines);
    lines.extend(rendered.lines);
}

fn trim_empty_edge_lines(lines: &mut Vec<Line<'static>>) {
    while lines.first().is_some_and(line_is_empty) {
        lines.remove(0);
    }
    while lines.last().is_some_and(line_is_empty) {
        lines.pop();
    }
}

fn line_is_empty(line: &Line<'static>) -> bool {
    line.spans
        .iter()
        .all(|span| span.content.as_ref().trim().is_empty())
}

fn structured_stdout_body(event: &TranscriptEvent) -> Option<String> {
    let TranscriptEvent::ToolOutput { method, body, .. } = event else {
        return None;
    };
    if is_command_transcript_event(event) {
        return None;
    }
    if !matches!(
        method.as_deref(),
        Some("harness/stdout" | "workflow/stdout")
    ) {
        return None;
    }
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => Some(body),
        Some(StructuredTranscriptBody::UnknownJson) | None => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StructuredTranscriptBody {
    Known(String),
    UnknownJson,
}

fn structured_transcript_body(body: &str) -> Option<StructuredTranscriptBody> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let Some(object) = value.as_object() else {
        return Some(StructuredTranscriptBody::UnknownJson);
    };
    if let Some(summary) = object.get("summary").and_then(serde_json::Value::as_str) {
        return Some(StructuredTranscriptBody::Known(summary.trim().to_owned()));
    }
    if let Some(subject) = object.get("subject").and_then(serde_json::Value::as_str) {
        let mut message = subject.trim().to_owned();
        if let Some(body) = object
            .get("body")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|body| !body.is_empty())
        {
            if !message.is_empty() {
                message.push_str("\n\n");
            }
            message.push_str(body);
        }
        return Some(StructuredTranscriptBody::Known(message));
    }
    Some(StructuredTranscriptBody::UnknownJson)
}

fn normalized_agent_body_lines(body: &str) -> Vec<String> {
    let mut normalized = Vec::new();
    let mut prose = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        let display_line = normalize_codex_powershell_wrapper_lines(line);
        if in_fence {
            normalized.push(display_line);
            if is_fence_line(line) {
                in_fence = false;
            }
            continue;
        }
        if display_line != line {
            flush_prose(&mut normalized, &mut prose);
            normalized.push(display_line);
            continue;
        }
        if line.trim().is_empty() {
            flush_prose(&mut normalized, &mut prose);
            normalized.push(String::new());
            continue;
        }
        if is_fence_line(line) {
            flush_prose(&mut normalized, &mut prose);
            normalized.push(line.to_owned());
            in_fence = true;
            continue;
        }
        if is_markdown_preserved_line(line) {
            flush_prose(&mut normalized, &mut prose);
            normalized.push(line.to_owned());
        } else {
            prose.push(line.trim().to_owned());
        }
    }
    flush_prose(&mut normalized, &mut prose);
    if body.ends_with('\n') {
        normalized.push(String::new());
    }
    if normalized.is_empty() && !body.is_empty() {
        normalized.push(String::new());
    }
    normalized
}

fn flush_prose(lines: &mut Vec<String>, prose: &mut Vec<String>) {
    if prose.is_empty() {
        return;
    }
    lines.push(prose.join(" "));
    prose.clear();
}

fn is_fence_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

fn is_markdown_preserved_line(line: &str) -> bool {
    is_indented_code_line(line)
        || is_heading_line(line)
        || is_list_line(line)
        || is_blockquote_line(line)
        || is_table_line(line)
}

fn is_indented_code_line(line: &str) -> bool {
    line.starts_with("    ") || line.starts_with('\t')
}

fn markdown_marker_trimmed(line: &str) -> &str {
    line.trim_start_matches(' ')
}

fn is_heading_line(line: &str) -> bool {
    let trimmed = markdown_marker_trimmed(line);
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    (1..=6).contains(&hashes) && trimmed.chars().nth(hashes).is_some_and(char::is_whitespace)
}

fn is_list_line(line: &str) -> bool {
    let trimmed = markdown_marker_trimmed(line);
    let mut chars = trimmed.chars();
    if matches!(chars.next(), Some('-' | '*' | '+')) {
        return chars.next().is_some_and(char::is_whitespace);
    }
    let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
    digits > 0
        && trimmed
            .chars()
            .nth(digits)
            .is_some_and(|ch| matches!(ch, '.' | ')'))
        && trimmed
            .chars()
            .nth(digits + 1)
            .is_some_and(char::is_whitespace)
}

fn is_blockquote_line(line: &str) -> bool {
    markdown_marker_trimmed(line).starts_with('>')
}

fn is_table_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|') || trimmed.ends_with('|') || trimmed.contains(" | ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line_strings(text: &Text<'static>) -> Vec<String> {
        text.lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect()
    }

    fn span_style(line: &Line<'static>, content: &str) -> Option<Style> {
        line.spans
            .iter()
            .find(|span| span.content.as_ref() == content)
            .map(|span| span.style)
    }

    #[test]
    fn harness_answer_events_render_as_visible_quotes() {
        let events = vec![TranscriptEvent::tool_output(
            Some(TRANSCRIPT_HARNESS_ANSWER_METHOD.to_owned()),
            Some(TRANSCRIPT_HARNESS_ANSWER_NAME.to_owned()),
            "> selected answer\n> with notes\n",
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(
            line_strings(&render.text),
            vec!["> selected answer", "> with notes"]
        );
        assert!(render.header_lines.is_empty());
    }

    #[test]
    fn context_compaction_events_render_as_inline_notices() {
        let events = vec![TranscriptEvent::tool_output(
            Some(TRANSCRIPT_CONTEXT_COMPACTION_METHOD.to_owned()),
            Some(TRANSCRIPT_CONTEXT_COMPACTION_NAME.to_owned()),
            "Context compacted\n",
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(line_strings(&render.text), vec!["Context compacted"]);
        assert!(render.header_lines.is_empty());
    }

    #[test]
    fn codex_user_prompt_markers_preserve_powershell_wrapper_text() {
        let wrapper = r#"pwsh.exe -Command "Get-ChildItem src""#;
        let event = codex_session_prompt_marker_event(1, wrapper).unwrap();

        let render = render_semantic_transcript(
            &[event],
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(line_strings(&render.text), vec![format!("> {wrapper}")]);
    }

    #[test]
    fn forgra_overflow_marker_renders_as_muted_system_text() {
        let palette = ThemePalette::default();
        let event = semantic_overflow_marker_event(
            SemanticOverflowStats {
                dropped_events: 12,
                dropped_bytes: 4096,
            },
            ".forgra/tasks/task/logs/transcript.log",
        );

        let render = render_semantic_transcript(&[event], &TranscriptFoldState::default(), palette);
        let lines = line_strings(&render.text);

        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("Forgra omitted older live transcript events"));
        assert_eq!(
            span_style(&render.text.lines[0], &lines[0]).unwrap().fg,
            Some(palette.muted)
        );
    }

    #[test]
    fn agent_v2_summary_json_renders_human_summary() {
        let events = vec![TranscriptEvent::agent(
            r#"{"summary":"implementation complete","validation_summary":"cargo test passed","changed_files":["src/lib.rs"],"file_line_stats":null,"patch_artifact":null}"#,
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);
        let text = lines.join("\n");

        assert_eq!(lines, vec!["implementation complete"]);
        assert!(!text.contains("validation_summary"));
        assert!(!text.contains("changed_files"));
    }

    #[test]
    fn harness_stdout_summary_json_renders_human_summary() {
        let events = vec![TranscriptEvent::tool_output(
            Some("harness/stdout".to_owned()),
            Some("harness".to_owned()),
            r#"{"summary":"Review found no blocking issues.","details":["raw"]}"#,
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);
        let text = lines.join("\n");

        assert_eq!(lines, vec!["Review found no blocking issues."]);
        assert!(render.header_lines.is_empty());
        assert!(!text.contains("\"summary\""));
        assert!(!text.contains("details"));
    }

    #[test]
    fn commit_message_json_renders_subject_and_body() {
        let events = vec![TranscriptEvent::agent(
            r#"{"subject":"Polish transcript rendering","body":"Summarize structured output.\nKeep command blocks stable.","metadata":true}"#,
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);
        let text = lines.join("\n");

        assert_eq!(
            lines,
            vec![
                "Polish transcript rendering",
                "",
                "Summarize structured output. Keep command blocks stable."
            ]
        );
        assert!(!text.contains("\"subject\""));
        assert!(!text.contains("\"body\""));
        assert!(!text.contains("metadata"));
    }

    #[test]
    fn command_events_render_as_one_folded_block() {
        let palette = ThemePalette::default();
        let events = vec![
            TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "itemId": "cmd-1", "command": "cargo test" }),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "ok\n",
            )
            .with_item_id(Some("cmd-1".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("exit 0".to_owned())),
        ];

        let folded = render_semantic_transcript(&events, &TranscriptFoldState::default(), palette);
        let folded_lines = line_strings(&folded.text);

        assert_eq!(folded_lines.len(), 2);
        assert!(folded_lines[0].starts_with("✓ "));
        assert!(folded_lines[0].contains("$ cargo test"));
        assert_eq!(folded_lines[1], "└─ ▸ 1 output line");
        assert!(!folded_lines.join("\n").contains("exit 0"));
        assert!(!folded_lines.join("\n").contains("bytes"));
        assert_eq!(folded.header_lines, vec![(0, 0), (1, 0)]);
        assert_eq!(
            span_style(&folded.text.lines[0], "✓ ").unwrap().fg,
            Some(palette.success)
        );

        let mut fold_state = TranscriptFoldState::default();
        fold_state.toggle(0);
        let expanded = render_semantic_transcript(&events, &fold_state, palette);
        let expanded_lines = line_strings(&expanded.text).join("\n");

        assert!(expanded_lines.contains("└─ ▾ 1 output line\n   ok"));
        assert!(!expanded_lines.contains("details:"));
        assert!(!expanded_lines.contains("command_approval"));
    }

    #[test]
    fn codex_command_and_body_lines_normalize_powershell_wrappers_at_render_time() {
        let wrapper = r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command "Get-ChildItem src""#;
        let events = vec![
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                format!("  $ {wrapper}  \r\nembedded {wrapper}\n"),
            )
            .with_item_id(Some("cmd-pwsh".to_owned()))
            .with_command(Some(wrapper.to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-pwsh".to_owned()))
            .with_command(Some(wrapper.to_owned()))
            .with_status(Some("exit 0".to_owned())),
            TranscriptEvent::agent(format!("{wrapper}\nmentions {wrapper}\n")),
        ];
        let mut fold_state = TranscriptFoldState::default();
        fold_state.toggle(0);

        let render = render_semantic_transcript(&events, &fold_state, ThemePalette::default());
        let text = line_strings(&render.text).join("\n");

        assert!(text.contains("✓ $ Get-ChildItem src"), "{text}");
        assert!(text.contains("     $ Get-ChildItem src  "), "{text}");
        assert!(text.contains(&format!("   embedded {wrapper}")), "{text}");
        assert!(text.contains("\nGet-ChildItem src\n"), "{text}");
        assert!(text.contains(&format!("mentions {wrapper}")), "{text}");
        assert!(
            !text.contains("$ \"C:\\Program Files\\PowerShell"),
            "{text}"
        );
        assert_eq!(
            events[0].command(),
            Some(wrapper),
            "historical metadata remains unchanged"
        );
        assert!(events[0].body().contains(wrapper));
    }

    #[test]
    fn adjacent_command_events_group_without_item_id() {
        let events = vec![
            TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "command": "cargo test" }),
                "",
            )
            .with_command(Some("cargo test".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "ok\n",
            ),
        ];

        let folded = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(line_strings(&folded.text).len(), 2);
    }

    #[test]
    fn interleaved_command_events_group_by_item_id() {
        let events = vec![
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "test ok\n",
            )
            .with_item_id(Some("cmd-a".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "clippy ok\n",
            )
            .with_item_id(Some("cmd-b".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-a".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("exit 0".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-b".to_owned()))
            .with_command(Some("cargo clippy".to_owned()))
            .with_status(Some("exit 0".to_owned())),
        ];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);
        let command_lines = lines
            .iter()
            .filter(|line| line.contains("$ "))
            .cloned()
            .collect::<Vec<_>>();

        assert_eq!(command_lines.len(), 2);
        assert!(command_lines[0].contains("$ cargo test"));
        assert!(command_lines[1].contains("$ cargo clippy"));
        assert_eq!(lines[1], "└─ ▸ 1 output line");
        assert_eq!(lines[4], "└─ ▸ 1 output line");
        assert!(!lines.join("\n").contains("exit 0"));
        assert!(!lines.iter().any(|line| line.contains("$ command")));
        assert_eq!(render.header_lines, vec![(0, 0), (1, 0), (3, 1), (4, 1)]);
    }

    #[test]
    fn agent_prose_joins_single_newlines_inside_plain_paragraphs() {
        let events = vec![TranscriptEvent::agent(
            "This sentence was\nwrapped in the middle\nand should read as prose.\n\nNext paragraph.",
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(
            line_strings(&render.text),
            vec![
                "This sentence was wrapped in the middle and should read as prose.",
                "",
                "Next paragraph."
            ]
        );
    }

    #[test]
    fn agent_markdown_and_code_lines_keep_hard_breaks() {
        let events = vec![TranscriptEvent::agent(
            "# Heading\nintro line\ncontinues\n- list item\n> quote\n| a | b |\n| - | - |\n```\ncode line\n```\n    indented code\n",
        )];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );

        assert_eq!(
            line_strings(&render.text),
            vec![
                "# Heading",
                "intro line continues",
                "- list item",
                "> quote",
                "| a | b |",
                "| - | - |",
                "```",
                "code line",
                "```",
                "    indented code",
                "",
            ]
        );
    }

    #[test]
    fn semantic_transcript_default_rendering_stays_plain() {
        let events = vec![TranscriptEvent::agent(
            "# Heading\nwrapped\ntext\n\n- **bold** item\n",
        )];

        let default = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let explicit_default = render_semantic_transcript_with_options(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions::default(),
        );

        assert_eq!(
            line_strings(&default.text),
            line_strings(&explicit_default.text)
        );
        assert_eq!(default.header_lines, explicit_default.header_lines);
        assert!(line_strings(&default.text).join("\n").contains("**bold**"));
    }

    #[test]
    fn semantic_transcript_can_render_agent_markdown_with_full_preview() {
        let palette = ThemePalette::default();
        let events = vec![TranscriptEvent::agent(
            "# Heading\n\n- **bold** item\n\n| A | B |\n| --- | --- |\n| left | right |\n\n```rust\nfn main() {}\n```\n\n```mermaid\ngraph LR\n  Build --> Test\n```\n",
        )];

        let render = render_semantic_transcript_with_options(
            &events,
            &TranscriptFoldState::default(),
            palette,
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(MarkdownPreviewOptions::default()),
                ..SemanticTranscriptRenderOptions::default()
            },
        );
        let plain = line_strings(&render.text).join("\n");

        assert!(plain.contains("# Heading"));
        assert!(plain.contains("- bold item"));
        assert!(!plain.contains("**bold**"));
        assert!(plain.contains("| A"));
        assert!(plain.contains("fn main() {}"));
        assert!(plain.contains("Build"));
        assert!(plain.contains("Test"));
        assert!(!plain.contains("graph LR"));
        assert!(render.text.lines.iter().any(|line| {
            line.spans.iter().any(|span| {
                span.content.contains("fn") && span.style.fg.is_some_and(|fg| fg != palette.text)
            })
        }));
    }

    #[test]
    fn semantic_transcript_agent_markdown_trims_block_edge_blanks() {
        let events = vec![
            TranscriptEvent::agent("before"),
            TranscriptEvent::agent("\n\n# Heading\n\n"),
        ];

        let render = render_semantic_transcript_with_options(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(MarkdownPreviewOptions::default()),
                ..SemanticTranscriptRenderOptions::default()
            },
        );

        assert_eq!(line_strings(&render.text), vec!["before", "", "# Heading"]);
    }

    #[test]
    fn successful_command_summary_shows_zero_lines_and_suppresses_status() {
        let events = vec![
            TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "itemId": "cmd-1", "command": "cargo test" }),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("exit 0".to_owned())),
        ];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);

        assert_eq!(lines[1], "└─ ▸ 0 output lines");
        assert!(!lines.join("\n").contains("exit 0"));
        assert!(!lines.join("\n").contains("bytes"));

        let mut fold_state = TranscriptFoldState::default();
        fold_state.toggle(0);
        let expanded = render_semantic_transcript(&events, &fold_state, ThemePalette::default());
        let expanded_lines = line_strings(&expanded.text);

        assert_eq!(expanded_lines.len(), 2);
        assert!(expanded_lines[0].contains("✓ $ cargo test"));
        assert_eq!(expanded_lines[1], "└─ ▾ 0 output lines");
        assert!(!expanded_lines.join("\n").contains("command_approval"));
    }

    #[test]
    fn generic_tool_headers_omit_bytes_and_zero_line_summaries() {
        let events = vec![
            TranscriptEvent::tool_call(
                "item/tool/read",
                Some("read_file".to_owned()),
                json!({ "path": "src/lib.rs" }),
                "",
            ),
            TranscriptEvent::tool_output(
                Some("item/tool/read/output".to_owned()),
                Some("read_file".to_owned()),
                "alpha\nbeta\n",
            ),
        ];

        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let lines = line_strings(&render.text);

        assert!(lines[0].contains("call read_file"));
        assert!(!lines[0].contains("0 lines"));
        assert!(!lines[0].contains("bytes"));
        assert!(lines[2].contains("2 lines"));
        assert!(!lines[2].contains("bytes"));
    }

    #[test]
    fn command_header_colors_executable_flags_and_marker_separately() {
        let palette = ThemePalette::default();
        let events = vec![
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "ok\n",
            )
            .with_command(Some("cargo test --all -- -D warnings".to_owned())),
        ];

        let render = render_semantic_transcript(&events, &TranscriptFoldState::default(), palette);
        let line = &render.text.lines[0];

        assert_eq!(span_style(line, "$").unwrap().fg, Some(palette.muted));
        let cargo = span_style(line, "cargo").unwrap();
        assert_eq!(cargo.fg, Some(palette.accent));
        assert!(cargo.add_modifier.contains(Modifier::BOLD));
        assert_eq!(span_style(line, "--all").unwrap().fg, Some(palette.warning));
        assert_eq!(span_style(line, "-D").unwrap().fg, Some(palette.warning));
        assert_eq!(span_style(line, "test").unwrap().fg, Some(palette.text));
        assert_eq!(span_style(line, "warnings").unwrap().fg, Some(palette.text));
    }

    #[test]
    fn command_summary_suffix_span_uses_muted_style() {
        let palette = ThemePalette::default();
        let events = vec![
            TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "itemId": "cmd-1", "command": "cargo test" }),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("command".to_owned()),
                "one\ntwo\n",
            )
            .with_item_id(Some("cmd-1".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("exit 0".to_owned())),
        ];

        let render = render_semantic_transcript(&events, &TranscriptFoldState::default(), palette);
        let line = &render.text.lines[1];

        assert_eq!(
            span_style(line, "▸ 2 output lines").unwrap().fg,
            Some(palette.muted)
        );
    }

    #[test]
    fn command_lifecycle_covers_running_success_and_terminal_failures() {
        for status in [
            None,
            Some("started"),
            Some("running"),
            Some("pending"),
            Some("in_progress"),
        ] {
            assert_eq!(command_lifecycle(status), CommandLifecycle::Running);
        }
        for status in [
            Some("exit 0"),
            Some("completed"),
            Some("success"),
            Some("succeeded"),
        ] {
            assert_eq!(command_lifecycle(status), CommandLifecycle::Successful);
        }
        for status in [
            Some("exit 101"),
            Some("failed"),
            Some("cancelled"),
            Some("interrupted"),
            Some("rejected"),
            Some("denied"),
        ] {
            assert_eq!(command_lifecycle(status), CommandLifecycle::Failed);
        }
    }

    #[test]
    fn command_presentation_animates_and_uses_icon_mode_fallbacks() {
        let palette = ThemePalette::default();
        let event = TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("command".to_owned()),
            "one\ntwo",
        )
        .with_command(Some("cargo test --all".to_owned()));
        let render = |icon_mode, animation_frame| {
            render_semantic_transcript_with_options(
                std::slice::from_ref(&event),
                &TranscriptFoldState::default(),
                palette,
                SemanticTranscriptRenderOptions {
                    icon_mode,
                    animation_frame,
                    ..SemanticTranscriptRenderOptions::default()
                },
            )
        };

        let unicode_0 = render(IconMode::Unicode, 0);
        let unicode_1 = render(IconMode::Unicode, 1);
        assert!(unicode_0.has_running_commands);
        assert_ne!(
            line_strings(&unicode_0.text)[0],
            line_strings(&unicode_1.text)[0]
        );
        assert_eq!(line_strings(&unicode_0.text)[1], "└─ ▸ 2 output lines");
        assert!(line_strings(&render(IconMode::Ascii, 1).text)[0].starts_with("\\ $"));
        assert_eq!(
            line_strings(&render(IconMode::Ascii, 1).text)[1],
            "\\- > 2 output lines"
        );
        assert_eq!(
            line_strings(&render(IconMode::Nerd, 0).text)[1],
            "└─ ▸ 2 output lines"
        );
    }

    #[test]
    fn failed_command_uses_error_icon_and_failure_only_detail() {
        let palette = ThemePalette::default();
        let event = TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "failure without final newline",
        )
        .with_command(Some("cargo test".to_owned()))
        .with_status(Some("exit 101".to_owned()));
        let render = render_semantic_transcript(&[event], &TranscriptFoldState::default(), palette);
        let lines = line_strings(&render.text);

        assert!(lines[0].starts_with("✗ $"));
        assert_eq!(lines[1], "└─ ▸ 1 output line · exit 101");
        assert_eq!(
            span_style(&render.text.lines[0], "✗ ").unwrap().fg,
            Some(palette.error)
        );
        assert!(!render.has_running_commands);
    }
}
