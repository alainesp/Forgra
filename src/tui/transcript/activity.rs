use super::*;

pub(super) enum ConversationBlock<'a> {
    Message(usize),
    JoinedAgent(String),
    Activity(Vec<Call<'a>>),
}

pub(super) struct Call<'a> {
    offset: usize,
    records: Vec<&'a TranscriptEvent>,
    category: &'static str,
    command: Option<String>,
    status: Option<&'a str>,
    approval: Option<&'a TranscriptEvent>,
}

pub(super) fn labels(event: &TranscriptEvent) -> (&str, &str) {
    match event {
        TranscriptEvent::Agent { .. } => ("", ""),
        TranscriptEvent::ToolCall { method, name, .. } => {
            (method, name.as_deref().unwrap_or_default())
        }
        TranscriptEvent::ToolOutput { method, name, .. } => (
            method.as_deref().unwrap_or_default(),
            name.as_deref().unwrap_or_default(),
        ),
    }
}

fn category(event: &TranscriptEvent) -> &'static str {
    let (method, name) = labels(event);
    if is_command_transcript_event(event) {
        return "command";
    }
    if method.contains("fileChange")
        || (method == "acp/tool"
            && event.body().starts_with("--- ")
            && event.body().contains("\n+++ "))
    {
        return "edit";
    }
    let label = if name.is_empty() { method } else { name };
    match label.to_ascii_lowercase().as_str() {
        "apply_patch" | "edit_file" | "write_file" | "replace_file_content" => "edit",
        "read_file" | "view_file" => "read",
        "search" | "web_search" | "grep_search" => "search",
        "command" | "exec_command" | "run_command" => "command",
        _ => "other tool",
    }
}

fn is_message(event: &TranscriptEvent) -> bool {
    let (method, name) = labels(event);
    matches!(event, TranscriptEvent::Agent { .. })
        || context_compaction_notice_body(event).is_some()
        || method.starts_with("workflow/")
        || method.starts_with("harness/")
        || method.starts_with("forgra/") && method != "forgra/test-command"
        || method.starts_with("acp/") && method != "acp/tool"
        || method.ends_with("requestApproval")
        || method.ends_with("requestUserInput")
        || matches!(
            method,
            "warning"
                | "error"
                | "turn/completed"
                | "turn/interrupted"
                | "turn/failed"
                | "retry"
                | "recovery"
                | "question"
                | "answer"
                | "approval"
                | "steer"
                | "prompt"
        )
        || method != "acp/tool"
            && matches!(
                name,
                "error"
                    | "warning"
                    | "codex"
                    | "user_input"
                    | "question"
                    | "approval"
                    | "command_approval"
                    | "file_approval"
                    | "permission_approval"
                    | "answer"
                    | "retry"
                    | "recovery"
                    | "steer"
            )
}

impl<'a> Call<'a> {
    fn lifecycle(&self) -> CommandLifecycle {
        if self
            .records
            .iter()
            .all(|event| labels(event).0 == "item/commandExecution/approved")
        {
            return CommandLifecycle::Unknown;
        }
        if self.status.is_none() && self.category != "command" {
            return CommandLifecycle::Unknown;
        }
        if self.status.is_none() && labels(self.records[0]).0 == "item/completed" {
            return CommandLifecycle::Unknown;
        }
        command_lifecycle(self.status)
    }

    fn accepts(&self, event: &TranscriptEvent) -> bool {
        let first = self.records[0];
        if first.item_id().is_some()
            || matches!(event, TranscriptEvent::ToolCall { .. })
            || matches!(
                self.lifecycle(),
                CommandLifecycle::Successful | CommandLifecycle::Failed
            )
        {
            return false;
        }
        let (method, name) = labels(event);
        if method == "item/started" {
            return false;
        }
        if self.category == "command" && category(event) == "command" {
            return !matches!((&self.command,command_text(event)),(Some(left),Some(right)) if *left!=right);
        }
        let previous = labels(first);
        (!name.is_empty()
            && name == previous.1
            && matches!(first, TranscriptEvent::ToolCall { .. }))
            || (method.ends_with("outputDelta") && (method, name) == previous)
    }

    fn push_details(&self, lines: &mut Vec<Line<'static>>, palette: ThemePalette) {
        let start = lines.len();
        let (method, name) = labels(self.records[0]);
        let title = self
            .records
            .iter()
            .find_map(|record| record.command())
            .or_else(|| self.approval.and_then(TranscriptEvent::command))
            .unwrap_or(if name.is_empty() { method } else { name });
        lines.extend(title.lines().map(|line| Line::raw(line.to_owned())));
        let mut output = String::new();
        for event in self
            .approval
            .into_iter()
            .chain(self.records.iter().copied())
        {
            if let TranscriptEvent::ToolCall { params, .. } = event {
                push_json_params(lines, params, palette);
            }
            output.push_str(event.body());
        }
        if !output.is_empty() {
            push_indented_body_lines(lines, &output, Style::default().fg(palette.text));
        }
        for line in &mut lines[start..] {
            line.spans.insert(0, Span::raw("      "));
        }
        while lines.len() > start && lines.last().is_some_and(line_is_empty) {
            lines.pop();
        }
    }

    fn merge(&mut self, event: &'a TranscriptEvent) {
        // ACP updates are cumulative snapshots. Codex deltas are fragments.
        if labels(event).0 == "acp/tool" {
            self.records.clear();
        }
        self.records.push(event);
        if self.category == "other tool" {
            self.category = category(event);
        }
        if self.category == "command" && self.command.is_none() {
            self.command = command_text(event).or_else(|| self.approval.and_then(command_text));
        }
        if let Some(status) = event.status()
            && !(matches!(
                self.lifecycle(),
                CommandLifecycle::Successful | CommandLifecycle::Failed
            ) && command_lifecycle(Some(status)) == CommandLifecycle::Running)
        {
            self.status = Some(status);
        }
    }
}

#[test]
fn full_access_command_waits_for_execution_and_merges_by_item() {
    use CommandLifecycle::*;
    let command = |method: &str, status: Option<&str>| {
        TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), String::new())
            .with_item_id(Some("cleanup".into()))
            .with_command(Some("Remove-Item scratch.tmp".into()))
            .with_status(status.map(str::to_owned))
    };
    let approved = command("item/commandExecution/approved", None);
    let started = command("item/started", Some("started"));
    for (events, expected) in [
        (vec![approved.clone()], Unknown),
        (vec![approved.clone(), approved.clone()], Unknown),
        (vec![approved.clone(), started.clone()], Running),
        (
            vec![
                started.clone(),
                approved.clone(),
                command("item/completed", Some("failed")),
            ],
            Failed,
        ),
        (
            vec![
                approved.clone(),
                started.clone(),
                command("item/completed", Some("completed")),
            ],
            Successful,
        ),
        (
            vec![
                approved,
                started,
                command("item/completed", Some("interrupted")),
            ],
            Failed,
        ),
    ] {
        let mut blocks = conversation_blocks(&events, &|i| 300 + i);
        let [ConversationBlock::Activity(calls)] = blocks.as_mut_slice() else {
            panic!()
        };
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].offset, 300);
        assert_eq!(calls[0].lifecycle(), expected);
        interrupt_unfinished(calls);
        assert_eq!(
            calls[0].lifecycle(),
            if expected == Running {
                Failed
            } else {
                expected
            }
        );
    }
}

pub(super) fn interrupt_unfinished(calls: &mut [Call<'_>]) {
    for call in calls {
        if call.lifecycle() == CommandLifecycle::Running {
            call.status = Some("interrupted");
        }
    }
}

pub(super) fn conversation_blocks<'a>(
    events: &'a [TranscriptEvent],
    offset: &dyn Fn(usize) -> usize,
) -> Vec<ConversationBlock<'a>> {
    group_events(events, offset, |_| {})
}

pub(in crate::tui) fn folded_tool_updates(events: &[TranscriptEvent]) -> Vec<bool> {
    let mut folded = vec![false; events.len()];
    group_events(events, &|i| i, |i| folded[i] = true);
    folded
}

fn group_events<'a>(
    events: &'a [TranscriptEvent],
    offset: &dyn Fn(usize) -> usize,
    mut on_folded_update: impl FnMut(usize),
) -> Vec<ConversationBlock<'a>> {
    let mut blocks: Vec<ConversationBlock> = Vec::new();
    let mut by_id: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut approvals = BTreeMap::new();
    let mut turn_start = 0;
    let mut folded_update = false;
    for (i, event) in events.iter().enumerate() {
        let follows_update = std::mem::take(&mut folded_update);
        let (method, _) = labels(event);
        if matches!(method, "initialize" | "initialized" | "acp/initialize")
            || event.body().starts_with("Codex app-server initialized:")
                && matches!(method, "harness/stdout" | "workflow/stdout")
                && event.body().lines().count() == 1
        {
            continue;
        }
        if is_message(event) {
            // Only folded tool records are transparent. Adjacent messages can
            // represent deliberate boundaries, even when both are agent text.
            if follows_update
                && let TranscriptEvent::Agent { body } = event
                && let Some(last) = blocks.last_mut()
            {
                if let ConversationBlock::Message(previous) = last
                    && let TranscriptEvent::Agent { body } = &events[*previous]
                {
                    *last = ConversationBlock::JoinedAgent(body.clone());
                }
                if let ConversationBlock::JoinedAgent(joined) = last {
                    joined.push_str(body);
                    continue;
                }
            }
            if native_prompt_text(event).is_some()
                || matches!(
                    method,
                    "turn/completed" | "turn/interrupted" | "turn/failed"
                )
            {
                for block in &mut blocks[turn_start..] {
                    if let ConversationBlock::Activity(calls) = block {
                        interrupt_unfinished(calls);
                    }
                }
                turn_start = blocks.len();
                by_id.clear();
                approvals.clear();
            }
            if method.ends_with("requestApproval")
                && let Some(id) = event.item_id()
            {
                if let Some(&(block, index)) = by_id.get(id)
                    && let ConversationBlock::Activity(calls) = &mut blocks[block]
                {
                    calls[index].approval = Some(event);
                } else {
                    approvals.insert(id, event);
                }
            }
            blocks.push(ConversationBlock::Message(i));
            continue;
        }
        let key = event.item_id().filter(|s| !s.is_empty());
        let existing = if let Some(key) = key {
            by_id.get(key).copied()
        } else if let Some(ConversationBlock::Activity(calls)) = blocks.last()
            && calls.last().is_some_and(|call| call.accepts(event))
        {
            Some((blocks.len() - 1, calls.len() - 1))
        } else {
            None
        };
        if let Some((block, index)) = existing
            && let ConversationBlock::Activity(calls) = &mut blocks[block]
        {
            calls[index].merge(event);
            folded_update = matches!(event, TranscriptEvent::ToolOutput { .. });
            if folded_update {
                on_folded_update(i);
            }
            continue;
        }
        if !matches!(blocks.last(), Some(ConversationBlock::Activity(_))) {
            blocks.push(ConversationBlock::Activity(Vec::new()));
        }
        let index = blocks.len() - 1;
        let ConversationBlock::Activity(calls) = &mut blocks[index] else {
            unreachable!()
        };
        if let Some(key) = key {
            by_id.insert(key, (index, calls.len()));
        }
        let mut call = Call {
            offset: offset(i),
            records: Vec::new(),
            category: category(event),
            command: None,
            status: None,
            approval: key.and_then(|id| approvals.remove(id)),
        };
        call.merge(event);
        calls.push(call);
    }
    blocks
}

impl TranscriptFoldState {
    // Live buffers number events, while saved previews use byte offsets.
    // Match logical calls from the tail, where both bounded views overlap.
    pub(in crate::tui) fn into_saved(
        self,
        live: &[TranscriptEvent],
        dropped: usize,
        saved: &[TranscriptEvent],
        offsets: &[usize],
    ) -> Self {
        fn calls<'a>(
            events: &'a [TranscriptEvent],
            offset: impl Fn(usize) -> usize,
        ) -> Vec<(usize, Call<'a>)> {
            let mut result = Vec::new();
            for block in conversation_blocks(events, &offset) {
                if let ConversationBlock::Activity(group) = block {
                    let first = group[0].offset;
                    result.extend(group.into_iter().map(|call| (first, call)));
                }
            }
            result
        }
        let marker = usize::from(
            live.first()
                .and_then(semantic_overflow_marker_body)
                .is_some(),
        );
        let live = calls(live, |i| dropped + i.saturating_sub(marker));
        let saved = calls(saved, |i| offsets[i]);
        let mut state = Self::default();
        for ((group, call), (target_group, target)) in live.iter().rev().zip(saved.iter().rev()) {
            if call.records[0].item_id() != target.records[0].item_id()
                || labels(call.records[0]) != labels(target.records[0])
                || call.command != target.command
            {
                break;
            }
            for (old, new) in [
                (FoldId::Group(*group), FoldId::Group(*target_group)),
                (FoldId::Call(call.offset), FoldId::Call(target.offset)),
            ] {
                if self.is_expanded(old) {
                    state.expanded.insert(new);
                }
                if self.selected == Some(old) {
                    state.selected = Some(new);
                }
            }
        }
        state
    }
}

fn marker(mode: IconMode, open: bool) -> &'static str {
    match (mode, open) {
        (IconMode::Ascii, false) => ">",
        (IconMode::Ascii, true) => "v",
        (_, false) => "▸",
        (_, true) => "▾",
    }
}

fn summary_spans(
    calls: &[Call],
    connected: bool,
    running: Option<&Call>,
    open: bool,
    width: usize,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) -> Vec<Span<'static>> {
    let mode = options.icon_mode;
    let sep = if mode == IconMode::Ascii {
        " | "
    } else {
        " · "
    };
    let failures = calls
        .iter()
        .filter(|call| call.lifecycle() == CommandLifecycle::Failed)
        .count();
    let spinner = tui_running_status_icon(mode, options.animation_frame);
    let indent = match (connected, mode) {
        (false, _) => "  ",
        (true, IconMode::Ascii) => "\\ ",
        (true, _) => "└ ",
    };
    let prefix = running.map_or_else(
        || format!("{indent}{} ", marker(mode, open)),
        |call| {
            format!(
                "{indent}{spinner} Running {}{}{sep}",
                if matches!(call.category, "edit" | "other tool") {
                    "an "
                } else {
                    "a "
                },
                call.category
            )
        },
    );
    let mut full = Vec::new();
    let mut short = Vec::new();
    for (kind, abbr) in [
        ("command", "cmd"),
        ("edit", "edit"),
        ("read", "read"),
        ("search", "find"),
        ("other tool", "other"),
    ] {
        let n = calls.iter().filter(|c| c.category == kind).count();
        if n > 0 {
            let suffix = match (n, kind) {
                (1, _) => "",
                (_, "search") => "es",
                _ => "s",
            };
            full.push(format!("{n} {kind}{suffix}"));
            short.push(format!("{n} {abbr}"));
        }
    }
    let mut failure_sep = if failures > 0 { sep } else { "" };
    let mut failure = if failures > 0 {
        format!("{failures} failed")
    } else {
        String::new()
    };
    let suffix_width = display_width(failure_sep) + display_width(&failure);
    let title = [
        full.join(sep),
        short.join(sep),
        format!("{} total", calls.len()),
    ]
    .into_iter()
    .map(|counts| format!("{prefix}{counts}"))
    .find(|s| display_width(s) + suffix_width <= width)
    .unwrap_or_else(|| {
        let icon = if running.is_some() {
            spinner
        } else {
            marker(mode, open)
        };
        let compact = format!("{icon} {}", calls.len());
        let compact_width = display_width(&compact);
        let connector_width = if connected { display_width(indent) } else { 0 };
        if failures > 0 && connector_width + compact_width + suffix_width > width {
            failure_sep = " ";
            failure = format!("!{failures}");
        }
        let needed = compact_width + display_width(failure_sep) + display_width(&failure);
        if connected && needed + connector_width <= width {
            format!("{indent}{compact}")
        } else if needed <= width {
            compact
        } else {
            failure_sep = "";
            if running.is_some() {
                spinner.into()
            } else if failures == 0 {
                calls.len().to_string()
            } else {
                String::new()
            }
        }
    });
    let mut spans = vec![Span::styled(
        format!("{title}{failure_sep}"),
        Style::default().fg(palette.activity_summary),
    )];
    if !failure.is_empty() {
        spans.push(Span::styled(
            failure,
            Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

pub(super) fn render_activity(
    lines: &mut Vec<Line<'static>>,
    headers: &mut Vec<(usize, FoldId)>,
    calls: &[Call],
    connected: bool,
    state: &TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) -> bool {
    let mode = options.icon_mode;
    let width = options
        .agent_markdown
        .map_or(usize::MAX, |o| o.max_width.unwrap_or(1))
        .max(1);
    let sep = if mode == IconMode::Ascii {
        " | "
    } else {
        " · "
    };
    let group = FoldId::Group(calls[0].offset);
    let open = state.is_expanded(group);
    let running = calls
        .iter()
        .rev()
        .find(|call| call.lifecycle() == CommandLifecycle::Running);
    let spinner = tui_running_status_icon(mode, options.animation_frame);
    let spans = summary_spans(calls, connected, running, open, width, palette, options);
    let mut header = |lines: &mut Vec<Line<'static>>, id, spans| {
        headers.push((lines.len(), id));
        let mut line = Line::from(truncate_spans_to_width(
            spans,
            width.min(u16::MAX as usize) as u16,
        ));
        if state.selected == Some(id) {
            for span in &mut line.spans {
                span.style = span.style.add_modifier(Modifier::REVERSED);
            }
        }
        lines.push(line);
    };
    header(lines, group, spans);
    if open {
        for call in calls {
            let id = FoldId::Call(call.offset);
            let expanded = state.is_expanded(id);
            let (icon, color) = match call.lifecycle() {
                CommandLifecycle::Running => (spinner, palette.accent),
                CommandLifecycle::Failed => (command_failure_icon(mode), palette.error),
                CommandLifecycle::Successful => (tui_success_status_icon(mode), palette.success),
                CommandLifecycle::Unknown => ("-", palette.muted),
            };
            let mut spans = vec![Span::styled(
                format!("    {} {icon} ", marker(mode, expanded)),
                Style::default().fg(color),
            )];
            if let Some(command) = &call.command {
                spans.extend(command_header_spans(
                    command.lines().next().unwrap_or_default(),
                    palette,
                ));
            } else {
                let (method, name) = labels(call.records[0]);
                let title = [name, method, call.category]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                spans.push(Span::raw(
                    title.lines().next().unwrap_or_default().to_owned(),
                ));
            }
            if call.lifecycle() == CommandLifecycle::Failed {
                spans.push(Span::styled(
                    format!("{sep}{}", call.status.unwrap_or("failed")),
                    Style::default().fg(color),
                ));
            }
            header(lines, id, spans);
            if expanded {
                call.push_details(lines, palette);
            }
        }
    }
    running.is_some()
}
