use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use unicode_width::UnicodeWidthChar;
use uuid::Uuid;

use crate::acp::chat_host::{OPENCODE_BACKGROUND_INJECTED_NAME, injected_background_body};
use crate::artifacts::{
    TRANSCRIPT_CONTEXT_COMPACTION_METHOD, TRANSCRIPT_CONTEXT_COMPACTION_NAME,
    TRANSCRIPT_HARNESS_ANSWER_METHOD, TRANSCRIPT_HARNESS_ANSWER_NAME, TranscriptEvent,
    TranscriptEventKind,
};
use crate::codex_semantic::assistant_marker;
use crate::command_display::normalize_codex_shell_wrapper_lines;
use crate::tui::codex_session::{
    self, ACP_PLAN_QUESTION, MUSE_STEERED_PROMPT_METHOD, PLAN_STREAM, steering::ACCEPTED_CORRECTION,
};
use crate::tui::config::IconMode;
use crate::tui::image_history;
use crate::tui::interactive::InteractiveHarness;
use crate::tui::interactive_sessions::is_steering_event;
use crate::tui::model_images::Slots;
use crate::tui::normalize_shell_command_display;
use crate::tui::output_buffer::semantic_overflow_marker_body;
use crate::tui::preview_layout::Navigation;
use crate::tui::shared::{
    display_width, tui_command_failure_icon, tui_running_status_icon, tui_success_status_icon,
};
use crate::tui::tasks::WorkflowWindow;
use crate::user_questions::EXCHANGE;

use super::activity::{conversation_blocks, interrupt_unfinished, labels, render_activity};

pub(super) const CODEX_SESSION_PROMPT_METHOD: &str = "forgra/codex-session-prompt";
pub(super) const CODEX_SESSION_PROMPT_NAME: &str = "codex_prompt";
pub(in crate::tui) const CODEX_SESSION_ANSWER_METHOD: &str = "forgra/codex-session-answer";
const CODEX_SESSION_ANSWER_NAME: &str = "codex_answer";

pub(in crate::tui) const DEFERRED_BEFORE: usize = usize::MAX;
pub(in crate::tui) const DEFERRED_AFTER: usize = usize::MAX - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SemanticTone {
    Text,
    Muted,
    Accent,
    Success,
    Warning,
    Error,
    ActivitySummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SemanticBg {
    UserMessage,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct SemanticModifiers {
    pub(super) bold: bool,
    pub(super) dim: bool,
    pub(super) reversed: bool,
}

impl SemanticModifiers {
    pub(super) const fn is_empty(self) -> bool {
        !self.bold && !self.dim && !self.reversed
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct SemanticStyle {
    pub(super) fg: Option<SemanticTone>,
    pub(super) bg: Option<SemanticBg>,
    pub(super) modifiers: SemanticModifiers,
}

impl SemanticStyle {
    pub(super) const fn fg(tone: SemanticTone) -> Self {
        Self {
            fg: Some(tone),
            bg: None,
            modifiers: SemanticModifiers {
                bold: false,
                dim: false,
                reversed: false,
            },
        }
    }

    pub(super) const fn bg(bg: SemanticBg) -> Self {
        Self {
            fg: None,
            bg: Some(bg),
            modifiers: SemanticModifiers {
                bold: false,
                dim: false,
                reversed: false,
            },
        }
    }

    pub(super) const fn with_bg(mut self, bg: SemanticBg) -> Self {
        self.bg = Some(bg);
        self
    }

    pub(super) const fn bold(mut self) -> Self {
        self.modifiers.bold = true;
        self
    }

    pub(super) const fn dim(mut self) -> Self {
        self.modifiers.dim = true;
        self
    }

    pub(super) const fn reversed(mut self) -> Self {
        self.modifiers.reversed = true;
        self
    }

    pub(super) const fn is_default(self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.modifiers.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SemanticSpan {
    pub(super) content: String,
    pub(super) style: SemanticStyle,
}

impl SemanticSpan {
    pub(super) fn raw(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            style: SemanticStyle::default(),
        }
    }

    pub(super) fn styled(content: impl Into<String>, style: SemanticStyle) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SemanticLine {
    pub(super) spans: Vec<SemanticSpan>,
    pub(super) style: SemanticStyle,
}

impl SemanticLine {
    pub(super) fn raw(content: impl Into<String>) -> Self {
        let content = content.into();
        let spans = if content.is_empty() {
            Vec::new()
        } else {
            vec![SemanticSpan::raw(content)]
        };
        Self {
            spans,
            style: SemanticStyle::default(),
        }
    }

    pub(super) fn styled(content: impl Into<String>, style: SemanticStyle) -> Self {
        Self::raw(content).with_style(style)
    }

    pub(super) fn from_span(span: SemanticSpan) -> Self {
        Self {
            spans: vec![span],
            style: SemanticStyle::default(),
        }
    }

    pub(super) fn from_spans(spans: Vec<SemanticSpan>) -> Self {
        Self {
            spans,
            style: SemanticStyle::default(),
        }
    }

    pub(super) fn with_style(mut self, style: SemanticStyle) -> Self {
        self.style = style;
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.spans.iter().all(|span| span.content.trim().is_empty())
    }

    pub(super) fn plain_text(&self) -> String {
        self.spans
            .iter()
            .map(|span| span.content.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SemanticText {
    pub(super) lines: Vec<SemanticLine>,
}

impl SemanticText {
    pub(super) fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(SemanticLine::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(super) fn truncate_semantic_spans_to_width(
    spans: Vec<SemanticSpan>,
    width: usize,
) -> Vec<SemanticSpan> {
    let mut remaining = width;
    let mut truncated = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let span_width = display_width(&span.content);
        if span_width <= remaining {
            remaining -= span_width;
            truncated.push(span);
        } else {
            let mut content = String::new();
            let mut used = 0;
            for ch in span.content.chars() {
                let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
                if used + char_width > remaining {
                    break;
                }
                content.push(ch);
                used += char_width;
            }
            truncated.push(SemanticSpan::styled(content, span.style));
            break;
        }
    }
    truncated
}

fn wrap_word_chunks(word: &str, max_width: usize) -> Vec<String> {
    let limit = max_width.max(1);
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_width: usize = 0;
    for ch in word.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if !current.is_empty() && current_width.saturating_add(ch_width) > limit {
            chunks.push(std::mem::take(&mut current));
            current_width = 0;
        }
        current.push(ch);
        current_width = current_width.saturating_add(ch_width);
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandLifecycle {
    Unknown,
    Running,
    Successful,
    Failed,
}

pub(super) fn command_lifecycle(status: Option<&str>) -> CommandLifecycle {
    let status = status.map(str::trim).filter(|status| !status.is_empty());
    let Some(status) = status else {
        return CommandLifecycle::Running;
    };
    let normalized = status.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "started" | "running" | "pending" | "in_progress" | "inprogress"
    ) {
        return CommandLifecycle::Running;
    }
    if matches!(normalized.as_str(), "completed" | "success" | "succeeded")
        || parse_command_exit_code(&normalized) == Some(0)
    {
        return CommandLifecycle::Successful;
    }
    if parse_command_exit_code(&normalized).is_some()
        || matches!(
            normalized.as_str(),
            "failure"
                | "failed"
                | "error"
                | "cancelled"
                | "canceled"
                | "interrupted"
                | "rejected"
                | "denied"
                | "timed_out"
                | "timeout"
                | "declined"
        )
    {
        CommandLifecycle::Failed
    } else {
        CommandLifecycle::Unknown
    }
}

fn parse_command_exit_code(status: &str) -> Option<i64> {
    status
        .strip_prefix("exit ")
        .and_then(|code| code.trim().parse().ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum StatusMarker {
    Running { frame: usize },
    Successful,
    Failed,
    Unknown,
}

impl StatusMarker {
    pub(super) fn from_lifecycle(lifecycle: CommandLifecycle, frame: usize) -> Self {
        match lifecycle {
            CommandLifecycle::Running => Self::Running { frame },
            CommandLifecycle::Successful => Self::Successful,
            CommandLifecycle::Failed => Self::Failed,
            CommandLifecycle::Unknown => Self::Unknown,
        }
    }

    pub(super) fn glyph(self, mode: IconMode) -> &'static str {
        match self {
            Self::Running { frame } => tui_running_status_icon(mode, frame),
            Self::Successful => tui_success_status_icon(mode),
            Self::Failed => tui_command_failure_icon(mode),
            Self::Unknown => "-",
        }
    }

    pub(super) fn tone(self) -> SemanticTone {
        match self {
            Self::Running { .. } => SemanticTone::Accent,
            Self::Successful => SemanticTone::Success,
            Self::Failed => SemanticTone::Error,
            Self::Unknown => SemanticTone::Muted,
        }
    }

    pub(super) fn style(self) -> SemanticStyle {
        let base = SemanticStyle::fg(self.tone());
        match self {
            Self::Running { .. } => base.bold(),
            Self::Successful | Self::Failed | Self::Unknown => base,
        }
    }
}

// All frames have equal width. Match only a running status icon prefix so callers
// update status indicators without touching command text or tool output.
pub(super) fn running_status_icon_replacement(
    text: &str,
    mode: IconMode,
    frame: usize,
) -> Option<(usize, &'static str)> {
    let target = tui_running_status_icon(mode, frame);
    if text.starts_with(target) {
        return None;
    }
    (0..4)
        .map(|f| tui_running_status_icon(mode, f))
        .find(|matched| text.starts_with(matched))
        .map(|matched| (matched.len(), target))
}

pub(super) fn hash_output_spans<'a>(
    hash: &mut DefaultHasher,
    spans: impl ExactSizeIterator<Item = (&'a str, bool)>,
) {
    spans.len().hash(hash);
    for (text, bold) in spans {
        // Animated spinner frames alone are not new content.
        if bold && matches!(text, "◐" | "◓" | "◑" | "◒" | "-" | "\\" | "|" | "/") {
            continue;
        }
        text.split_once(" Running ")
            .map_or(text, |(_, tail)| tail)
            .hash(hash);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserMarkerTone {
    Prompt,
    SteerAccepted,
    SteerMuted,
    SteerWarning,
    SteerError,
}

impl UserMarkerTone {
    fn tone(self) -> SemanticTone {
        match self {
            Self::Prompt | Self::SteerAccepted => SemanticTone::Accent,
            Self::SteerMuted => SemanticTone::Muted,
            Self::SteerWarning => SemanticTone::Warning,
            Self::SteerError => SemanticTone::Error,
        }
    }
}

struct UserMarker<'a> {
    marker: &'static str,
    status_prefix: Option<&'a str>,
    body: &'a str,
    tone: UserMarkerTone,
}

const STEER_STATUSES: [(&str, UserMarkerTone); 4] = [
    ("Steering", UserMarkerTone::SteerMuted),
    ("Queued", UserMarkerTone::SteerMuted),
    ("Unconfirmed", UserMarkerTone::SteerWarning),
    ("Not sent", UserMarkerTone::SteerError),
];

fn steer_status_prefix(body: &str) -> Option<(&str, &str, UserMarkerTone)> {
    let first_line = body.split('\n').next().unwrap_or(body);
    for (status, tone) in STEER_STATUSES {
        let Some(rest) = first_line.strip_prefix(status) else {
            continue;
        };
        if rest.starts_with(" - ") {
            let end = status.len() + " - ".len();
            return Some((&body[..end], &body[end..], tone));
        }
        if let Some(rest) = rest.strip_prefix(" [")
            && let Some((count, _)) = rest.split_once(" image(s)] - ")
            && !count.is_empty()
            && count.bytes().all(|byte| byte.is_ascii_digit())
        {
            let end = status.len() + " [".len() + count.len() + " image(s)] - ".len();
            return Some((&body[..end], &body[end..], tone));
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::tui) enum FoldId {
    Group(usize),
    Call(usize),
}

impl FoldId {
    pub(in crate::tui) fn offset(self) -> usize {
        match self {
            Self::Group(i) | Self::Call(i) => i,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct WorkflowRows {
    pub(in crate::tui) images: Slots,
    pub(in crate::tui) blocks: Vec<(usize, FoldId)>,
    // Character position at each soft wrap, including one separator per source line.
    pub(in crate::tui) offsets: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(in crate::tui) struct DetailPages<'a> {
    pub(in crate::tui) headers: &'a [(usize, FoldId)],
    pub(in crate::tui) calls: &'a [Range<usize>],
    pub(in crate::tui) counts: &'a BTreeMap<usize, usize>,
    pub(in crate::tui) height: usize,
}

struct DetailEdge {
    top: usize,
    id: usize,
    page: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct TranscriptFoldState {
    pub(super) expanded: BTreeSet<FoldId>,
    pub(in crate::tui) workflow: bool,
    pub(in crate::tui) groups: BTreeMap<usize, GroupSummary>,
    pub(in crate::tui) movement: Navigation,
    pub(in crate::tui) anchor: Option<(FoldId, usize)>,
    // Image rows share the preceding text offset. Keep a separate displacement
    // so restoring a paused viewport doesn't jump to the last row of a preview.
    anchor_image_row: usize,
    // Source position at the opposite edge of the viewport during a shift.
    pub(in crate::tui) overlap: Option<usize>,
    pub(in crate::tui) seen_size: Option<u64>,
    seen_extent: Option<(usize, usize)>,
    remote_output: Option<usize>,
    pub(in crate::tui) header_jump: Option<FoldId>,
    pub(in crate::tui) section: Option<usize>,
    pub(in crate::tui) page_jump: Option<(usize, bool)>,
    pub(in crate::tui) pages: BTreeMap<usize, usize>,
    pub(in crate::tui) selected: Option<FoldId>,
    pub(in crate::tui) turn_ended: bool,
    paused_version: Option<u64>,
    below_signature: Option<u64>,
    below_rows: usize,
    unseen: bool,
    pub(in crate::tui) paused_top: Option<usize>,
}

pub(in crate::tui) fn visible_call_headers(
    headers: &[(usize, FoldId)],
    calls: &[Range<usize>],
    top: usize,
) -> Vec<(usize, FoldId)> {
    let mut rows = headers.to_vec();
    if let Some(range) = calls.iter().find(|range| range.contains(&top))
        && let Some(header) = rows.iter_mut().find(|h| h.0 == range.start)
    {
        header.0 = top;
    }
    rows
}

impl TranscriptFoldState {
    pub(in crate::tui) fn at_tail(&self, counts: &BTreeMap<usize, usize>) -> bool {
        self.section
            .is_none_or(|s| s + 1 >= counts.get(&usize::MAX).copied().unwrap_or(1))
    }

    pub(in crate::tui) fn pin_section(&mut self, counts: &BTreeMap<usize, usize>) {
        if self.workflow {
            return;
        }
        self.section
            .get_or_insert(counts.get(&usize::MAX).copied().unwrap_or(1) - 1);
    }

    pub(in crate::tui) fn change_page(
        &mut self,
        headers: &[(usize, FoldId)],
        calls: &[Range<usize>],
        counts: &BTreeMap<usize, usize>,
        rows: usize,
        viewport: Range<usize>,
        delta: isize,
    ) -> bool {
        if delta < 0 {
            self.pin_section(counts);
        }
        if counts.is_empty() || delta == isize::MIN || delta == 0 {
            return false;
        }
        let top = viewport.start;
        let height = viewport.len();
        let details = DetailPages {
            headers,
            calls,
            counts,
            height,
        };
        if let Some(edge) = self.detail_edge(details, top, delta > 0)
            && edge.top == top
        {
            self.open_detail(edge, delta > 0);
            return true;
        }
        // No record can begin at usize::MAX. Reserve it for history sections.
        let Some(&count) = counts.get(&usize::MAX) else {
            return false;
        };
        let current = self.section.unwrap_or(count - 1);
        let next = if delta < 0 && top == 0 && current > 0 {
            current - 1
        } else if delta > 0 && top.saturating_add(height) >= rows && current + 1 < count {
            current + 1
        } else {
            return false;
        };
        self.section = Some(next);
        self.page_jump = Some((usize::MAX, delta > 0));
        true
    }

    // First viewport position where the next detail page can be opened.
    // Deferred calls load as their headers enter the viewport.
    fn detail_edge(
        &self,
        details: DetailPages<'_>,
        top: usize,
        forward: bool,
    ) -> Option<DetailEdge> {
        let bottom = top.saturating_add(details.height);
        let edge = |range: &Range<usize>| {
            if (forward && top >= range.end) || (!forward && bottom <= range.start) {
                return None;
            }
            let FoldId::Call(id) = details.headers.iter().find(|h| h.0 == range.start)?.1 else {
                return None;
            };
            let count = *details.counts.get(&id)?;
            let current = self.pages.get(&id).copied().unwrap_or_default();
            let (row, page) = match count {
                DEFERRED_AFTER if forward => (range.start, None),
                DEFERRED_BEFORE if !forward => (range.end, None),
                DEFERRED_AFTER | DEFERRED_BEFORE => return None,
                _ if forward && current + 1 < count => (range.end, Some(current + 1)),
                _ if !forward && current > 0 => (range.start, Some(current - 1)),
                _ => return None,
            };
            Some(DetailEdge {
                top: if forward {
                    row.saturating_sub(details.height).max(top)
                } else {
                    row.min(top)
                },
                id,
                page,
            })
        };
        if forward {
            details.calls.iter().find_map(edge)
        } else {
            details.calls.iter().rev().find_map(edge)
        }
    }

    fn open_detail(&mut self, edge: DetailEdge, forward: bool) {
        self.pages.insert(usize::MAX, edge.id);
        if let Some(page) = edge.page {
            self.pages.insert(edge.id, page);
        }
        self.page_jump = Some((edge.id, forward));
    }

    pub(in crate::tui) fn page_top(
        &mut self,
        headers: &[(usize, FoldId)],
        calls: &[Range<usize>],
        height: usize,
    ) -> Option<usize> {
        let (id, forward) = self.page_jump.take()?;
        if id == usize::MAX {
            return Some(if forward { 0 } else { usize::MAX - 1 });
        }
        let row = headers.iter().find(|h| h.1 == FoldId::Call(id))?.0;
        let range = calls.iter().find(|r| r.start == row)?;
        Some(if forward {
            row
        } else {
            range.end.saturating_sub(height).max(row)
        })
    }

    pub(in crate::tui) fn workflow_edge(&mut self, end: bool) {
        self.anchor = None;
        self.overlap = None;
        self.header_jump = None;
        self.section = (!end).then_some(0);
        self.page_jump = None;
        self.movement.edge(end);
        self.remote_output = None;
        self.below_signature = None;
    }

    // The same offset may identify both a group and its first call. Keep
    // the discriminator as well as the wrapped displacement within the block.
    pub(in crate::tui) fn remember_row(&mut self, positions: &WorkflowRows, top: usize) {
        self.anchor_image_row = 0;
        self.anchor = positions
            .blocks
            .iter()
            .rev()
            .find(|p| p.0 <= top)
            .map(|&(row, id)| {
                let within = positions.offsets.get(top).map_or(top - row, |offset| {
                    let before = positions.offsets[row..top].partition_point(|n| n < offset);
                    self.anchor_image_row = top - row - before;
                    offset - positions.offsets[row]
                });
                (id, within)
            });
    }

    pub(in crate::tui) fn position_workflow(
        &mut self,
        window: &WorkflowWindow,
        positions: &WorkflowRows,
        details: DetailPages<'_>,
        current: Option<usize>,
        max: usize,
        loading: bool,
    ) -> Option<usize> {
        self.workflow = true;
        if loading {
            return current;
        }
        if self.seen_extent.is_some_and(|(first, last)| {
            first != window.extent.0
                || (last != window.extent.1 && self.seen_size == Some(window.size))
        }) {
            self.below_signature = None;
        }
        if current.is_none() || self.seen_size.is_some_and(|n| n > window.size) {
            self.remote_output = None;
        } else if self.seen_size.is_some_and(|n| n < window.size) {
            self.remote_output = self.remote_output.max(window.remote_change);
        }
        self.seen_size = Some(window.size);
        self.seen_extent = Some(window.extent);
        // Keep painting the previous position until the destination is resident.
        let current = match self.movement.take_destination() {
            Some(usize::MAX) => None,
            Some(row) => Some(row),
            None => current,
        };
        let restored = self.anchor.and_then(|(id, within)| {
            let Some(index) = positions.blocks.iter().position(|p| p.1 == id) else {
                let &(row, _) = positions
                    .blocks
                    .iter()
                    .min_by_key(|p| p.1.offset().abs_diff(id.offset()))?;
                self.remember_row(positions, row);
                return Some(row);
            };
            let start = positions.blocks[index].0;
            let end = positions
                .blocks
                .get(index + 1)
                .map_or(positions.offsets.len(), |p| p.0);
            if start >= end {
                return Some(start);
            }
            let target = positions.offsets[start] + within;
            let offsets = &positions.offsets[start..end];
            let last = offsets
                .partition_point(|&offset| offset <= target)
                .saturating_sub(1);
            let first = offsets[..last].partition_point(|&offset| offset < offsets[last]);
            Some(start + (first + self.anchor_image_row).min(last))
        });
        let jump = self
            .header_jump
            .take()
            .and_then(|id| positions.blocks.iter().find(|p| p.1 == id).map(|p| p.0));
        let requested = jump.unwrap_or_else(|| current.map_or(max, |row| restored.unwrap_or(row)));
        let top = requested.min(max);
        let visible_end = |row: usize| {
            positions
                .blocks
                .iter()
                .rev()
                .find(|p| p.0 < row.saturating_add(details.height))
                .map(|p| p.1.offset())
        };
        // A tall or sparse window can run out of rows even before a scroll.
        // Retain the opposite edge and the entire pending delta while filling.
        let short = positions.offsets.len() < details.height;
        if !window.explicit && (short || requested > max) {
            let extend =
                if current.or(jump).is_some() && !window.after_part && window.next.is_some() {
                    window.next.map(|next| (next, window.extent.0))
                } else if short && !window.before_part {
                    window.previous.map(|prev| (prev, window.extent.1))
                } else {
                    None
                };
            if let Some((section, keep)) = extend {
                self.section = Some(section);
                self.overlap = Some(keep);
                if jump.is_some() || (current.is_some() && self.anchor.is_none()) {
                    // A backward page jump requests the end with a sentinel.
                    // Only a real source row can survive the next prepend.
                    self.remember_row(
                        positions,
                        requested.min(positions.offsets.len().saturating_sub(1)),
                    );
                }
                return current.or(jump).map(|_| top);
            }
        }
        let delta = std::mem::take(&mut self.movement.delta);
        let target = top.saturating_add_signed(delta).min(max);
        let forward = delta > 0;
        if delta != 0
            && !details.counts.is_empty()
            && let Some(edge) = self.detail_edge(details, top, forward)
            && top.abs_diff(edge.top) <= top.abs_diff(target)
        {
            if edge.top == top {
                self.open_detail(edge, forward);
                return Some(top);
            }
            self.remember_row(positions, edge.top);
            return Some(edge.top);
        }
        if self.remote_output.is_some() && visible_end(target) >= self.remote_output {
            self.remote_output = None;
        }
        let (neighbor, part) = if forward {
            (window.next, window.after_part)
        } else {
            (window.previous, window.before_part)
        };
        let moved = target as isize - top as isize;
        if moved != delta
            && let Some(next) = neighbor
        {
            if window.explicit || part {
                if moved == 0 {
                    self.page_jump = Some((usize::MAX, forward));
                    self.section = Some(next);
                    self.overlap = None;
                    self.anchor = None;
                    return Some(top);
                }
            } else {
                self.section = Some(next);
                self.movement.delta = delta - moved;
                if current.is_none() && moved == 0 && !forward {
                    self.overlap = Some(window.extent.1);
                    return None;
                }
                self.remember_row(positions, target);
                self.overlap = Some(if forward {
                    self.anchor.map_or(window.extent.0, |(id, _)| id.offset())
                } else {
                    visible_end(target).unwrap_or(window.extent.1)
                });
                return Some(target);
            }
        }
        if (forward && target == max && window.next.is_none())
            || (current.is_none() && moved == 0 && jump.is_none())
        {
            self.anchor = None;
            self.remote_output = None;
            if current.is_some() {
                self.section = None;
                self.overlap = None;
            }
            return None;
        }
        if jump.is_some() || restored.is_none() || delta != 0 {
            self.remember_row(positions, target);
        }
        Some(target)
    }

    pub(in crate::tui) fn toggle(&mut self, event_index: FoldId) {
        self.below_signature = None;
        self.overlap = None;
        self.page_jump = None;
        self.selected = Some(event_index);
        if self.workflow && matches!(event_index, FoldId::Group(_)) && self.anchor.is_some() {
            // Repacking after a group toggle can change every subsequent section.
            self.section = None;
        }
        if let FoldId::Call(id) = event_index {
            self.pages.insert(usize::MAX, id);
            self.pages.remove(&id);
        }
        if !self.expanded.remove(&event_index) {
            self.expanded.insert(event_index);
        }
    }

    pub(in crate::tui) fn is_expanded(&self, event_index: FoldId) -> bool {
        self.expanded.contains(&event_index)
    }

    pub(in crate::tui) fn retain_from(&mut self, start: usize, previous: &[(usize, FoldId)]) {
        self.retain_from_with_pending(start, previous, None);
    }

    pub(in crate::tui) fn retain_from_with_pending(
        &mut self,
        start: usize,
        previous: &[(usize, FoldId)],
        pending: Option<FoldId>,
    ) -> Option<FoldId> {
        // If the old group header left the buffer, its first surviving
        // child now owns the group. The call itself keeps its identity.
        if start == 0 {
            return pending;
        }
        let surviving_group = previous
            .iter()
            .find(|(_, id)| id.offset() >= start)
            .and_then(|(_, id)| match id {
                FoldId::Call(offset) => Some(FoldId::Group(*offset)),
                _ => None,
            });
        if let Some(group) = surviving_group {
            self.expanded.insert(group);
        }
        self.expanded.retain(|id| id.offset() >= start);
        self.selected = self.selected.filter(|id| id.offset() >= start);
        pending.and_then(|id| {
            if id.offset() >= start {
                Some(id)
            } else {
                match id {
                    FoldId::Group(_) => surviving_group,
                    FoldId::Call(_) => None,
                }
            }
        })
    }

    pub(in crate::tui) fn navigate(
        &mut self,
        rows: &[(usize, FoldId)],
        top: usize,
        height: usize,
        direction: i8,
    ) -> Option<(usize, FoldId)> {
        let end = top + height.max(1);
        let selected = rows
            .iter()
            .position(|&(row, id)| Some(id) == self.selected && (top..end).contains(&row));
        let target = if let Some(index) = selected {
            match direction {
                1 => rows
                    .iter()
                    .skip(index + 1)
                    .find(|(_, id)| Some(*id) != self.selected),
                -1 => rows[..index]
                    .iter()
                    .rev()
                    .find(|(_, id)| Some(*id) != self.selected),
                _ => rows.get(index),
            }
        } else if direction < 0 {
            rows.iter().rev().find(|(row, _)| *row < end)
        } else {
            rows.iter()
                .find(|(row, _)| *row >= top && (direction != 0 || *row < end))
        }?;
        self.selected = Some(target.1);
        Some((
            top.min(target.0)
                .max((target.0 + 1).saturating_sub(height.max(1))),
            target.1,
        ))
    }

    pub(in crate::tui) fn cached_new_output(
        &mut self,
        version: u64,
        paused: bool,
        below: &[u64],
    ) -> bool {
        self.check_new_output(version, paused, below.len(), || {
            below.first().copied().unwrap_or_default()
        })
    }

    pub(super) fn check_new_output(
        &mut self,
        version: u64,
        paused: bool,
        rows: usize,
        signature: impl FnOnce() -> u64,
    ) -> bool {
        if !paused {
            self.remote_output = None;
            self.paused_version = None;
            self.paused_top = None;
            self.below_signature = None;
            self.unseen = false;
            return false;
        }
        if self.paused_version == Some(version)
            && self.below_signature.is_some()
            && self.below_rows == rows
        {
            return self.unseen || self.remote_output.is_some();
        }
        self.below_rows = rows;
        let signature = signature();
        if self.below_rows == 0 {
            self.unseen = false;
        } else if self.paused_version.is_some_and(|v| v != version)
            && self
                .below_signature
                .is_some_and(|previous| previous != signature)
        {
            self.unseen = true;
        }
        self.paused_version = Some(version);
        self.below_signature = Some(signature);
        self.unseen || self.remote_output.is_some()
    }

    pub(in crate::tui) fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.turn_ended.hash(&mut hasher);
        self.selected.hash(&mut hasher);
        self.expanded.hash(&mut hasher);
        self.workflow.hash(&mut hasher);
        self.section.hash(&mut hasher);
        self.overlap.hash(&mut hasher);
        self.pages.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct GroupSummary {
    pub(in crate::tui) first: usize,
    pub(in crate::tui) approvals: BTreeMap<usize, Arc<TranscriptEvent>>,
    pub(in crate::tui) interrupted: BTreeSet<usize>,
    pub(super) counts: BTreeMap<&'static str, usize>,
    pub(super) failures: usize,
    pub(super) running: usize,
    pub(super) names: Vec<(&'static str, Option<String>)>,
}

#[derive(Debug, Default)]
pub(in crate::tui) struct ActivityIndex {
    pub(in crate::tui) groups: Vec<(GroupSummary, Vec<usize>)>,
    pub(in crate::tui) reviews: Vec<usize>,
    pub(in crate::tui) approvals: BTreeMap<usize, usize>,
    pub(in crate::tui) interrupted: BTreeSet<usize>,
}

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
    pub(super) offset: usize,
    pub(super) records: Vec<&'a TranscriptEvent>,
    pub(super) category: &'static str,
    pub(super) command: Option<String>,
    pub(super) status: Option<&'a str>,
    pub(super) approval: Option<&'a TranscriptEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ActivityRenderOptions {
    pub(super) width: usize,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: usize,
}

pub(in crate::tui) fn is_fork_boundary(event: &TranscriptEvent, boundary: &str) -> bool {
    matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == boundary)
}

pub(in crate::tui) fn native_prompt_text(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method: Some(method),
            body,
            ..
        } if method == CODEX_SESSION_PROMPT_METHOD => Some(body),
        _ => None,
    }
}

pub(in crate::tui) fn codex_session_prompt_marker_event(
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

pub(in crate::tui) fn codex_session_answer_marker_event(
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
    if body.trim().is_empty() {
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

pub(in crate::tui) fn resolved_questions(events: &[TranscriptEvent]) -> HashSet<&String> {
    events
        .iter()
        .filter_map(|event| match event {
            TranscriptEvent::ToolCall {
                method,
                item_id: Some(id),
                status: Some(state),
                ..
            } if method == EXCHANGE
                && matches!(state.as_str(), "answered" | "unanswered" | "resolved") =>
            {
                Some(id)
            }
            _ => None,
        })
        .collect()
}

// Resolve the latest status at the initial offset, before pagination or export.
// An absent entry uses the original event. None hides a later receipt.
pub(in crate::tui) fn steering_revisions(
    events: &[TranscriptEvent],
) -> BTreeMap<usize, Option<usize>> {
    let mut first = BTreeMap::new();
    let mut revisions = BTreeMap::new();
    for (i, event) in events.iter().enumerate() {
        if is_steering_event(event)
            && let Some(id) = event.item_id()
        {
            let start = *first.entry(id).or_insert(i);
            if start != i {
                revisions.insert(start, Some(i));
                revisions.insert(i, None);
            }
        }
    }
    revisions
}

fn opencode_injected_background_body(event: &TranscriptEvent) -> Option<&str> {
    let TranscriptEvent::ToolOutput {
        method: Some(method),
        name,
        body,
        item_id,
        ..
    } = event
    else {
        return None;
    };
    if method != "opencode/background" {
        return None;
    }
    match name.as_deref() {
        Some(OPENCODE_BACKGROUND_INJECTED_NAME) => Some(body),
        Some("Background") => {
            if let Some(rest) = body.strip_prefix("You (injected): ") {
                Some(injected_background_body(rest))
            } else if body.is_empty()
                && item_id
                    .as_deref()
                    .is_some_and(|id| id.contains(":injected:"))
            {
                // TranscriptIndex classifies saved records from metadata before loading bodies.
                Some(body)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(in crate::tui) fn is_opencode_injected_background_event(event: &TranscriptEvent) -> bool {
    opencode_injected_background_body(event).is_some()
}

fn muse_steered_prompt_body(event: &TranscriptEvent) -> Option<&str> {
    let TranscriptEvent::ToolOutput {
        method: Some(method),
        body,
        ..
    } = event
    else {
        return None;
    };
    (method == MUSE_STEERED_PROMPT_METHOD).then(|| {
        body.strip_prefix("**Steered into a Muse background turn**\n\n")
            .unwrap_or(body)
    })
}

pub(in crate::tui) fn is_muse_steered_prompt_event(event: &TranscriptEvent) -> bool {
    muse_steered_prompt_body(event).is_some()
}

fn codex_session_user_marker(event: &TranscriptEvent, mode: IconMode) -> Option<UserMarker<'_>> {
    let TranscriptEvent::ToolOutput {
        method, name, body, ..
    } = event
    else {
        return None;
    };
    let method = method.as_deref()?;
    let name = name.as_deref();
    let steer_marker = match mode {
        IconMode::Ascii => "-> ",
        IconMode::Unicode | IconMode::Nerd => "↪ ",
    };
    if method == "forgra/steer" {
        if name == Some(ACCEPTED_CORRECTION) {
            return Some(UserMarker {
                marker: steer_marker,
                status_prefix: None,
                body,
                tone: UserMarkerTone::SteerAccepted,
            });
        }
        if let Some((status_prefix, rest, tone)) = steer_status_prefix(body) {
            return Some(UserMarker {
                marker: steer_marker,
                status_prefix: Some(status_prefix),
                body: rest,
                tone,
            });
        }
        let tone = name
            .and_then(|name| {
                STEER_STATUSES
                    .iter()
                    .find_map(|&(status, tone)| (status == name).then_some(tone))
            })
            .unwrap_or(UserMarkerTone::SteerAccepted);
        return Some(UserMarker {
            marker: steer_marker,
            status_prefix: None,
            body,
            tone,
        });
    }
    if let Some(body) = opencode_injected_background_body(event) {
        return Some(UserMarker {
            marker: steer_marker,
            status_prefix: None,
            body,
            tone: UserMarkerTone::SteerAccepted,
        });
    }
    if let Some(body) = muse_steered_prompt_body(event) {
        return Some(UserMarker {
            marker: steer_marker,
            status_prefix: None,
            body,
            tone: UserMarkerTone::SteerAccepted,
        });
    }
    if (method == CODEX_SESSION_PROMPT_METHOD && name == Some(CODEX_SESSION_PROMPT_NAME))
        || (method == CODEX_SESSION_ANSWER_METHOD && name == Some(CODEX_SESSION_ANSWER_NAME))
    {
        return Some(UserMarker {
            marker: "> ",
            status_prefix: None,
            body,
            tone: UserMarkerTone::Prompt,
        });
    }
    None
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

pub(in crate::tui) fn context_compaction_notice_body(event: &TranscriptEvent) -> Option<&str> {
    match event {
        TranscriptEvent::ToolOutput {
            method, name, body, ..
        } if method.as_deref() == Some(TRANSCRIPT_CONTEXT_COMPACTION_METHOD)
            && name.as_deref() == Some(TRANSCRIPT_CONTEXT_COMPACTION_NAME) =>
        {
            Some(body)
        }
        _ => None,
    }
}

pub(super) fn command_text(event: &TranscriptEvent) -> Option<String> {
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

pub(super) fn is_command_transcript_event(event: &TranscriptEvent) -> bool {
    event.command().is_some() || is_command_method_or_name(event)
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
                method.contains("commandExecution") || method.contains("command/exec")
            }) || matches!(name.as_deref(), Some("command" | "command_approval"))
        }
        TranscriptEvent::Agent { .. } => false,
    }
}

pub(super) fn push_semantic_indented_body_lines(
    lines: &mut Vec<SemanticLine>,
    body: &str,
    style: SemanticStyle,
) {
    let body = normalize_codex_shell_wrapper_lines(body);
    for line in body.lines() {
        lines.push(SemanticLine::from_spans(vec![
            SemanticSpan::styled("   ", style),
            SemanticSpan::styled(line.to_owned(), style),
        ]));
    }
    if body.ends_with('\n') {
        lines.push(SemanticLine::from_span(SemanticSpan::styled("   ", style)));
    }
}

pub(super) fn semantic_command_header_spans(command: &str) -> Vec<SemanticSpan> {
    let mut spans = vec![
        SemanticSpan::styled("$", SemanticStyle::fg(SemanticTone::Muted)),
        SemanticSpan::styled(" ", SemanticStyle::fg(SemanticTone::Text)),
    ];
    let executable_style = SemanticStyle::fg(SemanticTone::Accent).bold();
    let parameter_style = SemanticStyle::fg(SemanticTone::Warning);
    let normal_style = SemanticStyle::fg(SemanticTone::Text);
    let mut saw_executable = false;
    for segment in command_segments(command) {
        if segment.chars().all(char::is_whitespace) {
            spans.push(SemanticSpan::styled(segment, normal_style));
        } else if !saw_executable {
            spans.push(SemanticSpan::styled(segment, executable_style));
            saw_executable = true;
        } else if is_command_option_token(&segment) {
            spans.push(SemanticSpan::styled(segment, parameter_style));
        } else {
            spans.push(SemanticSpan::styled(segment, normal_style));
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

pub(super) fn push_semantic_json_params(lines: &mut Vec<SemanticLine>, params: &serde_json::Value) {
    lines.push(SemanticLine::from_span(SemanticSpan::styled(
        "params:",
        SemanticStyle::fg(SemanticTone::Muted).bold(),
    )));
    let pretty = serde_json::to_string_pretty(params).unwrap_or_else(|_| params.to_string());
    for line in pretty.lines() {
        lines.push(semantic_json_syntax_line(line));
    }
}

fn semantic_json_syntax_line(line: &str) -> SemanticLine {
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
            let tone = if after.starts_with(':') {
                SemanticTone::Accent
            } else {
                SemanticTone::Success
            };
            spans.push(SemanticSpan::styled(
                token.to_owned(),
                SemanticStyle::fg(tone),
            ));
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
            spans.push(SemanticSpan::styled(
                line[start..end].to_owned(),
                SemanticStyle::fg(SemanticTone::Warning),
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
            spans.push(SemanticSpan::styled(
                line[start..end].to_owned(),
                SemanticStyle::fg(SemanticTone::Muted),
            ));
        }
    }
    SemanticLine::from_spans(spans)
}

fn push_semantic_tool_header<B: TranscriptRenderBackend>(backend: &mut B, event: &TranscriptEvent) {
    let marker = "- ";
    let style = match event.kind() {
        TranscriptEventKind::ToolCall => SemanticStyle::fg(SemanticTone::Accent).bold(),
        TranscriptEventKind::ToolOutput => SemanticStyle::fg(SemanticTone::Warning).bold(),
        TranscriptEventKind::Agent => SemanticStyle::fg(SemanticTone::Text),
    };
    let mut spans = vec![
        SemanticSpan::styled(marker, style),
        SemanticSpan::styled(tool_summary(event), style),
    ];
    let summary = tool_header_summary(event);
    if !summary.is_empty() {
        spans.push(SemanticSpan::styled(
            format!("  {}", summary.join(", ")),
            SemanticStyle::fg(SemanticTone::Muted),
        ));
    }
    backend.push_line(SemanticLine::from_spans(spans));
    if let Some(command) = event.command() {
        push_semantic_body_lines(backend, command, SemanticStyle::fg(SemanticTone::Text));
    }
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

fn push_semantic_body_lines<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    style: SemanticStyle,
) {
    if body.is_empty() {
        return;
    }
    for line in body.lines() {
        backend.push_line(SemanticLine::from_span(SemanticSpan::styled(
            line.to_owned(),
            style,
        )));
    }
    if body.ends_with('\n') {
        backend.push_line(SemanticLine::raw(""));
    }
}

fn push_semantic_agent_body_lines<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    style: SemanticStyle,
) {
    for line in normalized_agent_body_lines(body) {
        backend.push_line(SemanticLine::from_span(SemanticSpan::styled(line, style)));
    }
}

fn push_semantic_human_body_lines<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    style: SemanticStyle,
) {
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => {
            push_semantic_agent_body_lines(backend, &body, style);
        }
        Some(StructuredTranscriptBody::UnknownJson) => {
            push_semantic_body_lines(backend, body, style);
        }
        None => push_semantic_agent_body_lines(backend, body, style),
    }
}

fn push_semantic_user_message<B: TranscriptRenderBackend>(
    backend: &mut B,
    marker: &'static str,
    marker_style: SemanticStyle,
    status_prefix: Option<&str>,
    body: &str,
    quoted: bool,
) -> SemanticUserMessage {
    let start = backend.line_count();
    let text = SemanticStyle::fg(SemanticTone::Text);
    let bg = SemanticStyle::bg(SemanticBg::UserMessage);
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = if quoted {
            match line {
                ">" => "",
                _ => line.strip_prefix("> ").unwrap_or(line),
            }
        } else {
            line
        };
        let mut spans = Vec::new();
        if backend.line_count() == start {
            spans.push(SemanticSpan::styled(marker, marker_style));
            if let Some(prefix) = status_prefix {
                spans.push(SemanticSpan::styled(prefix.to_owned(), marker_style));
            }
        }
        spans.push(SemanticSpan::styled(line.to_owned(), text));
        backend.push_line(SemanticLine::from_spans(spans).with_style(bg));
    }
    SemanticUserMessage {
        lines: start..backend.line_count(),
        indent: display_width(marker),
        edge: None,
    }
}

fn push_semantic_overflow_marker_lines<B: TranscriptRenderBackend>(backend: &mut B, body: &str) {
    push_semantic_body_lines(backend, body, SemanticStyle::fg(SemanticTone::Muted));
}

fn push_semantic_context_compaction_notice_lines<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    options: SemanticRenderOptions<'_>,
) {
    let Some(width) = options.viewport_width else {
        push_semantic_body_lines(
            backend,
            body.strip_suffix('\n').unwrap_or(body),
            SemanticStyle::fg(SemanticTone::Muted),
        );
        return;
    };
    let label = "Context compacted";
    let accent = SemanticStyle::fg(SemanticTone::Accent);
    let bold = accent.bold();
    if width < display_width(label) {
        for word in label.split_ascii_whitespace() {
            for chunk in wrap_word_chunks(word, width.max(1)) {
                let padding = width.saturating_sub(display_width(&chunk)) / 2;
                backend.push_line(
                    SemanticLine::from_spans(vec![
                        SemanticSpan::styled(" ".repeat(padding), accent),
                        SemanticSpan::raw(chunk),
                    ])
                    .with_style(bold),
                );
            }
        }
        return;
    }
    let spare = width - display_width(label);
    let left = spare / 2;
    if spare < 4 {
        backend.push_line(SemanticLine::from_spans(vec![
            SemanticSpan::styled(" ".repeat(left), accent),
            SemanticSpan::styled(label, bold),
        ]));
        return;
    }
    let rule = if options.icon_mode == IconMode::Ascii {
        "-"
    } else {
        "─"
    };
    backend.push_line(SemanticLine::from_spans(vec![
        SemanticSpan::styled(format!("{} ", rule.repeat(left - 1)), accent),
        SemanticSpan::styled(label, bold),
        SemanticSpan::styled(format!(" {}", rule.repeat(spare - left - 1)), accent),
    ]));
}

// Multiple findings can have the same key. A named capture replaces only its
// own field, including when inline image data was replaced by a receipt.
type CapturedFields<'a> = BTreeSet<(&'a str, &'a str)>;

fn captured_field(fields: &CapturedFields<'_>, name: &str, original: &str) -> bool {
    fields.contains(&(name, original))
        || (original.contains("![")
            && fields
                .iter()
                .any(|&(key, body)| key == name && body.contains("forgra:image/")))
}

fn replaced_summaries<'a>(
    raw: &'a [TranscriptEvent],
    events: &[TranscriptEvent],
    captured: &mut BTreeMap<usize, CapturedFields<'a>>,
) -> BTreeSet<usize> {
    let mut replaced = BTreeSet::new();
    let mut candidate: Option<usize> = None;
    for (i, event) in raw.iter().enumerate() {
        if let TranscriptEvent::ToolOutput {
            name: Some(name), ..
        } = event
            && assistant_marker(event)
            && name != "async"
        {
            if let Some(index) = candidate {
                let fields = captured.entry(index).or_default();
                fields.insert((name, event.body()));
                if name == "summary"
                    && let Ok(value) =
                        serde_json::from_str::<serde_json::Value>(events[index].body())
                    && let Some(original) = value["summary"].as_str()
                    && captured_field(fields, name, original)
                {
                    replaced.insert(index);
                }
            }
        } else if matches!(events[i], TranscriptEvent::Agent { .. })
            || matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. }
                if matches!(m.as_str(), "workflow/stdout" | "harness/stdout"))
        {
            candidate = Some(i);
        }
    }
    // An uncaptured link-only field still belongs to the original JSON.
    replaced.retain(|index| {
        !matches!(events[*index], TranscriptEvent::Agent { .. })
            || image_fields(events[*index].body(), captured.get(index)).is_none()
    });
    replaced
}

enum JsonLine {
    Literal(String),
    Prose(String),
}

fn image_fields(body: &str, captured: Option<&CapturedFields<'_>>) -> Option<Vec<JsonLine>> {
    if !body.trim_start().starts_with('{') || !body.contains(['[', '/']) {
        return None;
    }
    let mut value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let mut fields = Vec::new();
    let summary = value["summary"].is_string();
    if summary {
        let text = value["summary"].take();
        let text = text.as_str()?;
        if !captured.is_some_and(|fields| captured_field(fields, "summary", text)) {
            fields.push(JsonLine::Prose(text.trim().to_owned()));
        }
    }
    let pretty = serde_json::to_string_pretty(&value).ok()?;
    let mut found = false;
    for line in pretty.lines() {
        if let Some((label, field)) = image_history::json_image_field(line) {
            let key = label.trim().trim_matches('"');
            if !captured.is_some_and(|fields| captured_field(fields, key, &field)) {
                fields.push(JsonLine::Literal(format!("{label}:")));
                fields.push(JsonLine::Prose(field));
                found = true;
            }
        } else if !summary {
            fields.push(JsonLine::Literal(line.to_owned()));
        }
    }
    found.then_some(fields)
}

fn push_semantic_human_body_lines_with_options<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    style: SemanticStyle,
    options: SemanticRenderOptions<'_>,
    captured: Option<&CapturedFields<'_>>,
) {
    if !options.render_agent_markdown && !options.copy_markdown {
        push_semantic_human_body_lines(backend, body, style);
        return;
    }
    if let Some(fields) = image_fields(body, captured) {
        for line in fields {
            match line {
                JsonLine::Prose(field) => {
                    push_semantic_agent_body_lines_with_options(backend, &field, style, options);
                }
                JsonLine::Literal(text) => backend.push_line(SemanticLine::styled(text, style)),
            }
        }
        return;
    }
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => {
            push_semantic_agent_body_lines_with_options(backend, &body, style, options);
        }
        Some(StructuredTranscriptBody::UnknownJson) => {
            push_semantic_body_lines(backend, body, style);
        }
        None => push_semantic_agent_body_lines_with_options(backend, body, style, options),
    }
}

fn push_semantic_agent_body_lines_with_options<B: TranscriptRenderBackend>(
    backend: &mut B,
    body: &str,
    style: SemanticStyle,
    options: SemanticRenderOptions<'_>,
) {
    if options.copy_markdown {
        // Background transcript export preserves source without rendering large documents.
        for line in body.split('\n') {
            backend.push_line(SemanticLine::raw(line.to_owned()));
        }
        return;
    }
    if options.render_agent_markdown && backend.push_agent_markdown(body) {
        return;
    }
    push_semantic_agent_body_lines(backend, &normalize_codex_shell_wrapper_lines(body), style);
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
        let display_line = normalize_codex_shell_wrapper_lines(line);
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SemanticRenderOptions<'a> {
    pub(super) direct_offsets: Option<&'a BTreeMap<Uuid, usize>>,
    pub(super) preceding_prompt: Option<&'a str>,
    pub(super) harness: Option<InteractiveHarness>,
    pub(super) viewport_width: Option<usize>,
    pub(super) markdown_max_width: Option<usize>,
    pub(super) render_agent_markdown: bool,
    pub(super) copy_markdown: bool,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SemanticUserMessage {
    pub(super) lines: Range<usize>,
    pub(super) indent: usize,
    pub(super) edge: Option<SemanticSpan>,
}

#[derive(Debug, Clone)]
pub(super) struct SemanticTranscriptMeta {
    pub(super) positions: WorkflowRows,
    pub(super) call_lines: Vec<Range<usize>>,
    pub(super) fold_lines: Vec<(FoldId, Range<usize>)>,
    pub(super) messages: Vec<SemanticUserMessage>,
    pub(super) header_lines: Vec<(usize, FoldId)>,
    pub(super) has_running_commands: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SemanticTranscriptDocument {
    pub(super) meta: SemanticTranscriptMeta,
    pub(super) text: SemanticText,
}

impl SemanticTranscriptDocument {
    pub(super) fn omit_waiting_cues(&mut self) {
        for m in self.meta.messages.iter().rev() {
            if m.edge.is_some() && self.text.lines[m.lines.start].style.modifiers.dim {
                self.meta.positions.images.map(|row| {
                    row.saturating_sub(row.min(m.lines.end).saturating_sub(m.lines.start))
                });
                self.text.lines.drain(m.lines.clone());
            }
        }
    }

    pub(super) fn plain_text(&self) -> String {
        self.text.plain_text()
    }
}

pub(super) trait TranscriptRenderBackend {
    fn push_line(&mut self, line: SemanticLine);
    fn line_count(&self) -> usize;
    fn line_is_empty(&self, index: usize) -> bool;
    fn begin_agent_message(&mut self) {}
    fn push_agent_markdown(&mut self, _body: &str) -> bool {
        false
    }
    fn finish_agent_message(
        &mut self,
        _images: &mut Slots,
        _image_message: Option<&str>,
        _generation: Option<u64>,
        _end_line: usize,
    ) {
    }
}

struct SemanticTranscriptCollector {
    lines: Vec<SemanticLine>,
}

impl SemanticTranscriptCollector {
    fn new() -> Self {
        Self { lines: Vec::new() }
    }
}

impl TranscriptRenderBackend for SemanticTranscriptCollector {
    fn push_line(&mut self, line: SemanticLine) {
        self.lines.push(line);
    }

    fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn line_is_empty(&self, index: usize) -> bool {
        self.lines[index].is_empty()
    }
}

pub(super) fn render_blocks_with_backend<B: TranscriptRenderBackend>(
    backend: &mut B,
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    options: SemanticRenderOptions<'_>,
    offset: Option<&dyn Fn(usize) -> usize>,
) -> SemanticTranscriptMeta {
    // Raw replay and export can bypass interactive history projection.
    let legacy;
    let raw = events;
    let events = if options.harness.is_some()
        || events.iter().any(|event| match event {
            TranscriptEvent::ToolCall { method, params, .. }
                if codex_session::is_codex_question(method) =>
            {
                params["questions"]
                    .as_array()
                    .is_some_and(|qs| qs.iter().any(codex_session::secret_question))
            }
            TranscriptEvent::ToolOutput {
                method: Some(method),
                ..
            } => method == ACP_PLAN_QUESTION || method == PLAN_STREAM || assistant_marker(event),
            _ => false,
        }) {
        legacy = codex_session::conversation_events(
            events,
            options.harness.unwrap_or(InteractiveHarness::Codex),
        );
        legacy.as_ref()
    } else {
        events
    };
    let mut header_lines = Vec::new();
    let mut call_lines = Vec::new();
    let mut fold_lines = Vec::new();
    let mut messages = Vec::new();
    let mut has_running_commands = false;
    let activity_options = ActivityRenderOptions {
        width: options
            .viewport_width
            .or(options.markdown_max_width)
            .unwrap_or(usize::MAX)
            .max(1),
        icon_mode: options.icon_mode,
        animation_frame: options.animation_frame,
    };
    // Export retains raw tool lifecycle events. Steering receipts, however,
    // update a single message in both export and interactive replay.
    let blocks = match offset {
        Some(offset) => conversation_blocks(events, offset),
        None => (0..events.len()).map(ConversationBlock::Message).collect(),
    };
    let mut positions = WorkflowRows::default();
    let mut follows_comment = false;
    let resolved = resolved_questions(events);
    let last_prompt = events.iter().rposition(|e| native_prompt_text(e).is_some());
    let corrections = steering_revisions(events);
    let mut blocks = blocks.into_iter();
    let mut agent_bytes = 0;
    let mut pending_images = Vec::new();
    let mut prompt = options.preceding_prompt;
    let mut structured = BTreeMap::new();
    let replaced = replaced_summaries(raw, events, &mut structured);
    while let Some(block) = blocks.next() {
        if matches!(&block, ConversationBlock::Message(i) if replaced.contains(i) || corrections.get(i) == Some(&None))
        {
            continue;
        }
        let connected = std::mem::take(&mut follows_comment);
        let joined;
        let message_offset;
        let mut image_message = None;
        let mut captured_fields = None;
        if !matches!(block, ConversationBlock::JoinedAgent(..))
            && !matches!(&block, ConversationBlock::Message(i)
            if matches!(events[*i], TranscriptEvent::Agent { .. })
                || image_history::reference(&events[*i]).is_some())
        {
            agent_bytes = 0;
            pending_images.clear();
        }
        let event = match block {
            ConversationBlock::Activity(mut calls) => {
                if fold_state.turn_ended {
                    interrupt_unfinished(&mut calls);
                }
                let first = header_lines.len();
                let base = backend.line_count();
                let mut activity_lines = Vec::new();
                has_running_commands |= render_activity(
                    &mut activity_lines,
                    base,
                    &mut header_lines,
                    &mut fold_lines,
                    &mut calls,
                    connected,
                    fold_state,
                    activity_options,
                );
                for line in activity_lines {
                    backend.push_line(line);
                }
                for i in first..header_lines.len() {
                    let (start, id) = header_lines[i];
                    if matches!(id, FoldId::Call(_)) && fold_state.is_expanded(id) {
                        let end = header_lines
                            .get(i + 1)
                            .map_or(backend.line_count(), |h| h.0);
                        call_lines.push(start..end);
                    }
                }
                continue;
            }
            ConversationBlock::Review { offset, event, .. } => {
                let id = FoldId::Call(offset);
                let mut body = events[event].body().lines();
                header_lines.push((backend.line_count(), id));
                backend.push_line(SemanticLine::styled(
                    body.next().unwrap_or_default().to_owned(),
                    SemanticStyle::fg(SemanticTone::Text),
                ));
                if fold_state.is_expanded(id) {
                    for detail in body {
                        backend.push_line(SemanticLine::styled(
                            format!("  {detail}"),
                            SemanticStyle::fg(SemanticTone::Muted),
                        ));
                    }
                }
                continue;
            }
            ConversationBlock::Message(i) => {
                if let Some(id) = image_history::reference(&events[i]) {
                    if let Some(&offset) = options.direct_offsets.and_then(|map| map.get(&id))
                        && offset > agent_bytes
                    {
                        pending_images
                            .push((offset - agent_bytes, positions.images.receipts.len()));
                    }
                    positions.images.receipts.push((backend.line_count(), id));
                    follows_comment = connected;
                    continue;
                }
                if last_prompt == Some(i) {
                    positions.images.live_start = backend.line_count();
                }
                if native_prompt_text(&events[i]).is_some() {
                    prompt = events[i].item_id();
                }
                captured_fields = structured.get(&i);
                if assistant_marker(&raw[i]) {
                    image_message = raw[i].item_id().map(str::to_owned);
                } else if matches!(&raw[i], TranscriptEvent::ToolOutput { method: Some(method), .. } if method == PLAN_STREAM)
                {
                    image_message = raw[i].item_id().map(|turn| format!("plan-{turn}"));
                }
                message_offset = offset.filter(|_| fold_state.workflow).map(|f| f(i));
                if matches!(&events[i], TranscriptEvent::ToolCall { method, status: Some(status), .. } if method == EXCHANGE && status == "resolved")
                {
                    if !events[i].body().is_empty() {
                        if let Some(id) = message_offset {
                            positions
                                .blocks
                                .push((backend.line_count(), FoldId::Call(id)));
                        }
                        backend.push_line(SemanticLine::styled(
                            "Validation failed",
                            SemanticStyle::fg(SemanticTone::Error),
                        ));
                    }
                    continue;
                }
                if let TranscriptEvent::ToolCall {
                    method,
                    params,
                    item_id,
                    status,
                    ..
                } = &events[i]
                    && method == EXCHANGE
                    && let Some(question) = params["question"].as_str()
                {
                    if matches!(status.as_deref(), Some("pending" | "interrupted"))
                        && params["retry"] == true
                    {
                        backend.push_line(SemanticLine::styled(
                            "Validation failed",
                            SemanticStyle::fg(SemanticTone::Error),
                        ));
                    }
                    if status.as_deref() == Some("pending")
                        && item_id.as_ref().is_some_and(|id| resolved.contains(id))
                    {
                        continue;
                    }
                    if backend.line_count() > 0 {
                        backend.push_line(SemanticLine::raw(""));
                    }
                    if let Some(id) = message_offset {
                        positions
                            .blocks
                            .push((backend.line_count(), FoldId::Call(id)));
                    }
                    let edge = SemanticSpan::styled(
                        if options.icon_mode == IconMode::Ascii {
                            "| "
                        } else {
                            "│ "
                        },
                        SemanticStyle::fg(SemanticTone::Accent),
                    );
                    let mut push = |label: &'static str, text: &str, style: SemanticStyle| {
                        let start = backend.line_count();
                        for (n, line) in text.split('\n').enumerate() {
                            let mut spans = Vec::new();
                            if n == 0 && !label.is_empty() {
                                spans.push(SemanticSpan::styled(
                                    label,
                                    SemanticStyle::fg(SemanticTone::Accent).bold(),
                                ));
                            }
                            spans.push(SemanticSpan::styled(
                                line.strip_suffix('\r').unwrap_or(line).to_owned(),
                                style,
                            ));
                            backend.push_line(SemanticLine::from_spans(spans).with_style(style));
                        }
                        messages.push(SemanticUserMessage {
                            lines: start..backend.line_count(),
                            indent: 0,
                            edge: Some(edge.clone()),
                        });
                    };
                    let style = SemanticStyle::fg(SemanticTone::Text);
                    push("Model ", question, style);
                    if let Some(answer) = params["answer"].as_str() {
                        push("You ", answer, style.with_bg(SemanticBg::UserMessage));
                    } else {
                        let cue = if fold_state.turn_ended
                            || last_prompt.is_some_and(|prompt| i < prompt)
                            || matches!(status.as_deref(), Some("unanswered" | "interrupted"))
                        {
                            "No answer recorded"
                        } else {
                            "Waiting for your answer"
                        };
                        push("", cue, SemanticStyle::fg(SemanticTone::Muted).dim());
                    }
                    continue;
                }
                if let TranscriptEvent::ToolOutput {
                    method: Some(method),
                    name: Some(title),
                    ..
                } = &events[i]
                    && method == "forgra/fork"
                {
                    let id = FoldId::Call(offset.map_or(i, |f| f(i)));
                    let expanded = offset.is_none() || fold_state.is_expanded(id);
                    header_lines.push((backend.line_count(), id));
                    backend.push_line(SemanticLine::styled(
                        format!("{} {title}", if expanded { "−" } else { "+" }),
                        SemanticStyle::fg(SemanticTone::Accent),
                    ));
                    if !expanded
                        && let Some(end) = events
                            .iter()
                            .position(|event| is_fork_boundary(event, "forgra/fork-end"))
                    {
                        for block in blocks.by_ref() {
                            if matches!(block, ConversationBlock::Message(i) if i == end) {
                                break;
                            }
                        }
                    }
                    continue;
                }
                if is_fork_boundary(&events[i], "forgra/fork-end") {
                    continue;
                }
                if let TranscriptEvent::ToolCall { method, params, .. } = &events[i]
                    && codex_session::is_codex_question(method)
                {
                    joined = TranscriptEvent::agent(codex_session::question_text(method, params));
                    &joined
                } else {
                    &events[corrections.get(&i).copied().flatten().unwrap_or(i)]
                }
            }
            ConversationBlock::JoinedAgent(first, body) => {
                message_offset = fold_state.workflow.then_some(first);
                joined = TranscriptEvent::agent(body);
                &joined
            }
        };
        if backend.line_count() > 0 {
            backend.push_line(SemanticLine::raw(""));
        }
        if let Some(id) = message_offset {
            positions
                .blocks
                .push((backend.line_count(), FoldId::Call(id)));
        }
        if let Some(marker) = codex_session_user_marker(event, options.icon_mode) {
            if !messages.is_empty() && positions.images.answer_end.is_none() {
                positions.images.answer_end = Some(backend.line_count().saturating_sub(1));
            }
            messages.push(push_semantic_user_message(
                backend,
                marker.marker,
                SemanticStyle::fg(marker.tone.tone()),
                marker.status_prefix,
                marker.body,
                false,
            ));
            continue;
        }
        if let Some(body) = harness_answer_quote_body(event) {
            messages.push(push_semantic_user_message(
                backend,
                "> ",
                SemanticStyle::fg(SemanticTone::Text),
                None,
                body.strip_suffix('\n').unwrap_or(body),
                true,
            ));
            continue;
        }
        if let Some(body) = semantic_overflow_marker_body(event) {
            push_semantic_overflow_marker_lines(backend, body);
            continue;
        }
        if let Some(body) = context_compaction_notice_body(event) {
            push_semantic_context_compaction_notice_lines(backend, body, options);
            continue;
        }
        if let Some(body) = structured_stdout_body(event) {
            let start = backend.line_count();
            // A log can resemble a structured answer. Keep the human-readable
            // summary, but only assistant messages may initiate image reads.
            push_semantic_agent_body_lines_with_options(
                backend,
                &body,
                SemanticStyle::fg(SemanticTone::Text),
                options,
            );
            follows_comment = (start..backend.line_count()).any(|idx| !backend.line_is_empty(idx));
            continue;
        }
        if offset.is_some() && !matches!(event, TranscriptEvent::Agent { .. }) {
            let (method, name) = labels(event);
            let label = if name.is_empty() { method } else { name };
            let style = SemanticStyle::fg(if name == "error" {
                SemanticTone::Error
            } else {
                SemanticTone::Warning
            });
            if let TranscriptEvent::ToolCall { params, .. } = event {
                backend.push_line(SemanticLine::styled(format!("{label} {params}"), style));
            }
            if event.body().is_empty() && matches!(event, TranscriptEvent::ToolOutput { .. }) {
                backend.push_line(SemanticLine::styled(label.to_owned(), style));
            }
            if !event.body().is_empty() {
                if method == "error" && event.body().contains("willRetry") {
                    let records = serde_json::Deserializer::from_str(event.body())
                        .into_iter::<serde_json::Value>()
                        .collect::<Result<Vec<_>, _>>();
                    if let Ok(records) = records {
                        for record in records {
                            let params = record.get("params").unwrap_or(&record);
                            if params["willRetry"] == true {
                                let message = params["error"]["message"]
                                    .as_str()
                                    .or_else(|| params["message"].as_str())
                                    .and_then(|s| s.lines().next())
                                    .unwrap_or("temporary provider error");
                                backend.push_line(SemanticLine::styled(
                                    format!("Retrying: {message}"),
                                    SemanticStyle::fg(SemanticTone::Warning),
                                ));
                            } else {
                                push_semantic_body_lines(backend, &record.to_string(), style);
                            }
                        }
                        continue;
                    }
                }
                push_semantic_body_lines(backend, event.body(), style);
            }
            continue;
        }
        match event {
            TranscriptEvent::Agent { body } => {
                let start = backend.line_count();
                backend.begin_agent_message();
                if options.copy_markdown {
                    positions.images.copy_embeds(body);
                }
                // ACP may retain a sensitive or unfinished line across a direct
                // image. Its saved offset counts redacted UTF-8 bytes, including
                // chunks that were already emitted before the receipt.
                let mut cursor = 0;
                let mut push = |text: &str| {
                    push_semantic_human_body_lines_with_options(
                        backend,
                        text,
                        SemanticStyle::fg(SemanticTone::Text),
                        options,
                        captured_fields,
                    );
                    backend.line_count()
                };
                let mut row = start;
                for (at, receipt) in pending_images.drain(..) {
                    if let Some(prefix) = body.get(cursor..at) {
                        if !prefix.is_empty() {
                            row = push(prefix);
                        }
                        positions.images.receipts[receipt].0 = row;
                        cursor = at;
                    }
                }
                if cursor < body.len() || cursor == 0 {
                    push(&body[cursor..]);
                }
                agent_bytes += body.len();
                let generation = prompt.and_then(|id| id.strip_prefix("codex-turn:")?.parse().ok());
                let end_line = backend.line_count();
                backend.finish_agent_message(
                    &mut positions.images,
                    image_message.as_deref(),
                    generation,
                    end_line,
                );
                follows_comment = (start..end_line).any(|idx| !backend.line_is_empty(idx));
            }
            TranscriptEvent::ToolCall { params, body, .. } => {
                push_semantic_tool_header(backend, event);
                let mut param_lines = Vec::new();
                push_semantic_json_params(&mut param_lines, params);
                for line in param_lines {
                    backend.push_line(line);
                }
                push_semantic_body_lines(backend, body, SemanticStyle::fg(SemanticTone::Text));
            }
            TranscriptEvent::ToolOutput { body, .. } => {
                push_semantic_tool_header(backend, event);
                push_semantic_body_lines(backend, body, SemanticStyle::fg(SemanticTone::Text));
            }
        }
    }
    if backend.line_count() == 0 {
        backend.push_line(SemanticLine::raw(""));
    }
    if fold_state.workflow {
        positions.blocks.extend(header_lines.iter().copied());
    }
    positions
        .images
        .answer_end
        .get_or_insert(backend.line_count());
    SemanticTranscriptMeta {
        positions,
        call_lines,
        fold_lines,
        messages,
        header_lines,
        has_running_commands,
    }
}

pub(super) fn render_semantic_document(
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    options: SemanticRenderOptions<'_>,
    offset: Option<&dyn Fn(usize) -> usize>,
) -> SemanticTranscriptDocument {
    let mut collector = SemanticTranscriptCollector::new();
    let meta = render_blocks_with_backend(&mut collector, events, fold_state, options, offset);
    SemanticTranscriptDocument {
        meta,
        text: SemanticText {
            lines: collector.lines,
        },
    }
}

pub(in crate::tui) fn fully_expanded_semantic_transcript_text(
    events: &[TranscriptEvent],
) -> String {
    let mut rendered = render_semantic_document(
        events,
        &TranscriptFoldState::default(),
        SemanticRenderOptions::default(),
        None,
    );
    rendered.omit_waiting_cues();
    rendered.plain_text()
}

#[cfg(test)]
pub(super) fn animate_semantic_status(
    spans: &mut [SemanticSpan],
    mode: IconMode,
    frame: usize,
) -> bool {
    for span in spans.iter_mut().take(2) {
        if span.style.modifiers.bold {
            if let Some((matched_len, icon)) =
                running_status_icon_replacement(&span.content, mode, frame)
            {
                span.content.replace_range(..matched_len, icon);
                return true;
            }
            break;
        }
    }
    false
}

#[cfg(test)]
pub(super) fn animate_semantic_headers(
    text: &mut SemanticText,
    headers: &[(usize, FoldId)],
    mode: IconMode,
    frame: usize,
) {
    for &(row, _) in headers {
        if let Some(line) = text.lines.get_mut(row) {
            animate_semantic_status(&mut line.spans, mode, frame);
        }
    }
}

#[cfg(test)]
fn hash_semantic_output_row(hash: &mut DefaultHasher, row: &[SemanticSpan]) {
    hash_output_spans(
        hash,
        row.iter()
            .map(|span| (span.content.as_str(), span.style.modifiers.bold)),
    );
}

#[cfg(test)]
fn semantic_suffix_signatures(text: &SemanticText) -> Vec<u64> {
    let mut hash = DefaultHasher::new();
    let mut signatures = vec![0; text.lines.len()];
    for (line, signature) in text.lines.iter().zip(&mut signatures).rev() {
        hash_semantic_output_row(&mut hash, &line.spans);
        *signature = hash.finish();
    }
    signatures
}

#[cfg(test)]
impl TranscriptFoldState {
    pub(super) fn new_output_semantic<'a>(
        &mut self,
        version: u64,
        paused: bool,
        below: impl ExactSizeIterator<Item = &'a [SemanticSpan]>,
    ) -> bool {
        self.check_new_output(version, paused, below.len(), || {
            let mut hash = DefaultHasher::new();
            for row in below {
                hash_semantic_output_row(&mut hash, row);
            }
            hash.finish()
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::artifacts::TranscriptEvent;
    use crate::tui::config::IconMode;
    use crate::tui::shared::display_width;
    use crate::user_questions::{ExplainIdentity, exchange};

    use super::{
        FoldId, SemanticLine, SemanticRenderOptions, SemanticSpan, SemanticStyle, SemanticText,
        SemanticTone, StatusMarker, TranscriptFoldState, animate_semantic_headers,
        animate_semantic_status, render_semantic_document, semantic_suffix_signatures,
        truncate_semantic_spans_to_width,
    };

    #[test]
    fn status_marker_frames_have_equal_display_width_and_byte_len() {
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let first = StatusMarker::Running { frame: 0 }.glyph(mode);
            let expected_width = display_width(first);
            let expected_len = first.len();
            assert!(expected_width > 0);
            for frame in 1..4 {
                let glyph = StatusMarker::Running { frame }.glyph(mode);
                assert_eq!(display_width(glyph), expected_width);
                assert_eq!(glyph.len(), expected_len);
                assert_ne!(glyph, first);
            }
        }
    }

    #[test]
    fn animate_semantic_status_updates_only_bold_status_prefix() {
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let frame0 = StatusMarker::Running { frame: 0 }.glyph(mode);
            let frame1 = StatusMarker::Running { frame: 1 }.glyph(mode);
            let mut header_spans = vec![
                SemanticSpan::styled("  ", SemanticStyle::fg(SemanticTone::ActivitySummary)),
                SemanticSpan::styled(
                    format!("{frame0} Running a command"),
                    SemanticStyle::fg(SemanticTone::Accent).bold(),
                ),
                SemanticSpan::styled(
                    format!(" | echo {frame0}"),
                    SemanticStyle::fg(SemanticTone::Text),
                ),
            ];
            assert!(animate_semantic_status(&mut header_spans, mode, 1));
            assert_eq!(
                header_spans[1].content,
                format!("{frame1} Running a command")
            );
            assert_eq!(header_spans[2].content, format!(" | echo {frame0}"));
            assert!(!animate_semantic_status(&mut header_spans, mode, 1));

            let mut output_spans = vec![
                SemanticSpan::styled("   ", SemanticStyle::fg(SemanticTone::Text)),
                SemanticSpan::styled(
                    format!("{frame0} not bold"),
                    SemanticStyle::fg(SemanticTone::Text),
                ),
                SemanticSpan::styled(
                    format!("{frame0} third span bold"),
                    SemanticStyle::fg(SemanticTone::Accent).bold(),
                ),
            ];
            assert!(!animate_semantic_status(&mut output_spans, mode, 2));
            assert_eq!(output_spans[1].content, format!("{frame0} not bold"));
            assert_eq!(output_spans[2].content, format!("{frame0} third span bold"));

            let mut text = SemanticText {
                lines: vec![
                    SemanticLine::from_spans(header_spans),
                    SemanticLine::from_spans(output_spans),
                ],
            };
            animate_semantic_headers(&mut text, &[(0, FoldId::Group(0))], mode, 2);
            let frame2 = StatusMarker::Running { frame: 2 }.glyph(mode);
            assert_eq!(
                text.lines[0].spans[1].content,
                format!("{frame2} Running a command")
            );
            assert_eq!(text.lines[1].spans[1].content, format!("{frame0} not bold"));
        }
    }

    #[test]
    fn truncate_semantic_spans_respects_display_width_and_preserves_styles() {
        let accent = SemanticStyle::fg(SemanticTone::Accent).bold();
        let warning = SemanticStyle::fg(SemanticTone::Warning);
        let spans = vec![
            SemanticSpan::styled("ab", accent),
            SemanticSpan::styled("界c", warning),
        ];

        assert!(truncate_semantic_spans_to_width(spans.clone(), 0).is_empty());

        let width_3 = truncate_semantic_spans_to_width(spans.clone(), 3);
        assert_eq!(
            width_3,
            vec![
                SemanticSpan::styled("ab", accent),
                SemanticSpan::styled("", warning),
            ]
        );

        let width_4 = truncate_semantic_spans_to_width(spans.clone(), 4);
        assert_eq!(
            width_4,
            vec![
                SemanticSpan::styled("ab", accent),
                SemanticSpan::styled("界", warning),
            ]
        );

        let width_5 = truncate_semantic_spans_to_width(spans, 5);
        assert_eq!(
            width_5,
            vec![
                SemanticSpan::styled("ab", accent),
                SemanticSpan::styled("界c", warning),
            ]
        );
    }

    #[test]
    fn semantic_suffix_signatures_ignore_spinner_frames_and_running_prefix() {
        let running_text = |frame: usize, extra_line: Option<&str>| {
            let icon = StatusMarker::Running { frame }.glyph(IconMode::Unicode);
            let mut lines = vec![
                SemanticLine::from_spans(vec![
                    SemanticSpan::styled("  ", SemanticStyle::fg(SemanticTone::ActivitySummary)),
                    SemanticSpan::styled(
                        format!("{icon} Running a command"),
                        SemanticStyle::fg(SemanticTone::Accent).bold(),
                    ),
                ]),
                SemanticLine::from_spans(vec![
                    SemanticSpan::styled("    ▸ ", SemanticStyle::fg(SemanticTone::Accent)),
                    SemanticSpan::styled(icon, SemanticStyle::fg(SemanticTone::Accent).bold()),
                    SemanticSpan::raw(" cargo test"),
                ]),
            ];
            if let Some(extra) = extra_line {
                lines.push(SemanticLine::raw(extra));
            }
            SemanticText { lines }
        };

        let frame0 = running_text(0, None);
        let frame2 = running_text(2, None);
        let appended = running_text(2, Some("finished"));

        assert_eq!(
            semantic_suffix_signatures(&frame0),
            semantic_suffix_signatures(&frame2)
        );
        assert_ne!(
            semantic_suffix_signatures(&frame2)[0],
            semantic_suffix_signatures(&appended)[0]
        );

        let mut state = TranscriptFoldState::default();
        assert!(!state.new_output_semantic(
            1,
            true,
            frame0.lines.iter().map(|line| line.spans.as_slice()),
        ));
        assert!(!state.new_output_semantic(
            2,
            true,
            frame2.lines.iter().map(|line| line.spans.as_slice()),
        ));
        assert!(state.new_output_semantic(
            3,
            true,
            appended.lines.iter().map(|line| line.spans.as_slice()),
        ));
        assert!(!state.new_output_semantic(3, false, std::iter::empty()));
    }

    #[test]
    fn render_semantic_document_handles_activity_exchanges_and_waiting_cues_without_ratatui() {
        let events = vec![
            TranscriptEvent::agent("Investigating"),
            TranscriptEvent::tool_output(
                Some("item/started".to_owned()),
                Some("command".to_owned()),
                "",
            )
            .with_item_id(Some("cmd-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("running".to_owned())),
            exchange(&ExplainIdentity::new(false), "Continue?", None, false),
        ];

        let mut doc = render_semantic_document(
            &events,
            &TranscriptFoldState::default(),
            SemanticRenderOptions {
                viewport_width: Some(80),
                icon_mode: IconMode::Unicode,
                animation_frame: 0,
                ..SemanticRenderOptions::default()
            },
            Some(&|i| i),
        );

        assert!(doc.meta.has_running_commands);
        assert_eq!(doc.meta.header_lines, vec![(1, FoldId::Group(1))]);
        assert_eq!(doc.meta.messages.len(), 2);
        let before = doc.plain_text();
        assert!(before.contains("Investigating"), "{before}");
        assert!(before.contains("Running a command"), "{before}");
        assert!(before.contains("Model Continue?"), "{before}");
        assert!(before.contains("Waiting for your answer"), "{before}");

        doc.omit_waiting_cues();
        let after = doc.plain_text();
        assert!(after.contains("Model Continue?"), "{after}");
        assert!(!after.contains("Waiting for your answer"), "{after}");
    }
}
