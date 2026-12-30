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
pub(super) const CODEX_SESSION_ANSWER_METHOD: &str = "forgra/codex-session-answer";
const CODEX_SESSION_ANSWER_NAME: &str = "codex_answer";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum FoldId {
    Group(usize),
    Call(usize),
}

impl FoldId {
    pub(super) fn offset(self) -> usize {
        match self {
            Self::Group(i) | Self::Call(i) => i,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct WorkflowRows {
    pub(super) images: model_images::Slots,
    pub(super) blocks: Vec<(usize, FoldId)>,
    // Character position at each soft wrap, including one separator per source line.
    pub(super) offsets: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TranscriptFoldState {
    expanded: BTreeSet<FoldId>,
    pub(super) workflow: bool,
    pub(super) groups: BTreeMap<usize, GroupSummary>,
    pub(super) movement: preview_layout::Navigation,
    pub(super) anchor: Option<(FoldId, usize)>,
    // Image rows share the preceding text offset. Keep a separate displacement
    // so restoring a paused viewport doesn't jump to the last row of a preview.
    anchor_image_row: usize,
    // Source position at the opposite edge of the viewport during a shift.
    pub(super) overlap: Option<usize>,
    pub(super) seen_size: Option<u64>,
    seen_extent: Option<(usize, usize)>,
    remote_output: Option<usize>,
    pub(super) header_jump: Option<FoldId>,
    pub(super) section: Option<usize>,
    pub(super) page_jump: Option<(usize, bool)>,
    pub(super) pages: BTreeMap<usize, usize>,
    pub(super) selected: Option<FoldId>,
    pub(super) turn_ended: bool,
    paused_version: Option<u64>,
    below_signature: Option<u64>,
    below_rows: usize,
    unseen: bool,
    pub(super) paused_top: Option<usize>,
}

// All frames have equal width. Change only the status span, never a
// matching glyph inside a command or its output.
pub(super) fn animate_status(spans: &mut [Span<'static>], mode: IconMode, frame: usize) -> bool {
    for span in spans.iter_mut().take(2) {
        if span.style.add_modifier.contains(Modifier::BOLD) {
            let icon = tui_running_status_icon(mode, frame);
            if !span.content.starts_with(icon)
                && (0..4).any(|f| span.content.starts_with(tui_running_status_icon(mode, f)))
            {
                span.content.to_mut().replace_range(..icon.len(), icon);
                return true;
            }
            break;
        }
    }
    false
}

pub(super) fn animate_headers(
    text: &mut Text<'static>,
    headers: &[(usize, FoldId)],
    mode: IconMode,
    frame: usize,
) {
    for &(row, _) in headers {
        if let Some(line) = text.lines.get_mut(row) {
            animate_status(&mut line.spans, mode, frame);
        }
    }
}

pub(super) fn visible_call_headers(
    headers: &[(usize, FoldId)],
    calls: &[std::ops::Range<usize>],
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

pub(super) const DEFERRED_BEFORE: usize = usize::MAX;
pub(super) const DEFERRED_AFTER: usize = usize::MAX - 1;

#[derive(Clone, Copy)]
pub(super) struct DetailPages<'a> {
    pub(super) headers: &'a [(usize, FoldId)],
    pub(super) calls: &'a [std::ops::Range<usize>],
    pub(super) counts: &'a BTreeMap<usize, usize>,
    pub(super) height: usize,
}

struct DetailEdge {
    top: usize,
    id: usize,
    page: Option<usize>,
}

impl TranscriptFoldState {
    pub(super) fn at_tail(&self, counts: &BTreeMap<usize, usize>) -> bool {
        self.section
            .is_none_or(|s| s + 1 >= counts.get(&usize::MAX).copied().unwrap_or(1))
    }

    pub(super) fn pin_section(&mut self, counts: &BTreeMap<usize, usize>) {
        if self.workflow {
            return;
        }
        self.section
            .get_or_insert(counts.get(&usize::MAX).copied().unwrap_or(1) - 1);
    }

    pub(super) fn change_page(
        &mut self,
        headers: &[(usize, FoldId)],
        calls: &[std::ops::Range<usize>],
        counts: &BTreeMap<usize, usize>,
        rows: usize,
        viewport: std::ops::Range<usize>,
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
        let edge = |range: &std::ops::Range<usize>| {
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

    pub(super) fn page_top(
        &mut self,
        headers: &[(usize, FoldId)],
        calls: &[std::ops::Range<usize>],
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

    pub(super) fn workflow_edge(&mut self, end: bool) {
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
    pub(super) fn remember_row(&mut self, positions: &WorkflowRows, top: usize) {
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

    pub(super) fn position_workflow(
        &mut self,
        window: &tasks::WorkflowWindow,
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

    pub(super) fn toggle(&mut self, event_index: FoldId) {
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

    pub(super) fn is_expanded(&self, event_index: FoldId) -> bool {
        self.expanded.contains(&event_index)
    }

    pub(super) fn retain_from(&mut self, start: usize, previous: &[(usize, FoldId)]) {
        self.retain_from_with_pending(start, previous, None);
    }

    pub(super) fn retain_from_with_pending(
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

    pub(super) fn navigate(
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

    pub(super) fn new_output<'a>(
        &mut self,
        version: u64,
        paused: bool,
        below: impl ExactSizeIterator<Item = &'a [Span<'static>]>,
    ) -> bool {
        self.check_new_output(version, paused, below.len(), || {
            let mut hash = DefaultHasher::new();
            for row in below {
                hash_output_row(&mut hash, row);
            }
            hash.finish()
        })
    }

    pub(super) fn cached_new_output(&mut self, version: u64, paused: bool, below: &[u64]) -> bool {
        self.check_new_output(version, paused, below.len(), || {
            below.first().copied().unwrap_or_default()
        })
    }

    fn check_new_output(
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

    pub(super) fn signature(&self) -> u64 {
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

fn hash_output_row(hash: &mut DefaultHasher, row: &[Span<'static>]) {
    row.len().hash(hash);
    for span in row {
        let text = span.content.as_ref();
        // Animated spinner frames alone are not new content.
        if span.style.add_modifier.contains(Modifier::BOLD)
            && matches!(text, "◐" | "◓" | "◑" | "◒" | "-" | "\\" | "|" | "/")
        {
            continue;
        }
        text.split_once(" Running ")
            .map_or(text, |(_, tail)| tail)
            .hash(hash);
    }
}

// Hash from the tail once during layout so each possible viewport bottom
// has a signature for all the rows below it.
pub(super) fn transcript_suffix_signatures(text: &Text<'static>) -> Vec<u64> {
    let mut hash = DefaultHasher::new();
    let mut signatures = vec![0; text.lines.len()];
    for (line, signature) in text.lines.iter().zip(&mut signatures).rev() {
        hash_output_row(&mut hash, &line.spans);
        *signature = hash.finish();
    }
    signatures
}

#[test]
fn large_preview_cached_new_output_tracks_only_the_paused_suffix() {
    let original = transcript_suffix_signatures(&Text::from("first\nsecond\nlast"));
    let changed = transcript_suffix_signatures(&Text::from("above\nsecond\nlast"));
    let appended = transcript_suffix_signatures(&Text::from("above\nsecond\nlast\nnew"));
    let mut state = TranscriptFoldState::default();
    assert!(!state.cached_new_output(1, true, &original));
    assert!(!state.cached_new_output(1, true, &original[1..]));
    assert!(!state.cached_new_output(2, true, &changed[1..]));
    assert!(state.cached_new_output(3, true, &appended[1..]));
    assert!(!state.cached_new_output(3, true, &[]));
}

#[derive(Clone, Copy, Debug)]
pub(super) enum NewOutputTarget {
    Chat,
    Live,
    Artifact(usize),
}

impl TuiApp {
    pub(super) fn paint_new_output(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        target: NewOutputTarget,
    ) {
        if let Some(rect) = render_new_output(frame, area, self.icon_mode, self.palette) {
            self.layout.new_output_hits.push((rect, tab_id, target));
        }
    }
}

fn render_new_output(
    frame: &mut Frame<'_>,
    area: Rect,
    mode: IconMode,
    palette: ThemePalette,
) -> Option<Rect> {
    if area.is_empty() {
        return None;
    }
    let text = if mode == IconMode::Ascii {
        "v New output"
    } else {
        "↓ New output"
    };
    let width = area.width.min(display_width(text) as u16);
    let rect = Rect::new(area.right() - width, area.bottom() - 1, width, 1);
    frame.render_widget(
        Paragraph::new(text).style(
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::REVERSED),
        ),
        rect,
    );
    Some(rect)
}
#[derive(Debug, Clone)]
pub(super) struct SemanticTranscriptRender {
    pub(super) positions: WorkflowRows,
    pub(super) documents: Vec<(usize, MarkdownPreviewText)>,
    pub(super) call_lines: Vec<std::ops::Range<usize>>,
    pub(super) fold_lines: Vec<(FoldId, std::ops::Range<usize>)>,
    pub(super) messages: Vec<UserMessage>,
    pub(super) text: Text<'static>,
    pub(super) header_lines: Vec<(usize, FoldId)>,
    pub(super) has_running_commands: bool,
}

#[derive(Debug, Clone)]
pub(super) struct UserMessage {
    pub(super) lines: std::ops::Range<usize>,
    pub(super) indent: usize,
    pub(super) edge: Option<Span<'static>>,
}

impl SemanticTranscriptRender {
    pub(super) fn omit_waiting_cues(&mut self) {
        for m in self.messages.iter().rev() {
            if m.edge.is_some()
                && self.text.lines[m.lines.start]
                    .style
                    .add_modifier
                    .contains(Modifier::DIM)
            {
                self.positions.images.map(|row| {
                    row.saturating_sub(row.min(m.lines.end).saturating_sub(m.lines.start))
                });
                self.text.lines.drain(m.lines.clone());
            }
        }
    }

    pub(super) fn selectable_body(self, width: usize) -> SelectableTextBody {
        let mut builder = ExactTextBuilder::new(width);
        let mut lines = self.text.lines.into_iter();
        let mut start = 0;
        for message in self.messages {
            builder.push_block(lines.by_ref().take(message.lines.start - start), None);
            let block = lines.by_ref().take(message.lines.len());
            if let Some(edge) = message.edge {
                builder.push_exchange(block, edge);
            } else {
                builder.push_block(block, Some(message.indent));
            }
            start = message.lines.end;
        }
        builder.push_block(lines, None);
        let mut body = builder.finish();
        let mut images = self.positions.images;
        images.map(|line| {
            body.rows_for_exact_line(line)
                .first()
                .copied()
                .unwrap_or(body.rows.len())
        });
        body.image_slots = images;
        for (line, preview) in self.documents {
            body.attach_markdown(line, preview);
        }
        for range in self.call_lines {
            if let Some(&start) = body.rows_for_exact_line(range.start).first()
                && let Some(&end) = body.rows_for_exact_line(range.end - 1).last()
            {
                body.call_rows.push(start..end + 1);
            }
        }
        for (id, range) in self.fold_lines {
            if range.is_empty() {
                continue;
            }
            if let Some(&start) = body.rows_for_exact_line(range.start).first()
                && let Some(&end) = body.rows_for_exact_line(range.end - 1).last()
            {
                body.fold_rows.push((id, start..end + 1));
            }
        }
        body
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SemanticTranscriptRenderOptions<'a> {
    pub(super) direct_offsets: Option<&'a BTreeMap<Uuid, usize>>,
    pub(super) preceding_prompt: Option<&'a str>,
    pub(super) harness: Option<InteractiveHarness>,
    pub(super) viewport_width: Option<usize>,
    pub(super) agent_markdown: Option<MarkdownPreviewOptions>,
    pub(super) copy_markdown: bool,
    pub(super) icon_mode: IconMode,
    pub(super) animation_frame: usize,
}

pub(super) fn is_fork_boundary(event: &TranscriptEvent, boundary: &str) -> bool {
    matches!(event, TranscriptEvent::ToolOutput { method: Some(m), .. } if m == boundary)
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
    let mut rendered = render_blocks(
        events,
        &TranscriptFoldState::default(),
        ThemePalette::default(),
        SemanticTranscriptRenderOptions::default(),
        None,
    );
    rendered.omit_waiting_cues();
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
    render_semantic_at(events, fold_state, palette, options, |i| i)
}

pub(super) fn render_semantic_at(
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
    offset: impl Fn(usize) -> usize,
) -> SemanticTranscriptRender {
    render_blocks(events, fold_state, palette, options, Some(&offset))
}

pub(in crate::tui) fn resolved_questions(
    events: &[TranscriptEvent],
) -> std::collections::HashSet<&String> {
    events
        .iter()
        .filter_map(|event| match event {
            TranscriptEvent::ToolCall {
                method,
                item_id: Some(id),
                status: Some(state),
                ..
            } if method == crate::user_questions::EXCHANGE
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

fn render_blocks(
    events: &[TranscriptEvent],
    fold_state: &TranscriptFoldState,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
    offset: Option<&dyn Fn(usize) -> usize>,
) -> SemanticTranscriptRender {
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
            } => {
                method == codex_session::ACP_PLAN_QUESTION
                    || method == codex_session::PLAN_STREAM
                    || crate::codex_semantic::assistant_marker(event)
            }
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
    let mut lines = Vec::new();
    let mut header_lines = Vec::new();
    let mut call_lines = Vec::new();
    let mut fold_lines = Vec::new();
    let mut messages = Vec::new();
    let mut documents = Vec::new();
    let mut has_running_commands = false;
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
                has_running_commands |= render_activity(
                    &mut lines,
                    &mut header_lines,
                    &mut fold_lines,
                    &mut calls,
                    connected,
                    fold_state,
                    palette,
                    options,
                );
                for i in first..header_lines.len() {
                    let (start, id) = header_lines[i];
                    if matches!(id, FoldId::Call(_)) && fold_state.is_expanded(id) {
                        let end = header_lines.get(i + 1).map_or(lines.len(), |h| h.0);
                        call_lines.push(start..end);
                    }
                }
                continue;
            }
            ConversationBlock::Review { offset, event, .. } => {
                let id = FoldId::Call(offset);
                let mut body = events[event].body().lines();
                header_lines.push((lines.len(), id));
                lines.push(Line::styled(
                    body.next().unwrap_or_default().to_owned(),
                    Style::default().fg(palette.text),
                ));
                if fold_state.is_expanded(id) {
                    for detail in body {
                        lines.push(Line::styled(
                            format!("  {detail}"),
                            Style::default().fg(palette.muted),
                        ));
                    }
                }
                continue;
            }
            ConversationBlock::Message(i) => {
                if let Some(id) = crate::tui::image_history::reference(&events[i]) {
                    if let Some(&offset) = options.direct_offsets.and_then(|map| map.get(&id))
                        && offset > agent_bytes
                    {
                        pending_images
                            .push((offset - agent_bytes, positions.images.receipts.len()));
                    }
                    positions.images.receipts.push((lines.len(), id));
                    follows_comment = connected;
                    continue;
                }
                if last_prompt == Some(i) {
                    positions.images.live_start = lines.len();
                }
                if native_prompt_text(&events[i]).is_some() {
                    prompt = events[i].item_id();
                }
                captured_fields = structured.get(&i);
                if crate::codex_semantic::assistant_marker(&raw[i]) {
                    image_message = raw[i].item_id().map(str::to_owned);
                } else if matches!(&raw[i], TranscriptEvent::ToolOutput { method: Some(method), .. } if method == codex_session::PLAN_STREAM)
                {
                    image_message = raw[i].item_id().map(|turn| format!("plan-{turn}"));
                }
                message_offset = offset.filter(|_| fold_state.workflow).map(|f| f(i));
                if matches!(&events[i], TranscriptEvent::ToolCall { method, status: Some(status), .. } if method == crate::user_questions::EXCHANGE && status == "resolved")
                {
                    if !events[i].body().is_empty() {
                        if let Some(id) = message_offset {
                            positions.blocks.push((lines.len(), FoldId::Call(id)));
                        }
                        lines.push(Line::styled(
                            "Validation failed",
                            Style::default().fg(palette.error),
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
                    && method == crate::user_questions::EXCHANGE
                    && let Some(question) = params["question"].as_str()
                {
                    if matches!(status.as_deref(), Some("pending" | "interrupted"))
                        && params["retry"] == true
                    {
                        lines.push(Line::styled(
                            "Validation failed",
                            Style::default().fg(palette.error),
                        ));
                    }
                    if status.as_deref() == Some("pending")
                        && item_id.as_ref().is_some_and(|id| resolved.contains(id))
                    {
                        continue;
                    }
                    if !lines.is_empty() {
                        lines.push(Line::raw(""));
                    }
                    if let Some(id) = message_offset {
                        positions.blocks.push((lines.len(), FoldId::Call(id)));
                    }
                    let edge = Span::styled(
                        if options.icon_mode == IconMode::Ascii {
                            "| "
                        } else {
                            "│ "
                        },
                        Style::default().fg(palette.accent),
                    );
                    let mut push = |label: &'static str, text: &str, style: Style| {
                        let start = lines.len();
                        for (n, line) in text.split('\n').enumerate() {
                            let mut spans = Vec::new();
                            if n == 0 && !label.is_empty() {
                                spans.push(Span::styled(
                                    label,
                                    Style::default()
                                        .fg(palette.accent)
                                        .add_modifier(Modifier::BOLD),
                                ));
                            }
                            spans.push(Span::styled(
                                line.strip_suffix('\r').unwrap_or(line).to_owned(),
                                style,
                            ));
                            lines.push(Line::from(spans).style(style));
                        }
                        messages.push(UserMessage {
                            lines: start..lines.len(),
                            indent: 0,
                            edge: Some(edge.clone()),
                        });
                    };
                    let style = Style::default().fg(palette.text);
                    push("Model ", question, style);
                    if let Some(answer) = params["answer"].as_str() {
                        push(
                            "You ",
                            answer,
                            style.bg(user_message_background(palette.composer_bg)),
                        );
                    } else {
                        let cue = if fold_state.turn_ended
                            || last_prompt.is_some_and(|prompt| i < prompt)
                            || matches!(status.as_deref(), Some("unanswered" | "interrupted"))
                        {
                            "No answer recorded"
                        } else {
                            "Waiting for your answer"
                        };
                        push(
                            "",
                            cue,
                            Style::default()
                                .fg(palette.muted)
                                .add_modifier(Modifier::DIM),
                        );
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
                    header_lines.push((lines.len(), id));
                    lines.push(Line::styled(
                        format!("{} {title}", if expanded { "−" } else { "+" }),
                        Style::default().fg(palette.accent),
                    ));
                    if !expanded
                        && let Some(end) = events
                            .iter()
                            .position(|event| is_fork_boundary(event, "forgra/fork-end"))
                    {
                        for block in blocks.by_ref() {
                            if matches!(block, ConversationBlock::Message(i) if i==end) {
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
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        if let Some(id) = message_offset {
            positions.blocks.push((lines.len(), FoldId::Call(id)));
        }
        if let Some(marker) = codex_session_user_marker(event, options.icon_mode) {
            if !messages.is_empty() && positions.images.answer_end.is_none() {
                positions.images.answer_end = Some(lines.len().saturating_sub(1));
            }
            messages.push(push_user_message(
                &mut lines,
                marker.marker,
                Style::default().fg(marker.tone.foreground(palette)),
                marker.status_prefix,
                marker.body,
                palette,
                false,
            ));
            continue;
        }
        if let Some(body) = harness_answer_quote_body(event) {
            messages.push(push_user_message(
                &mut lines,
                "> ",
                Style::default().fg(palette.text),
                None,
                body.strip_suffix('\n').unwrap_or(body),
                palette,
                true,
            ));
            continue;
        }
        if let Some(body) = semantic_overflow_marker_body(event) {
            push_semantic_overflow_marker_lines(&mut lines, body, palette);
            continue;
        }
        if let Some(body) = context_compaction_notice_body(event) {
            push_context_compaction_notice_lines(&mut lines, body, palette, options);
            continue;
        }
        if let Some(body) = structured_stdout_body(event) {
            let start = lines.len();
            // A log can resemble a structured answer. Keep the human-readable
            // summary, but only assistant messages may initiate image reads.
            push_agent_body_lines_with_options(
                &mut documents,
                &mut lines,
                &body,
                Style::default().fg(palette.text),
                palette,
                options,
            );
            follows_comment = lines[start..].iter().any(|line| !line_is_empty(line));
            continue;
        }
        if offset.is_some() && !matches!(event, TranscriptEvent::Agent { .. }) {
            let (method, name) = labels(event);
            let label = if name.is_empty() { method } else { name };
            let style = Style::default().fg(if name == "error" {
                palette.error
            } else {
                palette.warning
            });
            if let TranscriptEvent::ToolCall { params, .. } = event {
                lines.push(Line::styled(format!("{label} {params}"), style));
            }
            if event.body().is_empty() && matches!(event, TranscriptEvent::ToolOutput { .. }) {
                lines.push(Line::styled(label.to_owned(), style));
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
                                lines.push(Line::styled(
                                    format!("Retrying: {message}"),
                                    Style::default().fg(palette.warning),
                                ));
                            } else {
                                push_body_lines(&mut lines, &record.to_string(), style);
                            }
                        }
                        continue;
                    }
                }
                push_body_lines(&mut lines, event.body(), style);
            }
            continue;
        }
        match event {
            TranscriptEvent::Agent { body } => {
                let start = lines.len();
                let first = documents.len();
                if options.copy_markdown {
                    positions.images.copy_embeds(body);
                }
                // ACP may retain a sensitive or unfinished line across a direct
                // image. Its saved offset counts redacted UTF-8 bytes, including
                // chunks that were already emitted before the receipt.
                let mut cursor = 0;
                let mut push = |text: &str| {
                    push_human_body_lines_with_options(
                        &mut documents,
                        &mut lines,
                        text,
                        Style::default().fg(palette.text),
                        palette,
                        options,
                        captured_fields,
                    );
                    lines.len()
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
                positions.images.collect_message(
                    &documents[first..],
                    image_message.as_deref(),
                    generation,
                    lines.len(),
                );
                follows_comment = lines[start..].iter().any(|line| !line_is_empty(line));
            }
            TranscriptEvent::ToolCall { params, body, .. } => {
                push_tool_header(&mut lines, event, palette);
                push_json_params(&mut lines, params, palette);
                push_body_lines(&mut lines, body, Style::default().fg(palette.text));
            }
            TranscriptEvent::ToolOutput { body, .. } => {
                push_tool_header(&mut lines, event, palette);
                push_body_lines(&mut lines, body, Style::default().fg(palette.text));
            }
        }
    }
    if lines.is_empty() {
        lines.push(Line::raw(""));
    }
    if fold_state.workflow {
        positions.blocks.extend(header_lines.iter().copied());
    }
    positions.images.answer_end.get_or_insert(lines.len());
    SemanticTranscriptRender {
        positions,
        documents,
        call_lines,
        fold_lines,
        text: Text::from(lines),
        messages,
        header_lines,
        has_running_commands,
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
    fn foreground(self, palette: ThemePalette) -> Color {
        match self {
            Self::Prompt | Self::SteerAccepted => palette.accent,
            Self::SteerMuted => palette.muted,
            Self::SteerWarning => palette.warning,
            Self::SteerError => palette.error,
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
        Some(crate::acp::chat_host::OPENCODE_BACKGROUND_INJECTED_NAME) => Some(body),
        Some("Background") => {
            if let Some(rest) = body.strip_prefix("You (injected): ") {
                Some(crate::acp::chat_host::injected_background_body(rest))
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

pub(super) fn is_opencode_injected_background_event(event: &TranscriptEvent) -> bool {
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
    (method == super::codex_session::MUSE_STEERED_PROMPT_METHOD).then(|| {
        body.strip_prefix("**Steered into a Muse background turn**\n\n")
            .unwrap_or(body)
    })
}

pub(super) fn is_muse_steered_prompt_event(event: &TranscriptEvent) -> bool {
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
        if name == Some(super::codex_session::steering::ACCEPTED_CORRECTION) {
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

fn push_user_message(
    lines: &mut Vec<Line<'static>>,
    marker: &'static str,
    marker_style: Style,
    status_prefix: Option<&str>,
    body: &str,
    palette: ThemePalette,
    quoted: bool,
) -> UserMessage {
    let start = lines.len();
    let text = Style::default().fg(palette.text);
    let bg = user_message_background(palette.composer_bg);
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
        if lines.len() == start {
            spans.push(Span::styled(marker, marker_style));
            if let Some(prefix) = status_prefix {
                spans.push(Span::styled(prefix.to_owned(), marker_style));
            }
        }
        spans.push(Span::styled(line.to_owned(), text));
        lines.push(Line::from(spans).style(Style::default().bg(bg)));
    }
    UserMessage {
        lines: start..lines.len(),
        indent: display_width(marker),
        edge: None,
    }
}

pub(super) fn user_message_background(base: Color) -> Color {
    let lift = |channel: u8| channel.saturating_add(((255 - channel) / 20).max(1));
    match super::diff_view::color_rgb(base) {
        Some((r, g, b)) => Color::Rgb(lift(r), lift(g), lift(b)),
        None => base,
    }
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

pub(super) fn context_compaction_notice_body(event: &TranscriptEvent) -> Option<&str> {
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

fn push_context_compaction_notice_lines(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) {
    let Some(width) = options.viewport_width else {
        push_body_lines(
            lines,
            body.strip_suffix('\n').unwrap_or(body),
            Style::default().fg(palette.muted),
        );
        return;
    };
    let label = "Context compacted";
    let accent = Style::default().fg(palette.accent);
    let bold = accent.add_modifier(Modifier::BOLD);
    if width < display_width(label) {
        for word in label.split_ascii_whitespace() {
            for mut row in soft_wrap_line(&Line::styled(word, bold), width.max(1) as u16) {
                let padding = width.saturating_sub(row.width()) / 2;
                row.spans
                    .insert(0, Span::styled(" ".repeat(padding), accent));
                lines.push(row);
            }
        }
        return;
    }
    let spare = width - display_width(label);
    let left = spare / 2;
    if spare < 4 {
        lines.push(Line::from(vec![
            Span::styled(" ".repeat(left), accent),
            Span::styled(label, bold),
        ]));
        return;
    }
    let rule = if options.icon_mode == IconMode::Ascii {
        "-"
    } else {
        "─"
    };
    lines.push(Line::from(vec![
        Span::styled(format!("{} ", rule.repeat(left - 1)), accent),
        Span::styled(label, bold),
        Span::styled(format!(" {}", rule.repeat(spare - left - 1)), accent),
    ]));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandLifecycle {
    Unknown,
    Running,
    Successful,
    Failed,
}

fn command_lifecycle(status: Option<&str>) -> CommandLifecycle {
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

mod activity;
use activity::*;
pub(super) use activity::{
    ActivityIndex, GroupSummary, expanded_records, folded_tool_updates, hidden_initialization,
    is_message as transcript_message, record_owners, workflow_groups,
};

fn command_failure_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "x",
        IconMode::Unicode => "✗",
        IconMode::Nerd => tui_failure_status_icon(mode),
    }
}

fn push_indented_body_lines(lines: &mut Vec<Line<'static>>, body: &str, style: Style) {
    let body = normalize_codex_shell_wrapper_lines(body);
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

fn push_tool_header(
    lines: &mut Vec<Line<'static>>,
    event: &TranscriptEvent,
    palette: ThemePalette,
) {
    let marker = "- ";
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
    if let Some(command) = event.command() {
        push_body_lines(lines, command, Style::default().fg(palette.text));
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
            && crate::codex_semantic::assistant_marker(event)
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

fn push_human_body_lines_with_options(
    documents: &mut Vec<(usize, MarkdownPreviewText)>,
    lines: &mut Vec<Line<'static>>,
    body: &str,
    style: Style,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
    captured: Option<&CapturedFields<'_>>,
) {
    if options.agent_markdown.is_none() && !options.copy_markdown {
        push_human_body_lines(lines, body, style);
        return;
    }
    if let Some(fields) = image_fields(body, captured) {
        for line in fields {
            match line {
                JsonLine::Prose(field) => push_agent_body_lines_with_options(
                    documents, lines, &field, style, palette, options,
                ),
                JsonLine::Literal(text) => lines.push(Line::styled(text, style)),
            }
        }
        return;
    }
    match structured_transcript_body(body) {
        Some(StructuredTranscriptBody::Known(body)) => {
            push_agent_body_lines_with_options(documents, lines, &body, style, palette, options);
        }
        Some(StructuredTranscriptBody::UnknownJson) => push_body_lines(lines, body, style),
        None => push_agent_body_lines_with_options(documents, lines, body, style, palette, options),
    }
}

fn push_agent_body_lines_with_options(
    documents: &mut Vec<(usize, MarkdownPreviewText)>,
    lines: &mut Vec<Line<'static>>,
    body: &str,
    style: Style,
    palette: ThemePalette,
    options: SemanticTranscriptRenderOptions,
) {
    if options.copy_markdown {
        // Background transcript export preserves source without rendering large documents.
        lines.extend(body.split('\n').map(|s| Line::raw(s.to_owned())));
        return;
    }
    let Some(markdown_options) = options.agent_markdown else {
        push_agent_body_lines(lines, &normalize_codex_shell_wrapper_lines(body), style);
        return;
    };
    let mut preview = assistant_preview(body, palette, markdown_options);
    let start = preview
        .text
        .lines
        .iter()
        .take_while(|l| line_is_empty(l))
        .count();
    let Some(last) = preview.text.lines.iter().rposition(|l| !line_is_empty(l)) else {
        return;
    };
    preview.layout = preview.layout.drain(start..=last).collect();
    preview.line_source_spans = preview.line_source_spans.drain(start..=last).collect();
    let base = lines.len();
    lines.extend(preview.text.lines.drain(start..=last));
    preview.text = Text::default();
    documents.push((base, preview));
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
            vec!["> selected answer", "with notes"]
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
    fn context_compaction_dividers_reflow_and_copy_only_confirmed_events() {
        let palette = ThemePalette::default();
        let events = [
            TranscriptEvent::agent("Context compacted"),
            TranscriptEvent::context_compaction(),
            TranscriptEvent::context_compaction(),
        ];
        for (icon_mode, width, expected) in [
            (IconMode::Unicode, 23, "── Context compacted ──"),
            (IconMode::Nerd, 24, "── Context compacted ───"),
            (IconMode::Ascii, 21, "- Context compacted -"),
            (IconMode::Ascii, 19, " Context compacted"),
            (IconMode::Unicode, 17, "Context compacted"),
        ] {
            let render = render_semantic_transcript_with_options(
                &events,
                &Default::default(),
                palette,
                SemanticTranscriptRenderOptions {
                    viewport_width: Some(width),
                    icon_mode,
                    ..Default::default()
                },
            );
            let lines = &render.text.lines;
            assert_eq!(lines[0].to_string(), "Context compacted");
            let dividers: Vec<_> = lines
                .iter()
                .skip(1)
                .filter(|line| line.width() > 0)
                .collect();
            assert_eq!(dividers.len(), 2);
            for line in dividers {
                assert_eq!(line.to_string(), expected);
                for span in &line.spans {
                    assert_eq!(span.style.fg, Some(palette.accent));
                    assert_eq!(
                        span.style.add_modifier.contains(Modifier::BOLD),
                        span.content == "Context compacted"
                    );
                }
            }
            let body = SelectableTextBody::from_exact_text(render.text, width);
            let (anchor, focus) = body.select_all_positions().unwrap();
            let copied = body
                .selected_text(SelectableTextRange { anchor, focus })
                .unwrap();
            assert!(copied.ends_with(expected), "{copied}");
        }
    }

    #[test]
    fn context_compaction_tool_name_alone_is_ordinary_output() {
        for method in ["tool_call_update", "output"] {
            let event = TranscriptEvent::tool_output(
                Some(method.to_owned()),
                Some(TRANSCRIPT_CONTEXT_COMPACTION_NAME.to_owned()),
                "actual output",
            );
            let mut folds = TranscriptFoldState::default();
            folds.toggle(FoldId::Group(0));
            folds.toggle(FoldId::Call(0));
            let render = render_semantic_transcript_with_options(
                &[event],
                &folds,
                ThemePalette::default(),
                SemanticTranscriptRenderOptions {
                    viewport_width: Some(60),
                    ..Default::default()
                },
            );
            let text = line_strings(&render.text).join("\n");
            assert!(text.contains("actual output"), "{text}");
            assert!(!text.contains("Context compacted"), "{text}");
        }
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

        assert!(folded_lines.join(" ").contains("command_approval"));
        assert_eq!(folded_lines.last().unwrap(), "  ▸ 1 command");
        assert_eq!(folded.header_lines[0].1, FoldId::Group(1));
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(1));
        folds.toggle(FoldId::Call(1));
        let expanded = render_semantic_transcript(&events, &folds, palette);
        let text = line_strings(&expanded.text).join("\n");
        assert!(text.contains("✓ $ cargo test"));
        assert!(text.contains("params:"));
        assert!(text.contains("ok"));
    }

    #[test]
    fn muse_shell_events_survive_reload_and_show_command_once() {
        // The exact event shape the Muse adapter now emits for a shell tool:
        // an empty running body and output-only completion, with the exact
        // command carried in metadata on both records.
        let events = vec![
            TranscriptEvent::tool_call(
                "item/started",
                Some("powershell".to_owned()),
                json!(null),
                "",
            )
            .with_item_id(Some("tool-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("inProgress".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("powershell".to_owned()),
                "test ok\n",
            )
            .with_item_id(Some("tool-1".to_owned()))
            .with_command(Some("cargo test".to_owned()))
            .with_status(Some("completed".to_owned())),
        ];
        let mut stored = String::new();
        for event in &events {
            stored.push_str(&crate::artifacts::encode_transcript_event(event).unwrap());
        }
        let decoded = crate::artifacts::decode_transcript_events(&stored)
            .unwrap()
            .unwrap();
        assert_eq!(decoded, events);

        for harness in [None, Some(InteractiveHarness::Muse)] {
            let options = SemanticTranscriptRenderOptions {
                harness,
                ..Default::default()
            };
            let folded = render_semantic_transcript_with_options(
                &decoded,
                &TranscriptFoldState::default(),
                ThemePalette::default(),
                options,
            );
            let header = folded.header_lines[0].1;
            let mut folds = TranscriptFoldState::default();
            folds.toggle(header);
            folds.toggle(FoldId::Call(header.offset()));
            let expanded = render_semantic_transcript_with_options(
                &decoded,
                &folds,
                ThemePalette::default(),
                options,
            );
            let text = line_strings(&expanded.text).join("\n");
            // One grouped command header, with the output beneath it. The
            // expanded details repeat the recorded command as their title,
            // matching every other command event's existing presentation.
            assert_eq!(text.matches("$ cargo test").count(), 1, "{text}");
            assert!(text.contains("test ok"), "{text}");
            assert!(
                text.find("$ cargo test").unwrap() < text.find("test ok").unwrap(),
                "{text}"
            );
            assert!(!text.contains("Running powershell"), "{text}");
            assert!(!text.contains("powershell - test ok"), "{text}");
        }
    }

    #[test]
    fn older_muse_tool_records_load_and_render_unchanged() {
        let events = vec![
            TranscriptEvent::tool_call(
                "item/started",
                Some("powershell".to_owned()),
                json!(null),
                "Running powershell",
            )
            .with_item_id(Some("tool-1".to_owned()))
            .with_status(Some("inProgress".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("powershell".to_owned()),
                "powershell - test ok\n",
            )
            .with_item_id(Some("tool-1".to_owned()))
            .with_status(Some("completed".to_owned())),
        ];
        let mut stored = String::new();
        for event in &events {
            stored.push_str(&crate::artifacts::encode_transcript_event(event).unwrap());
        }
        let decoded = crate::artifacts::decode_transcript_events(&stored)
            .unwrap()
            .unwrap();
        assert_eq!(decoded, events);

        let text = fully_expanded_semantic_transcript_text(&decoded);
        assert!(text.contains("Running powershell"), "{text}");
        assert!(text.contains("powershell - test ok"), "{text}");
    }

    #[test]
    fn muse_multiline_command_survives_reload_in_expanded_details() {
        let command = "cargo test\ncargo clippy";
        let events = vec![
            TranscriptEvent::tool_call("item/started", Some("bash".to_owned()), json!(null), "")
                .with_item_id(Some("tool-1".to_owned()))
                .with_command(Some(command.to_owned()))
                .with_status(Some("inProgress".to_owned())),
            TranscriptEvent::tool_output(
                Some("item/completed".to_owned()),
                Some("bash".to_owned()),
                "ok\n",
            )
            .with_item_id(Some("tool-1".to_owned()))
            .with_command(Some(command.to_owned()))
            .with_status(Some("completed".to_owned())),
        ];
        let mut stored = String::new();
        for event in &events {
            stored.push_str(&crate::artifacts::encode_transcript_event(event).unwrap());
        }
        let decoded = crate::artifacts::decode_transcript_events(&stored)
            .unwrap()
            .unwrap();
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let expanded = render_semantic_transcript(&decoded, &folds, ThemePalette::default());
        let text = line_strings(&expanded.text).join("\n");
        assert!(text.contains("$ cargo test"), "{text}");
        assert!(text.contains("cargo clippy"), "{text}");
        assert!(text.contains("ok"), "{text}");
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
        fold_state.toggle(FoldId::Group(0));
        fold_state.toggle(FoldId::Call(0));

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
            TranscriptEvent::tool_output(Some("item/started".into()), Some("command".into()), "")
                .with_command(Some("cargo test".into()))
                .with_status(Some("started".into())),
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

        assert_eq!(folded.header_lines.len(), 1);
        assert!(line_strings(&folded.text).join(" ").contains("1 command"));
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

        let mut state = TranscriptFoldState::default();
        state.toggle(FoldId::Group(0));
        let render = render_semantic_transcript(&events, &state, ThemePalette::default());
        let lines = line_strings(&render.text);
        let command_lines = lines
            .iter()
            .filter(|line| line.contains("$ "))
            .cloned()
            .collect::<Vec<_>>();

        assert_eq!(command_lines.len(), 2);
        assert!(command_lines[0].contains("$ cargo test"));
        assert!(command_lines[1].contains("$ cargo clippy"));
        assert_eq!(lines[0], "  ▾ 2 commands");
        assert_eq!(
            render.header_lines,
            vec![
                (0, FoldId::Group(0)),
                (1, FoldId::Call(0)),
                (2, FoldId::Call(1))
            ]
        );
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

        assert!(plain.contains("Heading"));
        assert!(plain.contains("• bold item"));
        assert!(!plain.contains("**bold**"));
        assert!(plain.contains("A    │ B"));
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

        assert_eq!(line_strings(&render.text), vec!["before", "", "Heading"]);
    }

    #[test]
    fn successful_command_summary_omits_exit_status() {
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

        assert_eq!(lines.last().unwrap(), "  ▸ 1 command");
        assert!(!lines.join(" ").contains("exit 0"));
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

        assert_eq!(lines, vec!["  ▸ 1 read"]);
    }

    #[test]
    fn folded_command_updates_preserve_live_and_saved_agent_text() {
        const SENTENCE: &str =
            "The first 119 cases passed. The run has reached the Kerberos sample cases.";
        let command = |method: &str, body: &str| {
            TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), body)
                .with_item_id(Some("run".into()))
                .with_command(Some("cargo test".into()))
        };
        let events = [
            command("item/started", ""),
            TranscriptEvent::agent("The first 119 cases passed."),
            command("item/commandExecution/outputDelta", "part"),
            TranscriptEvent::agent(" The run has reached the Ker"),
            command("item/commandExecution/outputDelta", "ial"),
            command("item/commandExecution/outputDelta", " output"),
            TranscriptEvent::agent("ber"),
            command("item/completed", "\n").with_status(Some("exit 0".into())),
            TranscriptEvent::agent("os sample cases."),
        ];
        let encoded: String = events
            .iter()
            .map(|event| crate::artifacts::encode_transcript_event(event).unwrap())
            .collect();
        let saved = crate::artifacts::decode_transcript_events(&encoded)
            .unwrap()
            .unwrap();
        for source in [&events[..], &saved[..]] {
            for width in [73, 74, 120] {
                for markdown in [false, true] {
                    let render = render_semantic_transcript_with_options(
                        source,
                        &Default::default(),
                        Default::default(),
                        SemanticTranscriptRenderOptions {
                            agent_markdown: markdown.then_some(MarkdownPreviewOptions {
                                max_width: Some(width),
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                    );
                    let lines = line_strings(&render.text);
                    assert_eq!(lines[1], "");
                    assert_eq!(lines[2..].concat(), SENTENCE);
                    let body = render.selectable_body(width);
                    assert_eq!(body.rows.len(), if width == 73 { 4 } else { 3 });
                    let (anchor, focus) = body.select_all_positions().unwrap();
                    let copied = body
                        .selected_text(SelectableTextRange { anchor, focus })
                        .unwrap();
                    assert!(copied.ends_with(SENTENCE), "{copied}");
                }
            }
        }
        let mut state = TranscriptFoldState::default();
        state.toggle(FoldId::Group(0));
        state.toggle(FoldId::Call(0));
        let expanded = render_semantic_transcript(&events, &state, Default::default());
        let text = line_strings(&expanded.text).join("\n");
        assert!(
            text.contains("partial output") && text.ends_with(SENTENCE),
            "{text}"
        );
        assert!(!fully_expanded_semantic_transcript_text(&events).contains(SENTENCE));
    }

    #[test]
    fn folded_updates_preserve_markdown_and_message_boundaries() {
        let tool = |method: &str| {
            TranscriptEvent::tool_output(Some(method.into()), None, "")
                .with_item_id(Some("a".into()))
        };
        let render = |events: &[TranscriptEvent]| {
            render_semantic_transcript_with_options(
                events,
                &Default::default(),
                Default::default(),
                SemanticTranscriptRenderOptions {
                    agent_markdown: Some(Default::default()),
                    ..Default::default()
                },
            )
            .text
        };
        let start = tool("item/started");
        let update = tool("item/commandExecution/outputDelta");
        assert_eq!(
            render(&[
                start.clone(),
                TranscriptEvent::agent("**Ker"),
                update.clone(),
                TranscriptEvent::agent("beros**\n\nNext paragraph"),
            ]),
            render(&[
                start.clone(),
                update.clone(),
                TranscriptEvent::agent("**Kerberos**\n\nNext paragraph"),
            ])
        );
        for boundary in [
            None,
            Some(tool("warning")),
            Some(tool("item/commandExecution/requestApproval")),
            Some(tool("turn/completed")),
            Some(codex_session_prompt_marker_event(2, "Next turn").unwrap()),
            Some(tool("item/started").with_item_id(Some("b".into()))),
        ] {
            let mut events = vec![start.clone(), TranscriptEvent::agent("before")];
            if let Some(message) = boundary {
                events.extend([update.clone(), message, update.clone()]);
            }
            events.push(TranscriptEvent::agent("after"));
            let lines = line_strings(&render(&events));
            assert!(lines.iter().any(|line| line == "before"), "{lines:?}");
            assert_eq!(lines.last().unwrap(), "after");
        }
    }

    #[test]
    fn activity_preserves_turn_boundaries_snapshots_and_notices() {
        let tool = |method: &str, id: &str, status: &str, body: &str| {
            TranscriptEvent::tool_output(Some(method.into()), None, body)
                .with_item_id(Some(id.into()))
                .with_status(Some(status.into()))
        };
        let events = vec![
            TranscriptEvent::agent("Investigating"),
            TranscriptEvent::tool_output(Some("initialize".into()), None, "routine initialization"),
            tool("acp/tool", "a", "pending", "partial"),
            tool("item/fileChange/outputDelta", "b", "completed", "edit"),
            TranscriptEvent::agent("Checking"),
            tool("acp/tool", "a", "completed", "complete"),
            tool("acp/tool", "a", "completed", "complete"),
            tool("acp/tool", "c", "failed", "bad"),
            tool("acp/tool", "d", "completed", "retry ok"),
            TranscriptEvent::tool_output(Some("acp/recovery".into()), None, "Recovering"),
            TranscriptEvent::tool_output(Some("acp/steer".into()), None, "Please continue"),
            codex_session_prompt_marker_event(2, "Next turn").unwrap(),
            tool("acp/tool", "a", "completed", "different turn"),
        ];
        let mut state = TranscriptFoldState::default();
        let render = render_semantic_transcript(&events, &state, ThemePalette::default());
        let text = line_strings(&render.text).join("\n");
        assert!(
            text.contains("Investigating\n└ ▸ 1 edit · 1 tool\n\nChecking\n└ ▸ 2 tools · 1 failed"),
            "{text}"
        );
        assert!(
            text.contains("Recovering")
                && text.contains("Please continue")
                && text.contains("Next turn")
        );
        assert!(!text.contains("initialization") && !render.has_running_commands);
        assert_eq!(render.header_lines.len(), 3);
        state.toggle(FoldId::Group(2));
        state.toggle(FoldId::Call(2));
        let expanded = render_semantic_transcript(&events, &state, ThemePalette::default());
        let text = line_strings(&expanded.text).join("\n");
        assert_eq!(text.matches("complete").count(), 1);
        assert!(!text.contains("partial") && !text.contains("different turn"));
        assert!(fully_expanded_semantic_transcript_text(&events).contains("different turn"));
    }

    #[test]
    fn transcript_preserves_notices_commands_and_interrupted_activity() {
        let events = [
            TranscriptEvent::tool_output(Some("item/started".into()), Some("command".into()), "")
                .with_command(Some("cargo check".into()))
                .with_status(Some("running".into())),
            TranscriptEvent::tool_output(
                Some("warning".into()),
                None,
                "first warning\nsecond warning",
            ),
            TranscriptEvent::tool_output(
                Some("error".into()),
                Some("error".into()),
                r#"{"willRetry":true,"error":{"message":"Rate limit"}}"#,
            ),
            codex_session_prompt_marker_event(2, "continue").unwrap(),
        ];
        let mut folds = TranscriptFoldState::default();
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
        let folds = folds.into_saved(&events, 0, &events, &[100, 200, 300, 400]);
        assert!(folds.is_expanded(FoldId::Group(100)));
        assert!(folds.is_expanded(FoldId::Call(100)));
        let render = render_semantic_at(
            &events,
            &folds,
            ThemePalette::default(),
            Default::default(),
            |i| 100 * (i + 1),
        );
        let text = line_strings(&render.text).join("\n");
        assert!(
            text.contains("1 failed") && !render.has_running_commands,
            "{text}"
        );
        assert!(text.contains("first warning") && text.contains("second warning"));
        assert!(text.contains("Retrying: Rate limit") && !text.contains("willRetry"));
        assert!(fully_expanded_semantic_transcript_text(&events).contains("cargo check"));
        let body = SelectableTextBody::from_exact_text(render.text, 80);
        assert!(
            body.rows[1]
                .spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::REVERSED))
        );
    }

    #[test]
    fn transcript_reflow_keeps_selected_text_and_ignores_updates_above_reader() {
        let old = SelectableTextBody::from_exact_text(
            Text::from("command\noutput\nreading this sentence"),
            30,
        );
        let new = SelectableTextBody::from_exact_text(
            Text::from("command\noutput\nmore output\nreading this sentence"),
            10,
        );
        let position = |column| {
            new.remap_position(&old, SelectableTextPosition { row: 2, column })
                .unwrap()
        };
        assert_eq!(
            new.selected_text(SelectableTextRange {
                anchor: position(8),
                focus: position(12)
            })
            .as_deref(),
            Some("this"),
        );
        let mut state = TranscriptFoldState::default();
        let rows = [Line::raw("below"), Line::raw("more")];
        let below = |len: usize| rows[..len].iter().map(|line| line.spans.as_slice());
        assert!(!state.new_output(1, true, below(1)));
        assert!(!state.new_output(2, true, below(1)));
        assert!(state.new_output(3, true, below(2)));
        assert!(!state.new_output(3, false, below(0)));
    }

    #[test]
    fn intervening_messages_leave_activity_unconnected() {
        for message in [
            codex_session_prompt_marker_event(1, "Continue").unwrap(),
            TranscriptEvent::tool_call("item/requestApproval", None, json!({}), ""),
            TranscriptEvent::tool_output(Some("warning".into()), None, "Warning"),
            TranscriptEvent::context_compaction(),
            TranscriptEvent::agent("  "),
            TranscriptEvent::agent(r#"{"summary":" "}"#),
            TranscriptEvent::tool_output(
                Some("workflow/stdout".into()),
                None,
                r#"{"summary":"[ref]: https://example.com"}"#,
            ),
        ] {
            let events = [
                TranscriptEvent::agent("Checking"),
                message,
                TranscriptEvent::tool_output(Some("search".into()), None, "result"),
            ];
            let render = render_semantic_transcript_with_options(
                &events,
                &Default::default(),
                Default::default(),
                SemanticTranscriptRenderOptions {
                    agent_markdown: Some(MarkdownPreviewOptions {
                        max_width: Some(80),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
            assert_eq!(line_strings(&render.text).last().unwrap(), "  ▸ 1 search");
        }
    }

    #[test]
    fn structured_comments_connect_mixed_activity_across_modes_and_themes() {
        let events = [
            TranscriptEvent::tool_output(
                Some("workflow/stdout".into()),
                None,
                r#"{"summary":"Checking"}"#,
            ),
            TranscriptEvent::tool_output(Some("read_file".into()), None, "contents"),
            TranscriptEvent::tool_output(Some("search".into()), None, "failed")
                .with_status(Some("failed".into())),
        ];
        for (mode, closed, open, sep) in [
            (IconMode::Ascii, "\\ >", "\\ v", " | "),
            (IconMode::Unicode, "└ ▸", "└ ▾", " · "),
            (IconMode::Nerd, "└ ▸", "└ ▾", " · "),
        ] {
            for (palette, color) in [
                (ThemePalette::default(), Color::DarkGray),
                (ThemePalette::dark(), Color::DarkGray),
                (ThemePalette::light(), Color::DarkGray),
                (ThemePalette::high_contrast(), Color::White),
            ] {
                let mut folds = TranscriptFoldState::default();
                for prefix in [closed, open] {
                    let render = render_semantic_transcript_with_options(
                        &events,
                        &folds,
                        palette,
                        SemanticTranscriptRenderOptions {
                            icon_mode: mode,
                            ..Default::default()
                        },
                    );
                    let line = &render.text.lines[1];
                    assert_eq!(
                        line.to_string(),
                        format!("{prefix} 1 read{sep}1 search{sep}1 failed")
                    );
                    assert_eq!(line.spans[0].style.fg, Some(color));
                    let failure = span_style(line, "1 failed").unwrap();
                    assert_eq!(failure.fg, Some(palette.error));
                    assert!(failure.add_modifier.contains(Modifier::BOLD));
                    folds.toggle(FoldId::Group(1));
                }
            }
        }
    }

    #[test]
    fn running_names_follow_active_calls_and_preserve_summary_styles() {
        let command = |id: &str, cmd: &str, status: &str| {
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".into()),
                Some("command".into()),
                "",
            )
            .with_item_id(Some(id.into()))
            .with_command(Some(cmd.into()))
            .with_status(Some(status.into()))
        };
        let mut events = vec![
            command(
                "a",
                "bash -lc 'git status && cargo test && echo ok'",
                "running",
            ),
            command(
                "b",
                r#""C:\Program Files\Tools\check.exe" "x && y""#,
                "running",
            ),
        ];
        let palette = ThemePalette {
            activity_summary: Color::Indexed(42),
            ..ThemePalette::default()
        };
        let render = |events: &[TranscriptEvent], icon_mode, viewport_width, animation_frame| {
            render_semantic_transcript_with_options(
                events,
                &TranscriptFoldState::default(),
                palette,
                SemanticTranscriptRenderOptions {
                    icon_mode,
                    viewport_width: Some(viewport_width),
                    animation_frame,
                    ..Default::default()
                },
            )
        };
        let concurrent = [
            command("a", "git && cargo", "running"),
            command("b", "rg", "running"),
        ];
        for (width, expected) in [(43, "git…, rg"), (60, "git → cargo, rg")] {
            let row = &render(&concurrent, IconMode::Unicode, width, 0).text.lines[0];
            assert!(row.to_string().contains(expected), "{row}");
        }
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let row = &render(&events, mode, 90, 0).text.lines[0];
            let names = if mode == IconMode::Ascii {
                "git -> cargo..., check.exe"
            } else {
                "git → cargo…, check.exe"
            };
            assert!(row.to_string().contains(names), "{row}");
            for label in ["Running 2 tools", names] {
                let span = row
                    .spans
                    .iter()
                    .find(|s| s.content.contains(label))
                    .unwrap();
                assert_eq!(span.style.fg, Some(palette.accent));
                assert!(span.style.add_modifier.contains(Modifier::BOLD));
            }
            assert_eq!(
                row.spans.last().unwrap().style.fg,
                Some(palette.activity_summary)
            );
            for width in [1, 9, 90] {
                let mut state = TranscriptFoldState::default();
                for frame in 0..4 {
                    let view = render(&events, mode, width, frame);
                    assert!(!state.new_output(
                        frame as u64,
                        true,
                        view.text.lines.iter().map(|l| l.spans.as_slice())
                    ));
                }
            }
        }
        events.push(command("a", "git", "exit 1"));
        let view = render(&events, IconMode::Unicode, 90, 0);
        assert!(
            view.text.lines[0]
                .to_string()
                .contains("Running a command · check.exe · 2 commands · 1 failed")
        );
        events.push(command("b", "check.exe", "exit 0"));
        let view = render(&events, IconMode::Unicode, 90, 0);
        assert!(!view.has_running_commands);
        assert!(!view.text.lines[0].to_string().contains("Running"));
    }

    #[test]
    fn concurrent_tools_use_categories_when_no_executable_is_recorded() {
        let events = ["command", "search", "edit_file", "read_file"].map(|name| {
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some(name.into()), "")
                .with_item_id(Some(name.into()))
                .with_status(Some("running".into()))
        });
        for n in 1..=4 {
            let view =
                render_semantic_transcript(&events[..n], &Default::default(), Default::default());
            let row = view.text.lines[0].to_string();
            if n == 1 {
                assert!(row.contains("Running a command · 1 command"), "{row}");
            } else if n == 4 {
                assert!(
                    row.contains("Running 4 tools · command, search, edit…"),
                    "{row}"
                );
            }
        }
    }

    #[test]
    fn running_fallback_tool_says_a_tool_without_other_wording() {
        let fallback =
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("custom_lookup".into()), "")
                .with_item_id(Some("fallback".into()))
                .with_status(Some("running".into()));
        let view = render_semantic_transcript(
            std::slice::from_ref(&fallback),
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let row = view.text.lines[0].to_string();
        assert!(row.contains("Running a tool"), "{row}");
        assert!(row.contains("1 tool"), "{row}");
        assert!(!row.contains("other"), "{row}");

        let command =
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("command".into()), "")
                .with_item_id(Some("command".into()))
                .with_status(Some("completed".into()));
        let compact = render_semantic_transcript_with_options(
            &[fallback, command],
            &TranscriptFoldState::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                icon_mode: IconMode::Unicode,
                viewport_width: Some(36),
                ..Default::default()
            },
        );
        let row = compact.text.lines[0].to_string();
        assert!(row.contains("Running a tool"), "{row}");
        assert!(row.contains("1 tool"), "{row}");
        assert!(!row.contains("other"), "{row}");
    }

    #[test]
    fn plural_fallback_tools_use_tools_label() {
        let events: Vec<_> = ["custom_one", "custom_two"]
            .into_iter()
            .map(|name| {
                TranscriptEvent::tool_output(Some("acp/tool".into()), Some(name.into()), "")
                    .with_item_id(Some(name.into()))
                    .with_status(Some("running".into()))
            })
            .collect();
        let view = render_semantic_transcript(&events, &Default::default(), Default::default());
        let row = view.text.lines[0].to_string();
        assert!(row.contains("Running 2 tools"), "{row}");
        assert!(row.contains("2 tools"), "{row}");
        assert!(!row.contains("other"), "{row}");
    }

    #[test]
    fn generic_call_refines_into_specific_category() {
        let events = [
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("mystery".into()), "")
                .with_item_id(Some("same".into()))
                .with_status(Some("running".into())),
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("edit_file".into()), "")
                .with_item_id(Some("same".into()))
                .with_status(Some("running".into())),
        ];
        let view = render_semantic_transcript(&events, &Default::default(), Default::default());
        let row = view.text.lines[0].to_string();
        assert!(row.contains("Running an edit"), "{row}");
        assert!(row.contains("1 edit"), "{row}");
        assert!(!row.contains("other"), "{row}");
    }

    #[test]
    fn narrow_activity_keeps_running_and_failure_markers() {
        let mut events = vec![TranscriptEvent::agent("Testing")];
        events.extend(["exit 1", "running"].map(|status| {
            TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".into()),
                Some("command".into()),
                "",
            )
            .with_command(Some("test".into()))
            .with_status(Some(status.into()))
        }));
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let connector = if mode == IconMode::Ascii {
                "\\ "
            } else {
                "└ "
            };
            for width in [6, 7, 8, 14, 16, 28, 60] {
                let render = render_semantic_transcript_with_options(
                    &events,
                    &TranscriptFoldState::default(),
                    ThemePalette::default(),
                    SemanticTranscriptRenderOptions {
                        agent_markdown: Some(MarkdownPreviewOptions {
                            max_width: Some(width),
                            ascii: mode == IconMode::Ascii,
                            color: true,
                        }),
                        icon_mode: mode,
                        animation_frame: 0,
                        ..Default::default()
                    },
                );
                let line = render.text.lines.last().unwrap().to_string();
                assert!(display_width(&line) <= width);
                assert_eq!(line.starts_with(connector), width >= 8, "{line}");
                assert!(line.contains(tui_running_status_icon(mode, 0)));
                assert!(line.contains('2'));
                assert!(line.contains("1 failed") || line.contains("!1"), "{line}");
            }
        }
    }

    #[test]
    fn navigation_and_eviction_preserve_only_surviving_folds() {
        let mut state = TranscriptFoldState::default();
        let rows = [
            (1, FoldId::Group(4)),
            (2, FoldId::Call(4)),
            (3, FoldId::Call(8)),
            (10, FoldId::Group(12)),
        ];
        state.toggle(FoldId::Group(4));
        state.toggle(FoldId::Call(4));
        assert_eq!(state.navigate(&rows, 1, 4, 1), Some((1, FoldId::Call(8))));
        assert_eq!(state.navigate(&rows, 1, 4, 1), Some((7, FoldId::Group(12))));
        assert_eq!(state.navigate(&rows, 7, 4, -1), Some((3, FoldId::Call(8))));
        state.retain_from(7, &rows);
        assert!(!state.is_expanded(FoldId::Call(4)));
        assert!(state.is_expanded(FoldId::Group(8)));
        assert_eq!(state.selected, Some(FoldId::Call(8)));

        let mut state = TranscriptFoldState::default();
        state.toggle(FoldId::Group(4));
        state.toggle(FoldId::Call(4));
        assert_eq!(
            state.retain_from_with_pending(7, &rows, Some(FoldId::Group(4))),
            Some(FoldId::Group(8))
        );
        let mut state = TranscriptFoldState::default();
        assert_eq!(
            state.retain_from_with_pending(7, &rows, Some(FoldId::Call(8))),
            Some(FoldId::Call(8))
        );
        assert_eq!(
            state.retain_from_with_pending(7, &rows, Some(FoldId::Call(4))),
            None
        );
        assert_eq!(
            state.retain_from_with_pending(0, &rows, Some(FoldId::Group(4))),
            Some(FoldId::Group(4))
        );
    }

    #[test]
    fn saved_translation_remaps_pending_fold_with_expanded_state() {
        let events = [TranscriptEvent::tool_output(
            Some("search".into()),
            None,
            "result",
        )];
        let mut state = TranscriptFoldState::default();
        state.toggle(FoldId::Group(0));
        state.toggle(FoldId::Call(0));
        let (saved, pending) =
            state.into_saved_with_pending(&events, 0, &events, &[100], Some(FoldId::Call(0)));
        assert_eq!(pending, Some(FoldId::Call(100)));
        assert!(saved.is_expanded(FoldId::Group(100)));
        assert!(saved.is_expanded(FoldId::Call(100)));
        assert_eq!(saved.selected, Some(FoldId::Call(100)));

        let mut state = TranscriptFoldState::default();
        state.toggle(FoldId::Group(0));
        let (_, pending) =
            state.into_saved_with_pending(&events, 0, &events, &[100], Some(FoldId::Group(0)));
        assert_eq!(pending, Some(FoldId::Group(100)));

        let (_, pending) = TranscriptFoldState::default().into_saved_with_pending(
            &events,
            0,
            &[TranscriptEvent::agent("no calls")],
            &[0],
            Some(FoldId::Call(0)),
        );
        assert_eq!(pending, None);

        let retained = [TranscriptEvent::agent("earlier"), events[0].clone()];
        let (_, pending) = TranscriptFoldState::default().into_saved_with_pending(
            &retained,
            2,
            &events,
            &[100],
            Some(FoldId::Group(0)),
        );
        assert_eq!(pending, Some(FoldId::Group(0)));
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
        for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
            let text = line_strings(&render(mode, 1).text);
            assert_eq!(text.len(), 1);
            assert!(text[0].contains("Running a command"));
            if mode == IconMode::Ascii {
                assert!(text[0].is_ascii());
            }
        }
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

        assert_eq!(lines[0], "  ▸ 1 command · 1 failed");
        assert_eq!(
            span_style(&render.text.lines[0], "1 failed").unwrap().fg,
            Some(palette.error)
        );
        assert!(!render.has_running_commands);
    }
}

#[cfg(test)]
#[test]
fn workflow_transcript_navigation_preserves_net_distance_across_replacements() {
    let mut folds = TranscriptFoldState::default();
    let window = tasks::WorkflowWindow {
        groups: Default::default(),
        size: 1024,
        extent: (0, 511),
        remote_change: None,
        previous: None,
        next: Some(1),
        earlier_header: None,
        later_header: None,
        explicit: false,
        before_part: false,
        after_part: false,
    };
    let positions = |start| WorkflowRows {
        blocks: (0..512).map(|i| (i, FoldId::Call(start + i))).collect(),
        offsets: (0..512).collect(),
        ..Default::default()
    };
    let details = DetailPages {
        headers: &[],
        calls: &[],
        counts: &BTreeMap::new(),
        height: 12,
    };
    let first = positions(0);
    let preview = WorkflowRows {
        blocks: vec![(0, FoldId::Call(1))],
        offsets: vec![0, 8, 8, 8, 8, 12, 24],
        ..Default::default()
    };
    for row in 1..=4 {
        let mut paused = TranscriptFoldState::default();
        paused.remember_row(&preview, row);
        assert_eq!(
            paused.position_workflow(
                &window,
                &preview,
                DetailPages {
                    height: 2,
                    ..details
                },
                Some(row),
                5,
                false,
            ),
            Some(row)
        );
    }
    let wrapped = |width| {
        let mut rows = WorkflowRows {
            blocks: vec![(0, FoldId::Call(42))],
            ..Default::default()
        };
        tasks::wrap_calls(
            &Text::from("abcdefghijklmnopqrstuvwxyz"),
            &[],
            &[],
            width,
            &mut [],
            &mut [],
            &mut rows,
        );
        rows
    };
    let narrow = wrapped(4);
    let body = (0..100).map(|i| format!("part{i:02} ")).collect::<String>();
    for event in [
        TranscriptEvent::tool_output(
            Some(CODEX_SESSION_PROMPT_METHOD.into()),
            Some(CODEX_SESSION_PROMPT_NAME.into()),
            body.clone(),
        ),
        crate::user_questions::exchange(
            &crate::user_questions::ExplainIdentity::new(false),
            &body,
            Some("ok"),
            false,
        ),
    ] {
        let mut state = TranscriptFoldState {
            workflow: true,
            ..Default::default()
        };
        let layout = |width| {
            let mut render = render_semantic_transcript(
                std::slice::from_ref(&event),
                &state,
                ThemePalette::default(),
            );
            let (text, _) = tasks::wrap_calls(
                &render.text,
                &[],
                &render.messages,
                width,
                &mut [],
                &mut [],
                &mut render.positions,
            );
            (text, render.positions)
        };
        let (small, rows) = layout(24);
        let (large, wide) = layout(58);
        let marker = small.lines[6]
            .to_string()
            .split_whitespace()
            .find(|s| s.starts_with("part"))
            .unwrap()
            .to_owned();
        state.remember_row(&rows, 6);
        let top = state
            .position_workflow(
                &window,
                &wide,
                DetailPages {
                    height: 1,
                    ..details
                },
                Some(6),
                large.lines.len() - 1,
                false,
            )
            .unwrap();
        assert!(
            large.lines[top].to_string().contains(&marker),
            "{marker} at {top}"
        );
    }
    folds.remember_row(&narrow, 3);
    assert_eq!(
        folds.position_workflow(&window, &wrapped(10), details, Some(3), 2, false),
        Some(1)
    );
    assert_eq!(
        folds.position_workflow(&window, &narrow, details, Some(1), 6, false),
        Some(3)
    );
    folds.workflow_edge(false);
    folds.movement.shift(1, 800);
    folds.movement.shift(-1, 25);
    assert_eq!(
        folds.position_workflow(&window, &first, details, Some(0), 500, true),
        Some(0)
    );
    assert_eq!(
        folds.position_workflow(&window, &first, details, Some(0), 500, false),
        Some(500)
    );
    assert_eq!(folds.movement.delta, 275);
    folds.movement.shift(-1, 100);
    let next = tasks::WorkflowWindow {
        previous: Some(0),
        next: None,
        ..window.clone()
    };
    let second = positions(256);
    let before_answer = tasks::WorkflowWindow {
        extent: (767, 767),
        previous: Some(1),
        after_part: true,
        ..window.clone()
    };
    let mut backward = TranscriptFoldState {
        page_jump: Some((usize::MAX, false)),
        ..Default::default()
    };
    let end = backward.page_top(&[], &[], details.height);
    let short = WorkflowRows {
        blocks: vec![(0, FoldId::Call(767))],
        offsets: vec![0],
        ..Default::default()
    };
    let top = backward.position_workflow(&before_answer, &short, details, end, 0, false);
    assert_eq!(backward.anchor, Some((FoldId::Call(767), 0)));
    assert_eq!(
        backward.position_workflow(&before_answer, &second, details, top, 500, false),
        Some(500)
    );
    let mut paused = TranscriptFoldState::default();
    paused.position_workflow(&window, &first, details, Some(490), 500, false);
    let growth = tasks::WorkflowWindow {
        size: 2048,
        remote_change: Some(545),
        ..window.clone()
    };
    paused.position_workflow(&growth, &first, details, Some(490), 500, false);
    assert!(paused.cached_new_output(1, true, &[123]));
    let shifted = tasks::WorkflowWindow {
        extent: (256, 767),
        remote_change: None,
        ..growth
    };
    paused.movement.shift(1, 45);
    assert_eq!(
        paused.position_workflow(&shifted, &second, details, Some(490), 500, false),
        Some(279)
    );
    assert!(!paused.cached_new_output(2, true, &[456]));
    assert_eq!(
        folds.position_workflow(&next, &second, details, Some(500), 500, false),
        Some(419)
    );
    assert_eq!(folds.anchor, Some((FoldId::Call(675), 0)));
    let replacement = positions(700);
    assert_eq!(
        folds.position_workflow(&next, &replacement, details, Some(419), 500, false),
        Some(0)
    );
    assert_eq!(folds.anchor, Some((FoldId::Call(700), 0)));
    folds.movement.shift(-1, 30);
    folds.workflow_edge(true);
    assert_eq!(
        folds.position_workflow(&next, &second, details, None, 500, false),
        None
    );
    folds.movement.shift(-1, 1);
    assert_eq!(
        folds.position_workflow(&window, &first, details, None, 0, false),
        None
    );

    let deferred = [(DEFERRED_AFTER, 1, 0, 28), (DEFERRED_BEFORE, -1, 80, 41)];
    for (count, direction, start, edge) in deferred {
        let call = 40..41;
        let details = DetailPages {
            headers: &[(40, FoldId::Call(40))],
            calls: std::slice::from_ref(&call),
            counts: &BTreeMap::from([(40, count)]),
            height: 12,
        };
        let mut folds = TranscriptFoldState::default();
        folds.movement.shift(direction, 100);
        assert_eq!(
            folds.position_workflow(&window, &first, details, Some(start), 500, false),
            Some(edge)
        );
        assert!(folds.page_jump.is_none());
        folds.movement.shift(direction, 1);
        folds.position_workflow(&window, &first, details, Some(edge), 500, false);
        assert_eq!(folds.pages[&usize::MAX], 40);
        assert_eq!(folds.page_jump, Some((40, direction > 0)));
    }
}
