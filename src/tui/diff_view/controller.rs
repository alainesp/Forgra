use super::model::{
    DiffPlaceholderToken, DiffRowKind, DiffSide, EffectiveGitDiffLayout, FoldRevealDirection,
    GitDiffAnchor, GitDiffAnchorSide, GitDiffContent, GitDiffDisplayRow, GitDiffDocument,
    GitDiffLayoutMode, diff_hunk_starts, diff_line_number_width, filtered_files,
};
use std::borrow::Cow;
use std::ops::Range;

const DIFF_HUNK_CONTEXT: usize = 3;
const DIFF_FOLD_CONTEXT: usize = 3;
const DIFF_MIN_HIDDEN_ROWS: usize = 4;
const DIFF_AUTO_SPLIT_CODE_WIDTH: u16 = 40;
const DIFF_PINNED_SPLIT_CODE_WIDTH: u16 = 12;

#[derive(Debug, Clone)]
pub(in crate::tui) struct GitDiffPresentation {
    pub(in crate::tui) rows: Vec<GitDiffDisplayRow>,
    pub(in crate::tui) layout: EffectiveGitDiffLayout,
}

impl GitDiffPresentation {
    pub(in crate::tui) fn new(
        document: &GitDiffDocument,
        layout_mode: GitDiffLayoutMode,
        collapse_unchanged: bool,
        revealed_ranges: &[Range<usize>],
        width: u16,
    ) -> Self {
        let layout = effective_git_diff_layout(layout_mode, document, width);
        let visible = git_diff_folded_source_rows(document, collapse_unchanged, revealed_ranges);
        let mut rows = Vec::new();
        let mut additions = Vec::new();
        for row in visible {
            if layout == EffectiveGitDiffLayout::Unified
                && let GitDiffDisplayRow::Source { source_index, .. } = row
                && document.rows[source_index].kind != DiffRowKind::Unchanged
            {
                let source = &document.rows[source_index];
                if source.left.is_some() {
                    rows.push(GitDiffDisplayRow::Source {
                        source_index,
                        side: GitDiffAnchorSide::Old,
                    });
                }
                if source.right.is_some() {
                    additions.push(GitDiffDisplayRow::Source {
                        source_index,
                        side: GitDiffAnchorSide::New,
                    });
                }
            } else {
                rows.append(&mut additions);
                rows.push(row);
            }
        }
        rows.append(&mut additions);
        Self { rows, layout }
    }

    pub(in crate::tui) fn hunk_start(&self, source: usize) -> usize {
        // Unified may display a later removal before the first aligned addition.
        self.rows
            .iter()
            .position(|row| row.source_index() >= source)
            .unwrap_or(0)
    }

    pub(in crate::tui) fn display_index_for_source(&self, source: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| match row {
                GitDiffDisplayRow::Source { source_index, .. } => *source_index == source,
                GitDiffDisplayRow::Placeholder { start, end } => source >= *start && source < *end,
            })
            .or_else(|| self.rows.len().checked_sub(1))
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct GitDiffVisualMap {
    row_starts: Vec<usize>,
    pub(in crate::tui) total_rows: usize,
}

impl GitDiffVisualMap {
    pub(in crate::tui) fn from_heights(row_heights: Vec<usize>) -> Self {
        let mut row_starts = Vec::with_capacity(row_heights.len());
        let mut total_rows = 0_usize;
        for height in &row_heights {
            row_starts.push(total_rows);
            total_rows = total_rows.saturating_add((*height).max(1));
        }
        Self {
            row_starts,
            total_rows,
        }
    }

    pub(in crate::tui) fn visual_start(&self, logical_row: usize) -> usize {
        if logical_row >= self.row_starts.len() {
            self.total_rows
        } else {
            self.row_starts[logical_row]
        }
    }

    pub(in crate::tui) fn visual_row(&self, visual_row: usize) -> Option<(usize, usize)> {
        if visual_row >= self.total_rows || self.row_starts.is_empty() {
            return None;
        }
        let logical_row = self
            .row_starts
            .partition_point(|start| *start <= visual_row)
            .saturating_sub(1);
        Some((
            logical_row,
            visual_row.saturating_sub(self.row_starts[logical_row]),
        ))
    }

    pub(in crate::tui) fn clamped_visual_row(
        &self,
        logical_row: usize,
        continuation: usize,
    ) -> usize {
        self.visual_start(logical_row)
            .saturating_add(continuation)
            .min(
                self.visual_start(logical_row.saturating_add(1))
                    .saturating_sub(1),
            )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct DiffPendingNavigation {
    destination: Option<usize>,
    pub(in crate::tui) delta: isize,
}

impl DiffPendingNavigation {
    pub(in crate::tui) fn edge(&mut self, end: bool) {
        self.destination = Some(if end { usize::MAX } else { 0 });
        self.delta = 0;
    }

    pub(in crate::tui) fn shift(&mut self, direction: isize, amount: usize) {
        let step = isize::try_from(amount).unwrap_or(isize::MAX);
        self.delta = self
            .delta
            .saturating_add(direction.signum().saturating_mul(step));
    }

    pub(in crate::tui) fn pending(&self) -> bool {
        self.destination.is_some() || self.delta != 0
    }

    pub(in crate::tui) fn apply(&mut self, current: usize, max: usize) -> usize {
        let start = self.destination.take().unwrap_or(current).min(max);
        start
            .saturating_add_signed(std::mem::take(&mut self.delta))
            .min(max)
    }

    pub(in crate::tui) fn clear(&mut self) {
        self.destination = None;
        self.delta = 0;
    }
}

pub(in crate::tui) struct DiffVisualMetrics<'a> {
    pub(in crate::tui) presentation: &'a GitDiffPresentation,
    pub(in crate::tui) visual_map: &'a GitDiffVisualMap,
    pub(in crate::tui) hunks: &'a [usize],
    pub(in crate::tui) row_starts: &'a [[Vec<usize>; 2]],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitDiffNavigationState {
    pub(in crate::tui) scroll: usize,
    pub(in crate::tui) continuation: usize,
    pub(in crate::tui) reading_position: Option<(usize, usize)>,
    pub(in crate::tui) height: usize,
    pub(in crate::tui) hunk_index: Option<usize>,
    pub(in crate::tui) layout_mode: GitDiffLayoutMode,
    pub(in crate::tui) collapse_unchanged: bool,
    pub(in crate::tui) cursor: usize,
    pub(in crate::tui) cursor_anchor: Option<GitDiffAnchor>,
    pub(in crate::tui) viewport_anchor: Option<GitDiffAnchor>,
    pub(in crate::tui) revealed_ranges: Vec<Range<usize>>,
    pub(in crate::tui) ensure_visible: bool,
    pub(in crate::tui) filter: String,
    pub(in crate::tui) pending_nav: DiffPendingNavigation,
    pub(in crate::tui) pending_wheel: DiffPendingNavigation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum DiffCommand {
    MoveCursor {
        delta: isize,
        amount: usize,
    },
    CursorEdge {
        end: bool,
    },
    Scroll {
        delta: isize,
        amount: usize,
    },
    SelectDisplayRow {
        display_index: usize,
    },
    NavigateHunk {
        delta: isize,
    },
    SetLayoutMode(GitDiffLayoutMode),
    CycleLayoutMode,
    ToggleCollapse,
    RevealFold {
        display_index: Option<usize>,
        direction: FoldRevealDirection,
    },
    RequestRefresh,
    PickerPushChar(char),
    PickerPopChar,
    PickerConfirm,
    PickerClose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum DiffCommandEffect {
    None,
    StateChanged,
    OpenUntrackedFile(String),
    CloseTab,
    RequestRefresh,
}

pub(in crate::tui) struct DiffCommandContext<'a> {
    pub(in crate::tui) content: &'a GitDiffContent,
    pub(in crate::tui) width: u16,
    pub(in crate::tui) viewport_height: usize,
    pub(in crate::tui) waiting: bool,
    pub(in crate::tui) is_picker_target: bool,
    pub(in crate::tui) can_refresh: bool,
    pub(in crate::tui) visual: Option<DiffVisualMetrics<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DiffToolbarSummary {
    pub(in crate::tui) layout_mode: GitDiffLayoutMode,
    pub(in crate::tui) collapse_unchanged: bool,
    pub(in crate::tui) added_lines: usize,
    pub(in crate::tui) deleted_lines: usize,
    pub(in crate::tui) current_hunk_display: usize,
    pub(in crate::tui) total_hunks: usize,
    pub(in crate::tui) previous_hunk_enabled: bool,
    pub(in crate::tui) next_hunk_enabled: bool,
}

impl GitDiffNavigationState {
    pub(in crate::tui) fn for_content(content: &GitDiffContent) -> Self {
        let mut state = Self {
            scroll: 0,
            continuation: 0,
            reading_position: None,
            height: 1,
            hunk_index: None,
            layout_mode: GitDiffLayoutMode::Auto,
            collapse_unchanged: true,
            cursor: 0,
            cursor_anchor: None,
            viewport_anchor: None,
            revealed_ranges: Vec::new(),
            ensure_visible: false,
            filter: String::new(),
            pending_nav: DiffPendingNavigation::default(),
            pending_wheel: DiffPendingNavigation::default(),
        };
        if let GitDiffContent::Diff(document) = content {
            let first = diff_hunk_starts(&document.rows).next();
            let presentation = GitDiffPresentation::new(
                document,
                state.layout_mode,
                state.collapse_unchanged,
                &state.revealed_ranges,
                0,
            );
            state.hunk_index = first.map(|_| 0);
            state.position_at_source(document, &presentation, first.unwrap_or(0));
        }
        state
    }

    pub(in crate::tui) fn apply(
        &mut self,
        command: DiffCommand,
        ctx: &DiffCommandContext<'_>,
    ) -> DiffCommandEffect {
        let picker_mode = ctx.is_picker_target || matches!(ctx.content, GitDiffContent::Picker(_));
        if picker_mode {
            return self.apply_picker_command(command, ctx.content);
        }

        match command {
            DiffCommand::RequestRefresh => {
                if ctx.can_refresh {
                    DiffCommandEffect::RequestRefresh
                } else {
                    DiffCommandEffect::None
                }
            }
            DiffCommand::MoveCursor { delta, amount } => {
                if delta == 0 || amount == 0 {
                    return DiffCommandEffect::None;
                }
                if ctx.waiting {
                    self.pending_nav.shift(delta, amount);
                    return DiffCommandEffect::StateChanged;
                }
                let target = if delta > 0 {
                    self.cursor.saturating_add(amount)
                } else {
                    self.cursor.saturating_sub(amount)
                };
                self.apply_selection(ctx, |_| target)
            }
            DiffCommand::CursorEdge { end } => {
                if ctx.waiting {
                    self.pending_nav.edge(end);
                    self.pending_wheel.clear();
                    return DiffCommandEffect::StateChanged;
                }
                self.apply_selection(ctx, |presentation| {
                    if end {
                        presentation.rows.len().saturating_sub(1)
                    } else {
                        0
                    }
                })
            }
            DiffCommand::Scroll { delta, amount } => {
                if delta == 0 || amount == 0 {
                    return DiffCommandEffect::None;
                }
                if ctx.waiting {
                    self.pending_wheel.shift(delta, amount);
                    return DiffCommandEffect::StateChanged;
                }
                let GitDiffContent::Diff(document) = ctx.content else {
                    return DiffCommandEffect::None;
                };
                if let Some(metrics) = ctx.visual.as_ref() {
                    let map = metrics.visual_map;
                    let max_visual_top = map.total_rows.saturating_sub(self.height);
                    let top = map
                        .clamped_visual_row(self.scroll, self.continuation)
                        .min(max_visual_top);
                    self.ensure_visible = false;
                    let next_top = if delta > 0 {
                        top.saturating_add(amount)
                    } else {
                        top.saturating_sub(amount)
                    };
                    self.set_visual_top(ctx.content, metrics, next_top);
                    return DiffCommandEffect::StateChanged;
                }
                let Some(presentation) = self.current_presentation(document, ctx.width, None)
                else {
                    return DiffCommandEffect::None;
                };
                if presentation.rows.is_empty() {
                    return DiffCommandEffect::None;
                }
                let max_scroll = presentation.rows.len().saturating_sub(1);
                self.scroll = if delta > 0 {
                    self.scroll.saturating_add(amount).min(max_scroll)
                } else {
                    self.scroll.saturating_sub(amount)
                };
                self.update_anchors(document, &presentation);
                DiffCommandEffect::StateChanged
            }
            DiffCommand::SelectDisplayRow { display_index } => {
                self.apply_selection(ctx, |_| display_index)
            }
            DiffCommand::NavigateHunk { delta } => {
                let GitDiffContent::Diff(document) = ctx.content else {
                    return DiffCommandEffect::None;
                };
                let after_hunk = self
                    .selection_after_hunk(document, ctx.visual.as_ref().map(|v| v.presentation));
                let Some(target) = self.hunk_index.map_or_else(
                    || (delta > 0).then_some(0),
                    |index| {
                        if delta < 0 && after_hunk {
                            Some(index)
                        } else {
                            index.checked_add_signed(delta)
                        }
                    },
                ) else {
                    return DiffCommandEffect::None;
                };
                let source = if let Some(metrics) = ctx.visual.as_ref() {
                    metrics.hunks.get(target).copied()
                } else {
                    diff_hunk_starts(&document.rows).nth(target)
                };
                let Some(source) = source else {
                    return DiffCommandEffect::None;
                };
                let Some(presentation) =
                    self.current_presentation(document, ctx.width, ctx.visual.as_ref())
                else {
                    return DiffCommandEffect::None;
                };
                self.hunk_index = Some(target);
                self.position_at_source(document, &presentation, source);
                DiffCommandEffect::StateChanged
            }
            DiffCommand::SetLayoutMode(mode) => {
                self.layout_mode = mode;
                self.remap_anchors(ctx.content, ctx.width);
                DiffCommandEffect::StateChanged
            }
            DiffCommand::CycleLayoutMode => {
                self.layout_mode = self.layout_mode.next();
                self.remap_anchors(ctx.content, ctx.width);
                DiffCommandEffect::StateChanged
            }
            DiffCommand::ToggleCollapse => {
                let anchor = self.cursor_anchor.clone();
                self.collapse_unchanged = !self.collapse_unchanged;
                self.revealed_ranges.clear();
                self.cursor_anchor = anchor;
                self.remap_anchors(ctx.content, ctx.width);
                DiffCommandEffect::StateChanged
            }
            DiffCommand::RevealFold {
                display_index,
                direction,
            } => {
                let GitDiffContent::Diff(document) = ctx.content else {
                    return DiffCommandEffect::None;
                };
                let Some(presentation) =
                    self.current_presentation(document, ctx.width, ctx.visual.as_ref())
                else {
                    return DiffCommandEffect::None;
                };
                let target_index = display_index.unwrap_or(self.cursor);
                let Some(GitDiffDisplayRow::Placeholder { start, end }) =
                    presentation.rows.get(target_index).cloned()
                else {
                    return DiffCommandEffect::None;
                };
                let reveal = DiffPlaceholderToken::from_range(start, end).reveal_range(direction);
                if reveal.is_empty() {
                    return DiffCommandEffect::None;
                }
                let source = if direction == FoldRevealDirection::Lower {
                    reveal.end.saturating_sub(1)
                } else {
                    reveal.start
                };
                if document.large {
                    let Some(row) = document.rows.get(source) else {
                        return DiffCommandEffect::None;
                    };
                    self.cursor = target_index;
                    self.revealed_ranges.push(reveal);
                    let anchor = GitDiffAnchor {
                        old_line: row.left.as_ref().map(|l| l.number),
                        new_line: row.right.as_ref().map(|l| l.number),
                        side: GitDiffAnchorSide::Both,
                    };
                    self.cursor_anchor = Some(anchor.clone());
                    self.viewport_anchor = Some(anchor);
                    self.ensure_visible = true;
                    return DiffCommandEffect::StateChanged;
                }
                self.cursor = target_index;
                self.revealed_ranges.push(reveal);
                let next = GitDiffPresentation::new(
                    document,
                    self.layout_mode,
                    self.collapse_unchanged,
                    &self.revealed_ranges,
                    ctx.width,
                );
                let index = next.display_index_for_source(source).unwrap_or(self.cursor);
                self.select_display_row(
                    document,
                    &next,
                    ctx.visual.as_ref().map(|v| v.hunks),
                    index,
                    1,
                );
                DiffCommandEffect::StateChanged
            }
            DiffCommand::PickerPushChar(_)
            | DiffCommand::PickerPopChar
            | DiffCommand::PickerConfirm
            | DiffCommand::PickerClose => DiffCommandEffect::None,
        }
    }

    fn apply_picker_command(
        &mut self,
        command: DiffCommand,
        content: &GitDiffContent,
    ) -> DiffCommandEffect {
        match command {
            DiffCommand::PickerClose => DiffCommandEffect::CloseTab,
            DiffCommand::PickerPushChar(ch) => {
                self.filter.push(ch);
                self.cursor = 0;
                DiffCommandEffect::StateChanged
            }
            DiffCommand::PickerPopChar => {
                self.filter.pop();
                self.cursor = 0;
                DiffCommandEffect::StateChanged
            }
            DiffCommand::PickerConfirm | DiffCommand::SelectDisplayRow { .. } => {
                let index = match command {
                    DiffCommand::SelectDisplayRow { display_index } => display_index,
                    _ => self.cursor,
                };
                if let GitDiffContent::Picker(files) = content
                    && let Some(path) = filtered_files(files, &self.filter).nth(index).cloned()
                {
                    return DiffCommandEffect::OpenUntrackedFile(path);
                }
                DiffCommandEffect::None
            }
            DiffCommand::MoveCursor { delta, amount } => {
                if delta == 0 || amount == 0 {
                    return DiffCommandEffect::None;
                }
                if delta < 0 {
                    self.cursor = self.cursor.saturating_sub(amount);
                    DiffCommandEffect::StateChanged
                } else if let GitDiffContent::Picker(files) = content {
                    let last = filtered_files(files, &self.filter)
                        .count()
                        .saturating_sub(1);
                    self.cursor = self.cursor.saturating_add(amount).min(last);
                    DiffCommandEffect::StateChanged
                } else {
                    DiffCommandEffect::None
                }
            }
            DiffCommand::Scroll { delta, amount } => {
                if delta == 0 || amount == 0 {
                    return DiffCommandEffect::None;
                }
                if let GitDiffContent::Picker(files) = content {
                    let last = filtered_files(files, &self.filter)
                        .count()
                        .saturating_sub(1);
                    self.cursor = if delta > 0 {
                        self.cursor.saturating_add(amount).min(last)
                    } else {
                        self.cursor.saturating_sub(amount)
                    };
                    DiffCommandEffect::StateChanged
                } else {
                    DiffCommandEffect::None
                }
            }
            _ => DiffCommandEffect::None,
        }
    }

    pub(in crate::tui) fn apply_reload(
        &mut self,
        had_diff: bool,
        content: &GitDiffContent,
        reloaded_scroll: usize,
        reloaded_hunk_index: Option<usize>,
        reloaded_cursor: usize,
    ) {
        if had_diff {
            self.pending_nav.clear();
            self.pending_wheel.clear();
        }
        self.continuation = 0;
        self.reading_position = None;
        self.ensure_visible = self.viewport_anchor.is_none();
        self.scroll = reloaded_scroll;
        self.hunk_index = reloaded_hunk_index;
        self.cursor = reloaded_cursor;
        self.revealed_ranges.clear();
        self.restore_anchors(content);
    }

    pub(in crate::tui) fn restore_position(
        &mut self,
        content: &GitDiffContent,
        layout_mode: GitDiffLayoutMode,
        collapse_unchanged: bool,
        cursor_anchor: Option<GitDiffAnchor>,
        viewport_anchor: Option<GitDiffAnchor>,
    ) {
        self.layout_mode = layout_mode;
        self.collapse_unchanged = collapse_unchanged;
        self.cursor_anchor = cursor_anchor;
        self.viewport_anchor = viewport_anchor;
        self.restore_anchors(content);
    }

    fn restore_anchors(&mut self, content: &GitDiffContent) {
        if let Some(source) = self.remap_anchors(content, 0)
            && let GitDiffContent::Diff(document) = content
        {
            self.update_hunk_index(document, None, source);
        }
    }

    pub(in crate::tui) fn remap_anchors(
        &mut self,
        content: &GitDiffContent,
        width: u16,
    ) -> Option<usize> {
        if matches!(content, GitDiffContent::Diff(doc) if doc.large) {
            return None;
        }
        self.remap_now(content, width)
    }

    pub(in crate::tui) fn remap_now(
        &mut self,
        content: &GitDiffContent,
        width: u16,
    ) -> Option<usize> {
        let GitDiffContent::Diff(document) = content else {
            return None;
        };
        let presentation = GitDiffPresentation::new(
            document,
            self.layout_mode,
            self.collapse_unchanged,
            &self.revealed_ranges,
            width,
        );
        self.remap_with_presentation(document, &presentation)
    }

    pub(in crate::tui) fn remap_with_presentation(
        &mut self,
        document: &GitDiffDocument,
        presentation: &GitDiffPresentation,
    ) -> Option<usize> {
        if presentation.rows.is_empty() {
            self.cursor = 0;
            self.scroll = 0;
            return None;
        }
        let cursor = self
            .cursor_anchor
            .as_ref()
            .and_then(|anchor| resolve_git_diff_anchor(document, presentation, anchor));
        let viewport = self
            .viewport_anchor
            .as_ref()
            .and_then(|anchor| resolve_git_diff_anchor(document, presentation, anchor));
        self.cursor = cursor.unwrap_or_else(|| {
            let source = diff_hunk_starts(&document.rows)
                .nth(self.hunk_index.unwrap_or(0))
                .unwrap_or(0);
            presentation.hunk_start(source)
        });
        self.scroll = viewport
            .unwrap_or(self.scroll)
            .min(presentation.rows.len() - 1);
        self.update_anchors(document, presentation);
        cursor.map(|index| presentation.rows[index].source_index())
    }

    pub(in crate::tui) fn sync_continuation_from_reading_position(
        &mut self,
        row_starts: &[[Vec<usize>; 2]],
    ) {
        if let Some((side, offset)) = self.reading_position
            && let Some(starts) = row_starts.get(self.scroll)
            && let Some(side_starts) = starts.get(side)
        {
            self.continuation = side_starts.partition_point(|&start| start <= offset);
        }
    }

    pub(in crate::tui) fn sync_hunk_index_from_presentation(
        &mut self,
        presentation: &GitDiffPresentation,
        hunks: &[usize],
    ) {
        if let Some(row) = presentation.rows.get(self.cursor) {
            self.hunk_index = hunks
                .partition_point(|&start| start <= row.source_index())
                .checked_sub(1);
        }
    }

    pub(in crate::tui) fn reconcile_after_layout(
        &mut self,
        content: &GitDiffContent,
        metrics: &DiffVisualMetrics<'_>,
    ) {
        if self.pending_nav.pending() {
            let target = self.pending_nav.apply(
                self.cursor,
                metrics.presentation.rows.len().saturating_sub(1),
            );
            if let GitDiffContent::Diff(document) = content {
                self.select_display_row(
                    document,
                    metrics.presentation,
                    Some(metrics.hunks),
                    target,
                    self.height,
                );
            }
        }
        let map = metrics.visual_map;
        let max_visual_top = map.total_rows.saturating_sub(self.height);
        let mut top = map.clamped_visual_row(self.scroll, self.continuation);
        let mut updated = false;
        if self.ensure_visible {
            let cursor = map.visual_start(self.cursor);
            let visible_top = top.min(max_visual_top);
            let next_top = visible_top
                .min(cursor)
                .max((cursor + 1).saturating_sub(self.height));
            if next_top != visible_top {
                top = next_top;
                updated = true;
            }
            self.ensure_visible = false;
        }
        if self.pending_wheel.delta != 0 {
            top = self
                .pending_wheel
                .apply(top.min(max_visual_top), max_visual_top);
            updated = true;
        }
        if updated {
            self.set_visual_top(content, metrics, top);
        }
    }

    pub(in crate::tui) fn set_visual_top(
        &mut self,
        content: &GitDiffContent,
        metrics: &DiffVisualMetrics<'_>,
        top: usize,
    ) {
        let map = metrics.visual_map;
        if let Some((row, offset)) =
            map.visual_row(top.min(map.total_rows.saturating_sub(self.height)))
        {
            self.scroll = row;
            self.continuation = offset;
            if let GitDiffContent::Diff(document) = content {
                self.update_anchors(document, metrics.presentation);
            }
            // Continuation starts exclude the implicit first row at character zero.
            let Some(starts) = metrics.row_starts.get(row) else {
                self.reading_position = None;
                return;
            };
            let preferred = self
                .reading_position
                .map_or(0, |(side, _)| usize::from(side != 0));
            let side = if starts[preferred].len() >= offset {
                preferred
            } else {
                1 - preferred
            };
            self.reading_position = offset
                .checked_sub(1)
                .and_then(|i| starts[side].get(i))
                .map(|&pos| (side, pos));
            if offset > 0
                && metrics.presentation.layout == EffectiveGitDiffLayout::Split
                && let Some(anchor) = &mut self.viewport_anchor
            {
                anchor.side = if side == 0 {
                    GitDiffAnchorSide::Old
                } else {
                    GitDiffAnchorSide::New
                };
            }
        }
    }

    pub(in crate::tui) fn toolbar_summary(
        &self,
        document: &GitDiffDocument,
        presentation: Option<&GitDiffPresentation>,
        hunks: &[usize],
        totals: (usize, usize),
    ) -> DiffToolbarSummary {
        let total_hunks = hunks.len();
        let current = self.hunk_index.filter(|index| *index < total_hunks);
        let current_hunk_display = current.map_or(0, |index| index + 1);
        let previous_hunk_enabled = current
            .is_some_and(|index| index > 0 || self.selection_after_hunk(document, presentation));
        let next_hunk_enabled = current.map_or(total_hunks > 0, |index| index + 1 < total_hunks);
        DiffToolbarSummary {
            layout_mode: self.layout_mode,
            collapse_unchanged: self.collapse_unchanged,
            added_lines: totals.0,
            deleted_lines: totals.1,
            current_hunk_display,
            total_hunks,
            previous_hunk_enabled,
            next_hunk_enabled,
        }
    }

    fn current_presentation<'a>(
        &self,
        document: &GitDiffDocument,
        width: u16,
        visual: Option<&DiffVisualMetrics<'a>>,
    ) -> Option<Cow<'a, GitDiffPresentation>> {
        if document.large {
            return visual.map(|metrics| Cow::Borrowed(metrics.presentation));
        }
        Some(Cow::Owned(GitDiffPresentation::new(
            document,
            self.layout_mode,
            self.collapse_unchanged,
            &self.revealed_ranges,
            width,
        )))
    }

    fn position_at_source(
        &mut self,
        document: &GitDiffDocument,
        presentation: &GitDiffPresentation,
        source: usize,
    ) {
        self.ensure_visible = true;
        self.continuation = 0;
        self.reading_position = None;
        self.cursor = presentation.hunk_start(source);
        self.scroll = presentation
            .display_index_for_source(source.saturating_sub(DIFF_HUNK_CONTEXT))
            .unwrap_or(self.cursor)
            .min(self.cursor);
        self.update_anchors(document, presentation);
    }

    fn update_anchors(&mut self, document: &GitDiffDocument, presentation: &GitDiffPresentation) {
        let anchored = |index, previous: Option<&GitDiffAnchor>| {
            let mut anchor = anchor_for_display_row(document, presentation.rows.get(index)?);
            if presentation.layout == EffectiveGitDiffLayout::Split
                && anchor.side == GitDiffAnchorSide::Both
                && let Some(old) = previous
                && old.old_line == anchor.old_line
                && old.new_line == anchor.new_line
                && matches!(old.side, GitDiffAnchorSide::New | GitDiffAnchorSide::Old)
            {
                anchor.side = old.side;
            }
            Some(anchor)
        };
        self.cursor_anchor = anchored(self.cursor, self.cursor_anchor.as_ref());
        self.viewport_anchor = anchored(self.scroll, self.viewport_anchor.as_ref());
    }

    fn apply_selection(
        &mut self,
        ctx: &DiffCommandContext<'_>,
        target: impl FnOnce(&GitDiffPresentation) -> usize,
    ) -> DiffCommandEffect {
        let GitDiffContent::Diff(document) = ctx.content else {
            return DiffCommandEffect::None;
        };
        let Some(presentation) =
            self.current_presentation(document, ctx.width, ctx.visual.as_ref())
        else {
            return DiffCommandEffect::None;
        };
        let index = target(&presentation);
        if self.select_display_row(
            document,
            &presentation,
            ctx.visual.as_ref().map(|v| v.hunks),
            index,
            ctx.viewport_height,
        ) {
            DiffCommandEffect::StateChanged
        } else {
            DiffCommandEffect::None
        }
    }

    fn select_display_row(
        &mut self,
        document: &GitDiffDocument,
        presentation: &GitDiffPresentation,
        cached_hunks: Option<&[usize]>,
        index: usize,
        viewport_height: usize,
    ) -> bool {
        if presentation.rows.is_empty() {
            return false;
        }
        self.ensure_visible = true;
        self.continuation = 0;
        self.reading_position = None;
        self.cursor = index.min(presentation.rows.len() - 1);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        }
        if self.cursor >= self.scroll.saturating_add(viewport_height.max(1)) {
            self.scroll = self
                .cursor
                .saturating_add(1)
                .saturating_sub(viewport_height.max(1));
        }
        self.update_hunk_index(
            document,
            cached_hunks,
            presentation.rows[self.cursor].source_index(),
        );
        self.update_anchors(document, presentation);
        true
    }

    fn update_hunk_index(
        &mut self,
        document: &GitDiffDocument,
        cached_hunks: Option<&[usize]>,
        source: usize,
    ) {
        if let Some(hunks) = cached_hunks {
            self.hunk_index = hunks
                .partition_point(|&start| start <= source)
                .checked_sub(1);
        } else {
            self.hunk_index = diff_hunk_starts(&document.rows)
                .take_while(|&start| start <= source)
                .count()
                .checked_sub(1);
        }
    }

    fn selection_after_hunk(
        &self,
        document: &GitDiffDocument,
        presentation: Option<&GitDiffPresentation>,
    ) -> bool {
        if let Some(presentation) = presentation
            && let Some(row) = presentation.rows.get(self.cursor)
        {
            return document.rows[row.source_index()].kind == DiffRowKind::Unchanged;
        }
        let Some(anchor) = &self.cursor_anchor else {
            return false;
        };
        document.rows.iter().any(|row| {
            row.kind == DiffRowKind::Unchanged
                && row.left.as_ref().map(|line| line.number) == anchor.old_line
                && row.right.as_ref().map(|line| line.number) == anchor.new_line
        })
    }
}

fn effective_git_diff_layout(
    mode: GitDiffLayoutMode,
    document: &GitDiffDocument,
    width: u16,
) -> EffectiveGitDiffLayout {
    let pane = width / 2;
    let left_code = pane
        .saturating_sub(2)
        .saturating_sub(diff_line_number_width(document, DiffSide::Left) as u16)
        .saturating_sub(3);
    let right_code = pane
        .saturating_sub(2)
        .saturating_sub(diff_line_number_width(document, DiffSide::Right) as u16)
        .saturating_sub(3);
    let code_width = left_code.min(right_code);
    match mode {
        GitDiffLayoutMode::Unified => EffectiveGitDiffLayout::Unified,
        GitDiffLayoutMode::Split if code_width >= DIFF_PINNED_SPLIT_CODE_WIDTH => {
            EffectiveGitDiffLayout::Split
        }
        GitDiffLayoutMode::Auto if code_width >= DIFF_AUTO_SPLIT_CODE_WIDTH => {
            EffectiveGitDiffLayout::Split
        }
        GitDiffLayoutMode::Auto | GitDiffLayoutMode::Split => EffectiveGitDiffLayout::Unified,
    }
}

fn git_diff_folded_source_rows(
    document: &GitDiffDocument,
    collapse: bool,
    revealed: &[Range<usize>],
) -> Vec<GitDiffDisplayRow> {
    if !collapse
        || document
            .rows
            .iter()
            .all(|row| row.kind == DiffRowKind::Unchanged)
    {
        return (0..document.rows.len())
            .map(|source_index| GitDiffDisplayRow::Source {
                source_index,
                side: GitDiffAnchorSide::Both,
            })
            .collect();
    }
    let mut hidden = Vec::new();
    let mut index = 0;
    while index < document.rows.len() {
        if document.rows[index].kind != DiffRowKind::Unchanged {
            index += 1;
            continue;
        }
        let start = index;
        while index < document.rows.len() && document.rows[index].kind == DiffRowKind::Unchanged {
            index += 1;
        }
        let end = index;
        let hidden_start = if start == 0 {
            start
        } else {
            start.saturating_add(DIFF_FOLD_CONTEXT)
        };
        let hidden_end = if end == document.rows.len() {
            end
        } else {
            end.saturating_sub(DIFF_FOLD_CONTEXT)
        };
        if hidden_end.saturating_sub(hidden_start) >= DIFF_MIN_HIDDEN_ROWS {
            hidden.push(hidden_start..hidden_end);
        }
    }
    let mut fragments = hidden;
    for reveal in revealed {
        let mut next = Vec::new();
        for range in fragments {
            if reveal.end <= range.start || reveal.start >= range.end {
                next.push(range);
                continue;
            }
            if range.start < reveal.start {
                next.push(range.start..reveal.start.min(range.end));
            }
            if reveal.end < range.end {
                next.push(reveal.end.max(range.start)..range.end);
            }
        }
        fragments = next;
    }
    fragments.retain(|range| !range.is_empty());
    fragments.sort_by_key(|range| range.start);
    let mut rows = Vec::new();
    let mut source = 0;
    for range in fragments {
        while source < range.start {
            rows.push(GitDiffDisplayRow::Source {
                source_index: source,
                side: GitDiffAnchorSide::Both,
            });
            source += 1;
        }
        rows.push(GitDiffDisplayRow::Placeholder {
            start: range.start,
            end: range.end,
        });
        source = range.end;
    }
    while source < document.rows.len() {
        rows.push(GitDiffDisplayRow::Source {
            source_index: source,
            side: GitDiffAnchorSide::Both,
        });
        source += 1;
    }
    rows
}

fn anchor_for_display_row(document: &GitDiffDocument, row: &GitDiffDisplayRow) -> GitDiffAnchor {
    match row {
        GitDiffDisplayRow::Source { source_index, side } => {
            let source = &document.rows[*source_index];
            GitDiffAnchor {
                old_line: source.left.as_ref().map(|line| line.number),
                new_line: source.right.as_ref().map(|line| line.number),
                side: *side,
            }
        }
        GitDiffDisplayRow::Placeholder { start, .. } => {
            let source = document.rows.get(*start);
            GitDiffAnchor {
                old_line: source.and_then(|row| row.left.as_ref().map(|line| line.number)),
                new_line: source.and_then(|row| row.right.as_ref().map(|line| line.number)),
                side: GitDiffAnchorSide::Placeholder,
            }
        }
    }
}

fn resolve_git_diff_anchor(
    document: &GitDiffDocument,
    presentation: &GitDiffPresentation,
    anchor: &GitDiffAnchor,
) -> Option<usize> {
    let exact = presentation.rows.iter().position(|row| {
        let candidate = anchor_for_display_row(document, row);
        candidate.old_line == anchor.old_line
            && candidate.new_line == anchor.new_line
            && candidate.side == anchor.side
    });
    if exact.is_some() {
        return exact;
    }
    presentation
        .rows
        .iter()
        .enumerate()
        .min_by_key(|(_, row)| {
            let candidate = anchor_for_display_row(document, row);
            let old = anchor
                .old_line
                .zip(candidate.old_line)
                .map_or(usize::MAX / 4, |(a, b)| a.abs_diff(b));
            let new = anchor
                .new_line
                .zip(candidate.new_line)
                .map_or(usize::MAX / 4, |(a, b)| a.abs_diff(b));
            let preferred = match anchor.side {
                GitDiffAnchorSide::New => new,
                GitDiffAnchorSide::Old => old,
                _ => old.min(new),
            };
            (old.min(new), preferred, candidate.side != anchor.side)
        })
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::{
        DiffCommand, DiffCommandContext, DiffCommandEffect, DiffPendingNavigation,
        DiffToolbarSummary, DiffVisualMetrics, GitDiffNavigationState, GitDiffPresentation,
        GitDiffVisualMap, effective_git_diff_layout, git_diff_folded_source_rows,
    };
    use crate::tui::diff_view::model::{
        DiffLine, DiffRow, DiffRowKind, EffectiveGitDiffLayout, FoldRevealDirection, GitDiffAnchor,
        GitDiffAnchorSide, GitDiffContent, GitDiffDisplayRow, GitDiffDocument, GitDiffLayoutMode,
        align_diff_lines, diff_hunk_starts, diff_line_totals,
    };
    use camino::Utf8PathBuf;
    use std::ops::Range;
    use std::sync::Arc;

    fn line(number: usize, text: &str) -> DiffLine {
        DiffLine {
            number,
            text: text.to_owned(),
        }
    }

    fn unchanged(number: usize) -> DiffRow {
        DiffRow {
            left: Some(line(number, "same")),
            right: Some(line(number, "same")),
            kind: DiffRowKind::Unchanged,
        }
    }

    fn modified(number: usize) -> DiffRow {
        DiffRow {
            left: Some(line(number, "old")),
            right: Some(line(number, "new")),
            kind: DiffRowKind::Modified,
        }
    }

    fn document(rows: Vec<DiffRow>) -> GitDiffDocument {
        GitDiffDocument {
            large: false,
            clean: false,
            newline_note: String::new(),
            left_title: "base:file.rs".to_owned(),
            right_title: "result:file.rs".to_owned(),
            left_path: Some(Utf8PathBuf::from("file.rs")),
            right_path: Some(Utf8PathBuf::from("file.rs")),
            rows,
        }
    }

    fn diff_context<'a>(
        content: &'a GitDiffContent,
        width: u16,
        viewport_height: usize,
    ) -> DiffCommandContext<'a> {
        DiffCommandContext {
            content,
            width,
            viewport_height,
            waiting: false,
            is_picker_target: false,
            can_refresh: false,
            visual: None,
        }
    }

    fn placeholder_ranges(rows: &[GitDiffDisplayRow]) -> Vec<Range<usize>> {
        rows.iter()
            .filter_map(|row| match row {
                GitDiffDisplayRow::Placeholder { start, end } => Some(*start..*end),
                GitDiffDisplayRow::Source { .. } => None,
            })
            .collect()
    }

    #[test]
    fn adaptive_layout_honors_auto_and_pinned_split_floors() {
        let document = document(vec![modified(1)]);
        assert_eq!(
            effective_git_diff_layout(GitDiffLayoutMode::Auto, &document, 92),
            EffectiveGitDiffLayout::Split
        );
        assert_eq!(
            effective_git_diff_layout(GitDiffLayoutMode::Auto, &document, 91),
            EffectiveGitDiffLayout::Unified
        );
        assert_eq!(
            effective_git_diff_layout(GitDiffLayoutMode::Split, &document, 36),
            EffectiveGitDiffLayout::Split
        );
        assert_eq!(
            effective_git_diff_layout(GitDiffLayoutMode::Split, &document, 35),
            EffectiveGitDiffLayout::Unified
        );
        assert_eq!(
            effective_git_diff_layout(GitDiffLayoutMode::Unified, &document, 200),
            EffectiveGitDiffLayout::Unified
        );
    }

    #[test]
    fn diff_grouped_hunk_starts_before_leading_addition() {
        let doc = document(align_diff_lines(
            &["alpha1", "beta1", "same", "end"].map(String::from),
            &["ZZZ", "alpha2", "beta2", "same", "tail"].map(String::from),
        ));
        assert_eq!(doc.rows[0].kind, DiffRowKind::Added);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        let presentation = GitDiffPresentation::new(
            &doc,
            nav.layout_mode,
            nav.collapse_unchanged,
            &nav.revealed_ranges,
            70,
        );
        assert_eq!(presentation.display_index_for_source(0), Some(2));
        assert_eq!((nav.cursor, nav.scroll), (0, 0));
        assert_eq!(
            nav.apply(
                DiffCommand::NavigateHunk { delta: 1 },
                &diff_context(&content, 70, 1)
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(nav.cursor, 6);
        assert_eq!(
            nav.apply(
                DiffCommand::NavigateHunk { delta: -1 },
                &diff_context(&content, 70, 1)
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!((nav.cursor, nav.scroll), (0, 0));
        assert_eq!(nav.cursor_anchor.unwrap().old_line, Some(1));
    }

    #[test]
    fn diff_restore_separated_pair_by_saved_side() {
        let doc = document(align_diff_lines(&["old".into()], &["new".into()]));
        let content = GitDiffContent::Diff(Arc::new(doc));
        let mut nav = GitDiffNavigationState::for_content(&content);
        for width in [70, 140] {
            nav.cursor_anchor = Some(GitDiffAnchor {
                old_line: Some(1),
                new_line: Some(1),
                side: GitDiffAnchorSide::New,
            });
            nav.viewport_anchor = Some(GitDiffAnchor {
                old_line: Some(1),
                new_line: Some(1),
                side: GitDiffAnchorSide::Old,
            });
            nav.remap_anchors(&content, width);
            assert_eq!((nav.cursor, nav.scroll), (1, 0));
        }
    }

    #[test]
    fn diff_grouped_navigation_keeps_new_side_across_resize_and_fold() {
        let mut rows = vec![modified(1), modified(2)];
        rows.extend((3..20).map(unchanged));
        rows.push(modified(20));
        let doc = document(rows);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        let narrow = GitDiffPresentation::new(
            &doc,
            nav.layout_mode,
            nav.collapse_unchanged,
            &nav.revealed_ranges,
            70,
        );
        assert_eq!(
            narrow.rows[..4]
                .iter()
                .map(GitDiffDisplayRow::source_index)
                .collect::<Vec<_>>(),
            [0, 1, 0, 1]
        );
        assert_eq!(narrow.display_index_for_source(1), Some(1));
        nav.apply(
            DiffCommand::SelectDisplayRow { display_index: 2 },
            &diff_context(&content, 70, 1),
        );
        let saved = nav.cursor_anchor.clone();
        nav.remap_anchors(&content, 140);
        assert_eq!((nav.cursor, nav.scroll), (0, 0));
        nav.remap_anchors(&content, 70);
        assert_eq!((nav.cursor, nav.scroll), (2, 2));
        assert_eq!(nav.cursor_anchor, saved);
        nav.apply(DiffCommand::ToggleCollapse, &diff_context(&content, 70, 1));
        assert_eq!(nav.cursor_anchor, saved);
        nav.apply(
            DiffCommand::NavigateHunk { delta: 1 },
            &diff_context(&content, 70, 1),
        );
        assert_eq!(nav.cursor_anchor.unwrap().old_line, Some(20));
    }

    #[test]
    fn unified_projection_emits_modified_old_then_new() {
        let document = document(vec![unchanged(1), modified(2)]);
        let presentation =
            GitDiffPresentation::new(&document, GitDiffLayoutMode::Unified, false, &[], 120);
        assert_eq!(
            presentation.rows,
            vec![
                GitDiffDisplayRow::Source {
                    source_index: 0,
                    side: GitDiffAnchorSide::Both
                },
                GitDiffDisplayRow::Source {
                    source_index: 1,
                    side: GitDiffAnchorSide::Old
                },
                GitDiffDisplayRow::Source {
                    source_index: 1,
                    side: GitDiffAnchorSide::New
                },
            ]
        );
    }

    #[test]
    fn folding_preserves_three_context_lines_at_all_boundaries() {
        let mut leading = (1..=10).map(unchanged).collect::<Vec<_>>();
        leading.push(modified(11));
        assert_eq!(
            placeholder_ranges(&git_diff_folded_source_rows(&document(leading), true, &[])),
            vec![0..7]
        );

        let mut interior = vec![modified(1)];
        interior.extend((2..=11).map(unchanged));
        interior.push(modified(12));
        assert_eq!(
            placeholder_ranges(&git_diff_folded_source_rows(&document(interior), true, &[])),
            vec![4..8]
        );

        let mut trailing = vec![modified(1)];
        trailing.extend((2..=11).map(unchanged));
        assert_eq!(
            placeholder_ranges(&git_diff_folded_source_rows(&document(trailing), true, &[])),
            vec![4..11]
        );
    }

    #[test]
    fn folding_uses_four_line_threshold_and_keeps_unchanged_only_files_visible() {
        let mut below = vec![modified(1)];
        below.extend((2..=10).map(unchanged));
        below.push(modified(11));
        assert!(
            placeholder_ranges(&git_diff_folded_source_rows(&document(below), true, &[]))
                .is_empty()
        );

        let unchanged_only = document((1..=40).map(unchanged).collect());
        assert_eq!(
            git_diff_folded_source_rows(&unchanged_only, true, &[]).len(),
            40
        );
    }

    #[test]
    fn placeholder_reveals_twenty_rows_from_each_edge_or_all() {
        let mut rows = (1..=50).map(unchanged).collect::<Vec<_>>();
        rows.push(modified(51));
        let document = document(rows);
        let content = GitDiffContent::Diff(Arc::new(document.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        let presentation = GitDiffPresentation::new(
            &document,
            nav.layout_mode,
            nav.collapse_unchanged,
            &nav.revealed_ranges,
            120,
        );
        let placeholder_index = presentation
            .rows
            .iter()
            .position(|row| matches!(row, GitDiffDisplayRow::Placeholder { .. }))
            .unwrap();
        nav.apply(
            DiffCommand::RevealFold {
                display_index: Some(placeholder_index),
                direction: FoldRevealDirection::Upper,
            },
            &diff_context(&content, 120, 1),
        );
        assert_eq!(nav.revealed_ranges, vec![0..20]);

        nav.revealed_ranges.clear();
        nav.apply(
            DiffCommand::RevealFold {
                display_index: Some(placeholder_index),
                direction: FoldRevealDirection::Lower,
            },
            &diff_context(&content, 120, 1),
        );
        assert_eq!(nav.revealed_ranges, vec![27..47]);

        nav.revealed_ranges.clear();
        nav.apply(
            DiffCommand::RevealFold {
                display_index: Some(placeholder_index),
                direction: FoldRevealDirection::All,
            },
            &diff_context(&content, 120, 1),
        );
        assert_eq!(nav.revealed_ranges, vec![0..47]);
    }

    #[test]
    fn diff_commands_handle_layout_collapse_refresh_and_picker_effects() {
        let mut rows = vec![modified(1)];
        rows.extend((2..=15).map(unchanged));
        rows.push(modified(16));
        let doc = document(rows);
        let content = GitDiffContent::Diff(Arc::new(doc));
        let mut nav = GitDiffNavigationState::for_content(&content);

        assert_eq!(nav.layout_mode, GitDiffLayoutMode::Auto);
        assert_eq!(
            nav.apply(
                DiffCommand::CycleLayoutMode,
                &diff_context(&content, 120, 8)
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(nav.layout_mode, GitDiffLayoutMode::Split);
        assert_eq!(
            nav.apply(
                DiffCommand::SetLayoutMode(GitDiffLayoutMode::Unified),
                &diff_context(&content, 120, 8)
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(nav.layout_mode, GitDiffLayoutMode::Unified);

        let anchor_before = nav.cursor_anchor.clone();
        assert_eq!(
            nav.apply(DiffCommand::ToggleCollapse, &diff_context(&content, 120, 8)),
            DiffCommandEffect::StateChanged
        );
        assert!(!nav.collapse_unchanged);
        assert_eq!(nav.cursor_anchor, anchor_before);

        assert_eq!(
            nav.apply(DiffCommand::RequestRefresh, &diff_context(&content, 120, 8)),
            DiffCommandEffect::None
        );
        let mut refreshable = diff_context(&content, 120, 8);
        refreshable.can_refresh = true;
        assert_eq!(
            nav.apply(DiffCommand::RequestRefresh, &refreshable),
            DiffCommandEffect::RequestRefresh
        );

        let picker_content = GitDiffContent::Picker(Arc::new(vec![
            "dir/alpha.rs".to_owned(),
            "dir/beta.rs".to_owned(),
            "dir/gamma.rs".to_owned(),
        ]));
        let mut picker_nav = GitDiffNavigationState::for_content(&picker_content);
        let picker_ctx = DiffCommandContext {
            content: &picker_content,
            width: 80,
            viewport_height: 10,
            waiting: false,
            is_picker_target: true,
            can_refresh: false,
            visual: None,
        };
        assert_eq!(
            picker_nav.apply(DiffCommand::PickerPushChar('a'), &picker_ctx),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(picker_nav.filter, "a");
        assert_eq!(
            picker_nav.apply(
                DiffCommand::MoveCursor {
                    delta: 1,
                    amount: 1
                },
                &picker_ctx
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(picker_nav.cursor, 1);
        assert_eq!(
            picker_nav.apply(DiffCommand::PickerConfirm, &picker_ctx),
            DiffCommandEffect::OpenUntrackedFile("dir/beta.rs".to_owned())
        );
        assert_eq!(
            picker_nav.apply(DiffCommand::PickerPopChar, &picker_ctx),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(picker_nav.filter, "");
        assert_eq!(picker_nav.cursor, 0);
        assert_eq!(
            picker_nav.apply(
                DiffCommand::SelectDisplayRow { display_index: 2 },
                &picker_ctx
            ),
            DiffCommandEffect::OpenUntrackedFile("dir/gamma.rs".to_owned())
        );
        assert_eq!(
            picker_nav.apply(DiffCommand::PickerClose, &picker_ctx),
            DiffCommandEffect::CloseTab
        );
    }

    #[test]
    fn pending_navigation_flushes_and_preserves_reading_position_and_clamping() {
        let rows = (1..=6).map(modified).collect::<Vec<_>>();
        let doc = document(rows);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        nav.height = 3;
        nav.layout_mode = GitDiffLayoutMode::Split;
        nav.collapse_unchanged = false;

        let waiting_ctx = DiffCommandContext {
            content: &content,
            width: 120,
            viewport_height: 3,
            waiting: true,
            is_picker_target: false,
            can_refresh: false,
            visual: None,
        };
        assert_eq!(
            nav.apply(
                DiffCommand::MoveCursor {
                    delta: 1,
                    amount: 2
                },
                &waiting_ctx
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(
            nav.apply(
                DiffCommand::Scroll {
                    delta: 1,
                    amount: 2
                },
                &waiting_ctx
            ),
            DiffCommandEffect::StateChanged
        );
        assert!(nav.pending_nav.pending());
        assert_eq!(nav.pending_wheel.delta, 2);

        let presentation = GitDiffPresentation::new(
            &doc,
            nav.layout_mode,
            nav.collapse_unchanged,
            &nav.revealed_ranges,
            120,
        );
        let hunks = diff_hunk_starts(&doc.rows).collect::<Vec<_>>();
        let visual_map = GitDiffVisualMap::from_heights(vec![2, 3, 2, 2, 2, 2]);
        let row_starts = vec![
            [vec![10], vec![12]],
            [vec![10, 20], vec![12, 24]],
            [vec![10], vec![12]],
            [vec![10], vec![12]],
            [vec![10], vec![12]],
            [vec![10], vec![12]],
        ];
        let metrics = DiffVisualMetrics {
            presentation: &presentation,
            visual_map: &visual_map,
            hunks: &hunks,
            row_starts: &row_starts,
        };

        nav.reconcile_after_layout(&content, &metrics);
        assert!(!nav.pending_nav.pending());
        assert_eq!(nav.pending_wheel.delta, 0);
        assert_eq!(nav.cursor, 2);
        // cursor 2 starts at visual row 5; ensure_visible brings top to 3 (row 1, offset 1);
        // pending_wheel +2 shifts top to 5 (row 2, offset 0).
        assert_eq!((nav.scroll, nav.continuation), (2, 0));

        // Scroll onto a wrapped continuation line and verify reading_position restores across widths.
        nav.set_visual_top(&content, &metrics, 4);
        assert_eq!((nav.scroll, nav.continuation), (1, 2));
        assert_eq!(nav.reading_position, Some((0, 20)));
        assert_eq!(
            nav.viewport_anchor.as_ref().map(|a| a.side),
            Some(GitDiffAnchorSide::Old)
        );
        let narrower_starts = vec![
            [vec![8], vec![8]],
            [vec![8, 16, 24], vec![8, 16, 24]],
            [vec![8], vec![8]],
            [vec![8], vec![8]],
            [vec![8], vec![8]],
            [vec![8], vec![8]],
        ];
        nav.sync_continuation_from_reading_position(&narrower_starts);
        assert_eq!(nav.continuation, 2);

        // Non-destructive clamping: growing viewport height without ensure_visible or wheel preserves scroll.
        nav.scroll = 5;
        nav.continuation = 0;
        nav.ensure_visible = false;
        nav.height = 10;
        nav.reconcile_after_layout(&content, &metrics);
        assert_eq!(nav.scroll, 5);
    }

    #[test]
    fn toolbar_summary_reports_hunk_enablement_and_line_totals() {
        let doc = document(vec![modified(1), unchanged(2), modified(3)]);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        nav.collapse_unchanged = false;
        let presentation = GitDiffPresentation::new(
            &doc,
            nav.layout_mode,
            nav.collapse_unchanged,
            &nav.revealed_ranges,
            120,
        );
        let hunks = diff_hunk_starts(&doc.rows).collect::<Vec<_>>();
        let totals = diff_line_totals(&doc);

        assert_eq!(
            nav.toolbar_summary(&doc, Some(&presentation), &hunks, totals),
            DiffToolbarSummary {
                layout_mode: GitDiffLayoutMode::Auto,
                collapse_unchanged: false,
                added_lines: 2,
                deleted_lines: 2,
                current_hunk_display: 1,
                total_hunks: 2,
                previous_hunk_enabled: false,
                next_hunk_enabled: true,
            }
        );

        // Moving onto unchanged context after hunk 0 enables previous-hunk jump back to hunk 0.
        nav.apply(
            DiffCommand::SelectDisplayRow { display_index: 1 },
            &diff_context(&content, 120, 5),
        );
        let summary = nav.toolbar_summary(&doc, Some(&presentation), &hunks, totals);
        assert!(summary.previous_hunk_enabled);
        assert!(summary.next_hunk_enabled);

        // Jumping to the last hunk disables next-hunk.
        nav.apply(
            DiffCommand::NavigateHunk { delta: 1 },
            &diff_context(&content, 120, 5),
        );
        let summary = nav.toolbar_summary(&doc, Some(&presentation), &hunks, totals);
        assert_eq!(summary.current_hunk_display, 2);
        assert!(summary.previous_hunk_enabled);
        assert!(!summary.next_hunk_enabled);
    }

    #[test]
    fn reveal_fold_invalid_targets_preserve_cursor_and_large_docs_update_anchors() {
        let mut rows = (1..=30).map(unchanged).collect::<Vec<_>>();
        rows.push(modified(31));
        let doc = document(rows);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        let original_cursor = nav.cursor;

        // Non-placeholder and out-of-bounds display_index must not mutate cursor or revealed_ranges.
        assert_eq!(
            nav.apply(
                DiffCommand::RevealFold {
                    display_index: Some(original_cursor),
                    direction: FoldRevealDirection::Upper,
                },
                &diff_context(&content, 120, 8),
            ),
            DiffCommandEffect::None
        );
        assert_eq!(nav.cursor, original_cursor);
        assert!(nav.revealed_ranges.is_empty());

        assert_eq!(
            nav.apply(
                DiffCommand::RevealFold {
                    display_index: Some(999),
                    direction: FoldRevealDirection::All,
                },
                &diff_context(&content, 120, 8),
            ),
            DiffCommandEffect::None
        );
        assert_eq!(nav.cursor, original_cursor);
        assert!(nav.revealed_ranges.is_empty());

        // Large document RevealFold uses cached presentation and records anchors without rebuilding.
        let mut large_doc = doc;
        large_doc.large = true;
        let large_content = GitDiffContent::Diff(Arc::new(large_doc.clone()));
        let mut large_nav = GitDiffNavigationState::for_content(&large_content);
        large_nav.ensure_visible = false;
        let presentation = GitDiffPresentation::new(
            &large_doc,
            large_nav.layout_mode,
            large_nav.collapse_unchanged,
            &large_nav.revealed_ranges,
            120,
        );
        let placeholder_index = presentation
            .rows
            .iter()
            .position(|row| matches!(row, GitDiffDisplayRow::Placeholder { .. }))
            .expect("placeholder row");
        let hunks = diff_hunk_starts(&large_doc.rows).collect::<Vec<_>>();
        let visual_map = GitDiffVisualMap::from_heights(vec![1; presentation.rows.len()]);
        let row_starts = vec![[Vec::new(), Vec::new()]; presentation.rows.len()];
        let ctx = DiffCommandContext {
            content: &large_content,
            width: 120,
            viewport_height: 8,
            waiting: false,
            is_picker_target: false,
            can_refresh: false,
            visual: Some(DiffVisualMetrics {
                presentation: &presentation,
                visual_map: &visual_map,
                hunks: &hunks,
                row_starts: &row_starts,
            }),
        };
        assert_eq!(
            large_nav.apply(
                DiffCommand::RevealFold {
                    display_index: Some(placeholder_index),
                    direction: FoldRevealDirection::Lower,
                },
                &ctx,
            ),
            DiffCommandEffect::StateChanged
        );
        assert_eq!(large_nav.cursor, placeholder_index);
        assert_eq!(large_nav.revealed_ranges, vec![7..27]);
        assert!(large_nav.ensure_visible);
        assert_eq!(
            large_nav.cursor_anchor,
            Some(GitDiffAnchor {
                old_line: Some(27),
                new_line: Some(27),
                side: GitDiffAnchorSide::Both,
            })
        );
        assert_eq!(large_nav.viewport_anchor, large_nav.cursor_anchor);
    }

    #[test]
    fn zero_delta_empty_docs_large_unwrapped_scroll_and_pending_shift_bounds() {
        let mut pending = DiffPendingNavigation::default();
        pending.shift(1, usize::MAX);
        assert_eq!(pending.delta, isize::MAX);
        pending.clear();
        pending.shift(-1, usize::MAX);
        assert_eq!(pending.delta, -isize::MAX);

        let doc = document(vec![modified(1), modified(2), modified(3)]);
        let content = GitDiffContent::Diff(Arc::new(doc.clone()));
        let mut nav = GitDiffNavigationState::for_content(&content);
        nav.apply(
            DiffCommand::SelectDisplayRow { display_index: 2 },
            &diff_context(&content, 120, 5),
        );
        let (cursor_before, scroll_before) = (nav.cursor, nav.scroll);
        for cmd in [
            DiffCommand::MoveCursor {
                delta: 0,
                amount: 2,
            },
            DiffCommand::MoveCursor {
                delta: 1,
                amount: 0,
            },
            DiffCommand::Scroll {
                delta: 0,
                amount: 2,
            },
            DiffCommand::Scroll {
                delta: -1,
                amount: 0,
            },
        ] {
            assert_eq!(
                nav.apply(cmd, &diff_context(&content, 120, 5)),
                DiffCommandEffect::None
            );
        }
        assert_eq!((nav.cursor, nav.scroll), (cursor_before, scroll_before));

        let picker_content = GitDiffContent::Picker(Arc::new(vec!["a.rs".into(), "b.rs".into()]));
        let mut picker_nav = GitDiffNavigationState::for_content(&picker_content);
        picker_nav.cursor = 1;
        let picker_ctx = DiffCommandContext {
            content: &picker_content,
            width: 80,
            viewport_height: 5,
            waiting: false,
            is_picker_target: true,
            can_refresh: false,
            visual: None,
        };
        assert_eq!(
            picker_nav.apply(
                DiffCommand::MoveCursor {
                    delta: 0,
                    amount: 1
                },
                &picker_ctx
            ),
            DiffCommandEffect::None
        );
        assert_eq!(
            picker_nav.apply(
                DiffCommand::Scroll {
                    delta: 0,
                    amount: 1
                },
                &picker_ctx
            ),
            DiffCommandEffect::None
        );
        assert_eq!(picker_nav.cursor, 1);

        let empty_doc = document(Vec::new());
        let empty_content = GitDiffContent::Diff(Arc::new(empty_doc));
        let mut empty_nav = GitDiffNavigationState::for_content(&empty_content);
        for cmd in [
            DiffCommand::MoveCursor {
                delta: 1,
                amount: 1,
            },
            DiffCommand::CursorEdge { end: true },
            DiffCommand::SelectDisplayRow { display_index: 0 },
            DiffCommand::Scroll {
                delta: 1,
                amount: 1,
            },
        ] {
            assert_eq!(
                empty_nav.apply(cmd, &diff_context(&empty_content, 120, 5)),
                DiffCommandEffect::None
            );
        }

        let mut large_doc = doc;
        large_doc.large = true;
        let large_content = GitDiffContent::Diff(Arc::new(large_doc));
        let mut large_nav = GitDiffNavigationState::for_content(&large_content);
        assert_eq!(
            large_nav.apply(
                DiffCommand::Scroll {
                    delta: 1,
                    amount: 3
                },
                &diff_context(&large_content, 120, 5)
            ),
            DiffCommandEffect::None
        );
    }
}
