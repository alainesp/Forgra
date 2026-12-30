use super::*;

pub(super) const FALLBACK_CATEGORY: &str = "tool";

pub(super) enum ConversationBlock<'a> {
    Message(usize),
    Review {
        key: &'a str,
        offset: usize,
        event: usize,
    },
    JoinedAgent(usize, String),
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
            match method.as_deref() {
                Some("acp/tool/edit") => "acp/tool",
                other => other.unwrap_or_default(),
            },
            name.as_deref().unwrap_or_default(),
        ),
    }
}

fn category(event: &TranscriptEvent) -> &'static str {
    let (method, name) = labels(event);
    if is_command_transcript_event(event) {
        return "command";
    }
    if matches!(event,TranscriptEvent::ToolOutput {method:Some(m),..} if m=="acp/tool/edit")
        || method == "acp/tool" && name.to_ascii_lowercase().starts_with("update ")
        || method.contains("fileChange")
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
        _ => FALLBACK_CATEGORY,
    }
}

pub(in crate::tui) fn is_message(event: &TranscriptEvent) -> bool {
    let (method, name) = labels(event);
    matches!(event, TranscriptEvent::Agent { .. })
        || context_compaction_notice_body(event).is_some()
        || method.starts_with("workflow/")
        || method.starts_with("harness/")
        || method.starts_with("item/autoApprovalReview/")
        || method.starts_with("forgra/") && method != "forgra/test-command"
        || method.starts_with("acp/") && method != "acp/tool"
        || method.ends_with("requestApproval")
        || method.ends_with("requestUserInput")
        || codex_session::is_codex_question(method)
        || is_muse_steered_prompt_event(event)
        || is_opencode_injected_background_event(event)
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

    fn recorded_command(&self) -> Option<&str> {
        self.records
            .iter()
            .find_map(|record| record.command())
            .or_else(|| self.approval.and_then(TranscriptEvent::command))
    }

    fn push_details(&self, lines: &mut Vec<Line<'static>>, palette: ThemePalette) {
        let start = lines.len();
        let (method, name) = labels(self.records[0]);
        let title = self
            .recorded_command()
            .unwrap_or(if name.is_empty() { method } else { name });
        lines.extend(title.lines().map(|line| Line::raw(line.to_owned())));
        let mut output = String::new();
        for event in self
            .approval
            .into_iter()
            .chain(self.records.iter().copied())
        {
            if let TranscriptEvent::ToolCall { params, .. } = event
                && !params.is_null()
            {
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
        if self.category == FALLBACK_CATEGORY {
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

/// Select the exact records used by open calls, including interleaved deltas
/// and only the last cumulative ACP snapshot.
pub(in crate::tui) fn expanded_records(
    events: &[TranscriptEvent],
    offsets: &[usize],
    folds: &TranscriptFoldState,
) -> Vec<(usize, Vec<usize>)> {
    let indices: std::collections::HashMap<_, _> = events
        .iter()
        .enumerate()
        .map(|(i, e)| (std::ptr::from_ref(e), i))
        .collect();
    let mut selected = Vec::new();
    for block in conversation_blocks(events, &|i| offsets[i]) {
        if let ConversationBlock::Activity(calls) = block {
            // Copy sees the whole group, including calls whose headers were
            // expanded in a later display section.
            let mut open = folds
                .groups
                .get(&calls[0].offset)
                .is_some_and(|g| folds.is_expanded(FoldId::Group(g.first)));
            for call in calls {
                open |= folds.is_expanded(FoldId::Group(call.offset));
                if open && folds.is_expanded(FoldId::Call(call.offset)) {
                    selected.push((
                        call.offset,
                        call.records
                            .into_iter()
                            .map(|e| indices[&std::ptr::from_ref(e)])
                            .collect(),
                    ));
                }
            }
        }
    }
    selected
}

pub(super) fn conversation_blocks<'a>(
    events: &'a [TranscriptEvent],
    offset: &dyn Fn(usize) -> usize,
) -> Vec<ConversationBlock<'a>> {
    group_events(events, offset, |_, _| {})
}

pub(in crate::tui) fn folded_tool_updates(events: &[TranscriptEvent]) -> Vec<bool> {
    let mut folded = vec![false; events.len()];
    group_events(events, &|i| i, |i, _| {
        folded[i] = matches!(events[i], TranscriptEvent::ToolOutput { .. })
    });
    folded
}

pub(in crate::tui) fn record_owners(events: &[TranscriptEvent]) -> Vec<usize> {
    let mut owners: Vec<_> = (0..events.len()).collect();
    group_events(events, &|i| i, |i, owner| owners[i] = owner);
    owners
}

pub(in crate::tui) fn hidden_initialization(event: &TranscriptEvent) -> bool {
    let (method, _) = labels(event);
    matches!(method, "initialize" | "initialized" | "acp/initialize")
        || event.body().starts_with("Codex app-server initialized:")
            && matches!(method, "harness/stdout" | "workflow/stdout")
            && event.body().lines().count() == 1
}

fn group_events<'a>(
    events: &'a [TranscriptEvent],
    offset: &dyn Fn(usize) -> usize,
    mut on_folded_update: impl FnMut(usize, usize),
) -> Vec<ConversationBlock<'a>> {
    let mut blocks: Vec<ConversationBlock> = Vec::new();
    let mut by_id: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut approvals = BTreeMap::new();
    let mut reviews = BTreeMap::new();
    let mut turn_start = 0;
    let mut folded_update = false;
    for (i, event) in events.iter().enumerate() {
        let follows_update = std::mem::take(&mut folded_update);
        if hidden_initialization(event) {
            continue;
        }
        let (method, _) = labels(event);
        if method.starts_with("item/autoApprovalReview/")
            && let Some(key) = event.item_id()
        {
            if let Some(&(block, owner)) = reviews.get(key) {
                if method.ends_with("/completed")
                    && let ConversationBlock::Review { event, .. } = &mut blocks[block]
                {
                    *event = i;
                }
                on_folded_update(i, owner);
            } else {
                reviews.insert(key, (blocks.len(), i));
                blocks.push(ConversationBlock::Review {
                    key,
                    offset: offset(i),
                    event: i,
                });
            }
            continue;
        }
        if matches!(method, "approval" | "forgra/fork" | "forgra/fork-end") {
            blocks.push(ConversationBlock::Message(i));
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
                    *last = ConversationBlock::JoinedAgent(offset(*previous), body.clone());
                }
                if let ConversationBlock::JoinedAgent(_, joined) = last {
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
            on_folded_update(i, calls[index].offset);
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
        self.into_saved_with_pending(live, dropped, saved, offsets, None)
            .0
    }

    pub(in crate::tui) fn into_saved_with_pending(
        self,
        live: &[TranscriptEvent],
        dropped: usize,
        saved: &[TranscriptEvent],
        offsets: &[usize],
        pending: Option<FoldId>,
    ) -> (Self, Option<FoldId>) {
        fn calls<'a>(
            events: &'a [TranscriptEvent],
            offset: impl Fn(usize) -> usize,
            reviews: &mut BTreeMap<&'a str, usize>,
        ) -> Vec<(usize, Call<'a>)> {
            let mut result = Vec::new();
            for block in conversation_blocks(events, &offset) {
                match block {
                    ConversationBlock::Activity(group) => {
                        let first = group[0].offset;
                        result.extend(group.into_iter().map(|call| (first, call)));
                    }
                    ConversationBlock::Review { key, offset, .. } => {
                        reviews.insert(key, offset);
                    }
                    _ => {}
                }
            }
            result
        }
        let marker = usize::from(
            live.first()
                .and_then(semantic_overflow_marker_body)
                .is_some(),
        );
        let mut live_reviews = BTreeMap::new();
        let mut saved_reviews = BTreeMap::new();
        let live = calls(
            live,
            |i| dropped + i.saturating_sub(marker),
            &mut live_reviews,
        );
        let saved = calls(saved, |i| offsets[i], &mut saved_reviews);
        let mut state = self.clone();
        let mut remapped_pending = pending.filter(|id| id.offset() < dropped);
        state.expanded.retain(|id| id.offset() < dropped);
        state.selected = state.selected.filter(|id| id.offset() < dropped);
        state
            .pages
            .retain(|&id, focus| id < dropped || (id == usize::MAX && *focus < dropped));
        let mut remap = |old: FoldId, new: FoldId| {
            if let Some((id, within)) = self.anchor
                && id == old
            {
                state.anchor = Some((new, within));
            }
            if let FoldId::Call(id) = old {
                if self.pages.get(&usize::MAX) == Some(&id) {
                    state.pages.insert(usize::MAX, new.offset());
                }
                if let Some(page) = self.pages.get(&id) {
                    state.pages.insert(new.offset(), *page);
                }
            }
            if pending == Some(old) {
                remapped_pending = Some(new);
            }
            if self.is_expanded(old) {
                state.expanded.insert(new);
            }
            if self.selected == Some(old) {
                state.selected = Some(new);
            }
        };
        for (key, old) in live_reviews {
            if let Some(&new) = saved_reviews.get(key) {
                remap(FoldId::Call(old), FoldId::Call(new));
            }
        }
        for ((group, call), (target_group, target)) in live.iter().rev().zip(saved.iter().rev()) {
            if call.records[0].item_id() != target.records[0].item_id()
                || labels(call.records[0]) != labels(target.records[0])
                || call.command != target.command
            {
                break;
            }
            remap(FoldId::Group(*group), FoldId::Group(*target_group));
            remap(FoldId::Call(call.offset), FoldId::Call(target.offset));
        }
        (state, remapped_pending)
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

// Split only at unquoted shell operators. Keep Windows path separators intact.
fn executable_names(command: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut quote = None;
    let mut word = String::new();
    let mut args = false;
    let mut chars = command.trim().chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' | '`'
                if quote != Some('\'')
                    && chars
                        .peek()
                        .is_some_and(|c| matches!(c, '\'' | '"' | ';' | '&' | '|' | ' ')) =>
            {
                let escaped = chars.next()?;
                if !args {
                    word.push(escaped);
                }
            }
            c if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            '<' if quote.is_none() && chars.peek() == Some(&'<') => return None,
            '>' | '<' if quote.is_none() && args => {
                // A descriptor redirect such as 2>&1 does not start a new command.
                chars.next_if_eq(&'&');
            }
            '&' if quote.is_none()
                && word.is_empty()
                && chars.peek().is_some_and(|c| c.is_whitespace()) => {}
            ';' | '|' | '&' | '\n' if quote.is_none() => {
                if matches!(ch, '|' | '&') {
                    chars.next_if_eq(&ch);
                }
                if word.is_empty() && ch == '\n' {
                    continue;
                }
                // Three visible slots and one sentinel for an omitted chain.
                let name = executable(&word)?;
                if names.len() < 4 {
                    names.push(name);
                }
                word.clear();
                args = false;
            }
            c if quote.is_none() && c.is_whitespace() => args |= !word.is_empty(),
            '#' if quote.is_none() => break,
            _ if !args => word.push(ch),
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    names.push(executable(&word)?);
    Some(names)
}

#[test]
fn recorded_executables_require_unambiguous_names() {
    assert_eq!(
        executable_names(r#"& 'C:\local tools\git.exe' "a; b" | rg 'a || b'; cargo build"#)
            .unwrap(),
        ["git.exe", "rg", "cargo"]
    );
    assert_eq!(
        executable_names("cargo check 2>&1 && git status").unwrap(),
        ["cargo", "git"]
    );
    assert_eq!(
        executable_names("echo '<<PY' && git").unwrap(),
        ["echo", "git"]
    );
    for command in [
        "python <<'PY'\nhello = 1\nPY",
        "for x in a b; do echo $x; done",
        "git && if test -f file; then cargo; fi",
        "",
        "$tool --flag",
        "VAR=value git",
        "git 'unfinished",
        "git &&",
        "tool | | grep",
    ] {
        assert!(executable_names(command).is_none(), "{command}");
    }
}

fn executable(word: &str) -> Option<String> {
    if matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "case"
            | "esac"
            | "in"
            | "select"
            | "function"
    ) {
        return None;
    }
    let name = word.rsplit(['/', '\\']).next()?;
    (!word.contains(['$', '=', '<', '>', '(', ')', '{', '}', '`'])
        && !word.starts_with('-')
        && name.chars().next()?.is_alphanumeric()
        && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct GroupSummary {
    pub(in crate::tui) first: usize,
    pub(in crate::tui) approvals: BTreeMap<usize, std::sync::Arc<TranscriptEvent>>,
    pub(in crate::tui) interrupted: BTreeSet<usize>,
    counts: BTreeMap<&'static str, usize>,
    failures: usize,
    running: usize,
    names: Vec<(&'static str, Option<String>)>,
}

impl GroupSummary {
    fn collect(calls: &[Call]) -> Self {
        let mut result = Self {
            first: calls[0].offset,
            ..Default::default()
        };
        for call in calls {
            *result.counts.entry(call.category).or_default() += 1;
            match call.lifecycle() {
                CommandLifecycle::Failed => result.failures += 1,
                CommandLifecycle::Running => {
                    result.running += 1;
                    if result.names.len() < 3 {
                        result
                            .names
                            .push((call.category, call.recorded_command().map(str::to_owned)));
                    }
                }
                _ => {}
            }
        }
        result
    }
}

#[derive(Debug, Default)]
pub(in crate::tui) struct ActivityIndex {
    pub(in crate::tui) groups: Vec<(GroupSummary, Vec<usize>)>,
    pub(in crate::tui) reviews: Vec<usize>,
    pub(in crate::tui) approvals: BTreeMap<usize, usize>,
    pub(in crate::tui) interrupted: BTreeSet<usize>,
}

pub(in crate::tui) fn workflow_groups(
    events: &[TranscriptEvent],
    offsets: &[usize],
    ended: bool,
) -> ActivityIndex {
    let mut index = ActivityIndex::default();
    let approvals: std::collections::HashMap<_, _> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| labels(e).0.ends_with("requestApproval"))
        .map(|(i, e)| (std::ptr::from_ref(e), i))
        .collect();
    for block in conversation_blocks(events, &|i| offsets[i]) {
        match block {
            ConversationBlock::Review { offset, .. } => index.reviews.push(offset),
            ConversationBlock::Activity(mut calls) => {
                if ended {
                    interrupt_unfinished(&mut calls);
                }
                for call in &calls {
                    if call.status == Some("interrupted") {
                        index.interrupted.insert(call.offset);
                    }
                    if let Some(approval) = call.approval {
                        index
                            .approvals
                            .insert(call.offset, approvals[&std::ptr::from_ref(approval)]);
                    }
                }
                index.groups.push((
                    GroupSummary::collect(&calls),
                    calls.iter().map(|c| c.offset).collect(),
                ));
            }
            _ => {}
        }
    }
    index
}

fn running_names(summary: &GroupSummary, mode: IconMode, budget: usize) -> String {
    let (arrow, more) = if mode == IconMode::Ascii {
        (" -> ", "...")
    } else {
        (" → ", "…")
    };
    let mut spare = 3usize.saturating_sub(summary.running);
    let mut groups = Vec::new();
    let mut expanded = None;
    for (category, command) in &summary.names {
        let names = command
            .as_deref()
            .filter(|_| *category == "command")
            .and_then(|command| executable_names(&normalize_shell_command_display(command)));
        let Some(names) = names else {
            if summary.running > 1 {
                groups.push((*category).to_owned());
            }
            continue;
        };
        let count = names.len().min(1 + spare);
        // With two calls only one chain can use the third slot.
        if summary.running == 2 && count > 1 {
            expanded = Some((groups.len(), format!("{}{more}", names[0])));
        }
        spare -= count - 1;
        let mut group = names[..count].join(arrow);
        if count < names.len() {
            group.push_str(more);
        }
        groups.push(group);
    }
    let mut result = groups.join(", ");
    if let Some((index, compact)) = expanded
        && display_width(&result) > budget
    {
        groups[index] = compact;
        result = groups.join(", ");
    }
    if summary.running > 3 && !result.ends_with(more) {
        result.push_str(more);
    }
    result
}

fn summary_spans(
    stats: &GroupSummary,
    connected: bool,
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
    let failures = stats.failures;
    let total = stats.counts.values().sum::<usize>();
    let spinner = tui_running_status_icon(mode, options.animation_frame);
    let indent = match (connected, mode) {
        (false, _) => "  ",
        (true, IconMode::Ascii) => "\\ ",
        (true, _) => "└ ",
    };
    let active = stats.running != 0;
    let icon = if active { spinner } else { marker(mode, open) };
    let label = match stats.running {
        0 => String::new(),
        1 => {
            let article = if stats.names[0].0 == "edit" {
                "an"
            } else {
                "a"
            };
            format!(" Running {article} {}", stats.names[0].0)
        }
        count => format!(" Running {count} tools"),
    };
    let mut full = Vec::new();
    let mut short = Vec::new();
    for (kind, abbr) in [
        ("command", "cmd"),
        ("edit", "edit"),
        ("read", "read"),
        ("search", "find"),
        (FALLBACK_CATEGORY, FALLBACK_CATEGORY),
    ] {
        let n = stats.counts.get(kind).copied().unwrap_or_default();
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
    let summary = Style::default().fg(palette.activity_summary);
    let highlight = if active {
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        summary
    };
    let mut spans = Vec::new();
    let gap = if active { sep } else { " " };
    let prefix = format!("{indent}{icon}{label}");
    let fixed = display_width(&prefix) + display_width(gap) + suffix_width;
    if let Some(counts) = [full.join(sep), short.join(sep), format!("{} total", total)]
        .into_iter()
        .find(|counts| fixed + display_width(counts) <= width)
    {
        spans.push(Span::styled(indent, summary));
        spans.push(Span::styled(format!("{icon}{label}"), highlight));
        let budget = width.saturating_sub(fixed + display_width(&counts) + display_width(sep));
        if active && budget > if mode == IconMode::Ascii { 3 } else { 1 } {
            let names = running_names(stats, mode, budget);
            if !names.is_empty() {
                let names = if mode == IconMode::Ascii {
                    truncate_display_width_ascii(&names, budget)
                } else {
                    truncate_display_width(&names, budget)
                };
                spans.push(Span::styled(format!("{sep}{names}"), highlight));
            }
        }
        spans.push(Span::styled(format!("{gap}{counts}{failure_sep}"), summary));
    } else {
        let compact_width = display_width(icon) + 1 + total.to_string().len();
        let connector_width = if connected { display_width(indent) } else { 0 };
        if failures > 0 && connector_width + compact_width + suffix_width > width {
            failure_sep = " ";
            failure = format!("!{failures}");
        }
        let needed = compact_width + display_width(failure_sep) + display_width(&failure);
        if needed <= width {
            if connected && needed + connector_width <= width {
                spans.push(Span::styled(indent, summary));
            }
            spans.push(Span::styled(icon, highlight));
            spans.push(Span::styled(format!(" {}{failure_sep}", total), summary));
        } else if active {
            spans.push(Span::styled(icon, highlight));
        } else if failures == 0 {
            spans.push(Span::styled(total.to_string(), summary));
        }
    }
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

#[allow(clippy::too_many_arguments)]
pub(super) fn render_activity<'a>(
    lines: &mut Vec<Line<'static>>,
    headers: &mut Vec<(usize, FoldId)>,
    fold_lines: &mut Vec<(FoldId, std::ops::Range<usize>)>,
    calls: &mut [Call<'a>],
    connected: bool,
    state: &'a TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) -> bool {
    let mode = options.icon_mode;
    let width = options
        .viewport_width
        .or_else(|| options.agent_markdown.and_then(|o| o.max_width))
        .unwrap_or(usize::MAX)
        .max(1);
    let sep = if mode == IconMode::Ascii {
        " | "
    } else {
        " · "
    };
    let local;
    let stats = if let Some(stats) = state.groups.get(&calls[0].offset) {
        for call in calls.iter_mut() {
            if stats.interrupted.contains(&call.offset) {
                call.status = Some("interrupted");
            }
            if let Some(approval) = stats.approvals.get(&call.offset) {
                call.approval = Some(approval);
            }
            if call.category == "command" && call.command.is_none() {
                call.command = call.approval.and_then(command_text);
            }
        }
        stats
    } else {
        local = GroupSummary::collect(calls);
        &local
    };
    let group = FoldId::Group(stats.first);
    let open = state.is_expanded(group)
        || calls
            .iter()
            .any(|call| state.is_expanded(FoldId::Group(call.offset)));
    let spinner = tui_running_status_icon(mode, options.animation_frame);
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
    let group_start = lines.len();
    if stats.first == calls[0].offset {
        header(
            lines,
            group,
            summary_spans(stats, connected, open, width, palette, options),
        );
    }
    if open {
        for call in calls {
            let id = FoldId::Call(call.offset);
            let call_start = lines.len();
            let expanded = state.is_expanded(id);
            let (icon, color) = match call.lifecycle() {
                CommandLifecycle::Running => (spinner, palette.accent),
                CommandLifecycle::Failed => (command_failure_icon(mode), palette.error),
                CommandLifecycle::Successful => (tui_success_status_icon(mode), palette.success),
                CommandLifecycle::Unknown => ("-", palette.muted),
            };
            let mut spans = vec![Span::styled(
                format!("    {} ", marker(mode, expanded)),
                Style::default().fg(color),
            )];
            let icon_style = if call.lifecycle() == CommandLifecycle::Running {
                Style::default().fg(color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(color)
            };
            spans.push(Span::styled(icon, icon_style));
            spans.push(Span::raw(" "));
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
            fold_lines.push((id, call_start..lines.len()));
        }
    }
    fold_lines.push((group, group_start..lines.len()));
    stats.running != 0
}
