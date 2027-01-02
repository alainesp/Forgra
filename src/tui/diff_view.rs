pub(in crate::tui) mod conflict;
pub(in crate::tui) mod controller;
pub(in crate::tui) mod model;
mod saved;
mod tracked;

pub(super) use conflict::{ConflictDiff, ConflictDiffKind};
pub(super) use model::{
    AgentWorktreeDiffTarget, CheckpointSnapshotCache, DiffRowKind, DiffSide, FoldRevealDirection,
    GitDiffAnchor, GitDiffContent, GitDiffDocument, GitDiffLayoutMode, GitDiffTarget, SavedDiff,
    align_diff_lines, diff_emphasis_ranges, diff_hunk_starts, diff_line_totals,
    git_diff_fallback_message, normalized_git_object_path, uses_saved_checkpoint_diff,
};
#[cfg(test)]
pub(super) use model::{
    DIFF_INTRALINE_DIFF_BYTE_LIMIT, DiffLine, DiffRow, GitDiffAnchorSide, load_git_diff_content,
    load_git_diff_target_content,
};

use self::controller::{
    DiffCommand, DiffCommandContext, DiffCommandEffect, DiffPendingNavigation, DiffToolbarSummary,
    DiffVisualMetrics, GitDiffNavigationState, GitDiffPresentation, GitDiffVisualMap,
};
use self::model::{
    DiffDisplayRowToken, DiffEmphasisTone, DiffPlaceholderToken, DiffRowTone, DiffSideCellToken,
    DiffUnifiedRowToken, EffectiveGitDiffLayout, GitDiffDisplayRow, SnapshotInfo,
    compact_git_diff_tab_titles, dedupe_changed_file_paths, diff_display_row_token,
    diff_line_number_width, diff_row_side, filtered_files, load_diff, split_diff_inline_segments,
    target_checkpoint_key,
};
use crate::artifacts::read_json;
use crate::tui::app::TuiApp;
use crate::tui::config::{DiffTint, IconMode, ThemePalette};
use crate::tui::git_panel::{
    GitChangeEntry, GitCommitFile, GitFileStatus, git_path_label, load_git_commit_files,
};
use crate::tui::preview_layout;
use crate::tui::shared::{display_width, soft_wrap_line, soft_wrap_with_offsets};
use crate::tui::shell::{
    GitDiffControlAction, GitDiffControlHit, GitDiffFoldHit, GitDiffRowHit, ImplementReturn,
    PromptSettingsContinuation, focused_panel_block, spans_width, truncate_spans_to_width,
};
use crate::tui::state::FocusPane;
use crate::tui::syntax::{highlight_lines_with_backgrounds, style_with_bg};
use crate::tui::tabs::{MainTab, MainTabKind, TabOpenMode};
use crate::tui::terminal::wake_active_event_loop;
use crate::workflows::types::{ImplementationResult, UserQuestionPresentation};
use anyhow::{Context, Result, anyhow, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(super) struct GitDiffTab {
    pub(super) target: GitDiffTarget,
    pub(super) destination: Option<Box<ImplementReturn>>,
    snapshot: SnapshotInfo,
    pending: Option<Arc<OnceLock<GitDiffTab>>>,
    queued: bool,
    active: bool,
    checkpoint_loaded: bool,
    warning: Option<String>,
    syntax: Option<Arc<DiffSyntax>>,
    recolor: Option<Box<PendingSyntax>>,
    failed_palette: Option<Box<ThemePalette>>,
    continuation: usize,
    reading_position: Option<(usize, usize)>,
    height: usize,
    wrapped: Option<Arc<CachedWrap>>,
    layout: Box<DiffLayout>,
    ensure_visible: bool,
    filter: String,
    pending_nav: DiffPendingNavigation,
    pending_wheel: DiffPendingNavigation,
    pub(super) title: String,
    pub(super) content: GitDiffContent,
    pub(super) scroll: usize,
    pub(super) hunk_index: Option<usize>,
    pub(super) layout_mode: GitDiffLayoutMode,
    pub(super) collapse_unchanged: bool,
    pub(super) cursor: usize,
    pub(super) cursor_anchor: Option<GitDiffAnchor>,
    pub(super) viewport_anchor: Option<GitDiffAnchor>,
    pub(super) revealed_ranges: Vec<Range<usize>>,
}

struct NavGuard<'a> {
    scroll: &'a mut usize,
    continuation: &'a mut usize,
    reading_position: &'a mut Option<(usize, usize)>,
    height: &'a mut usize,
    hunk_index: &'a mut Option<usize>,
    layout_mode: &'a mut GitDiffLayoutMode,
    collapse_unchanged: &'a mut bool,
    cursor: &'a mut usize,
    cursor_anchor: &'a mut Option<GitDiffAnchor>,
    viewport_anchor: &'a mut Option<GitDiffAnchor>,
    revealed_ranges: &'a mut Vec<Range<usize>>,
    ensure_visible: &'a mut bool,
    filter: &'a mut String,
    pending_nav: &'a mut DiffPendingNavigation,
    pending_wheel: &'a mut DiffPendingNavigation,
    state: GitDiffNavigationState,
}

impl Drop for NavGuard<'_> {
    fn drop(&mut self) {
        *self.scroll = self.state.scroll;
        *self.continuation = self.state.continuation;
        *self.reading_position = self.state.reading_position;
        *self.height = self.state.height;
        *self.hunk_index = self.state.hunk_index;
        *self.layout_mode = self.state.layout_mode;
        *self.collapse_unchanged = self.state.collapse_unchanged;
        *self.cursor = self.state.cursor;
        *self.cursor_anchor = self.state.cursor_anchor.take();
        *self.viewport_anchor = self.state.viewport_anchor.take();
        *self.revealed_ranges = std::mem::take(&mut self.state.revealed_ranges);
        *self.ensure_visible = self.state.ensure_visible;
        *self.filter = std::mem::take(&mut self.state.filter);
        *self.pending_nav = std::mem::take(&mut self.state.pending_nav);
        *self.pending_wheel = std::mem::take(&mut self.state.pending_wheel);
    }
}

#[derive(Debug, Clone)]
enum WrappedDiffLines {
    Split {
        left: Vec<Vec<Line<'static>>>,
        right: Vec<Vec<Line<'static>>>,
    },
    Unified(Vec<Vec<Line<'static>>>),
}

#[derive(Debug, Clone)]
struct WrappedGitDiffRows {
    starts: Vec<[Vec<usize>; 2]>,
    lines: WrappedDiffLines,
    visual_map: GitDiffVisualMap,
}

#[derive(Debug, Clone)]
struct PendingSyntax {
    palette: ThemePalette,
    result: Arc<OnceLock<Option<Arc<DiffSyntax>>>>,
}

#[derive(Debug)]
struct DiffSyntax {
    palette: ThemePalette,
    left: Vec<Vec<Span<'static>>>,
    right: Vec<Vec<Span<'static>>>,
}

#[derive(Debug)]
struct CachedWrap {
    colored: bool,
    totals: (usize, usize),
    hunks: Vec<usize>,
    ascii: bool,
    width: u16,
    palette: ThemePalette,
    mode: GitDiffLayoutMode,
    collapsed: bool,
    reveals: Vec<Range<usize>>,
    presentation: Arc<GitDiffPresentation>,
    rows: WrappedGitDiffRows,
}

impl CachedWrap {
    fn visual_metrics(&self) -> DiffVisualMetrics<'_> {
        DiffVisualMetrics {
            presentation: &self.presentation,
            visual_map: &self.rows.visual_map,
            hunks: &self.hunks,
            row_starts: &self.rows.starts,
        }
    }
}

type ColorKey = (
    u16,
    ThemePalette,
    bool,
    GitDiffLayoutMode,
    bool,
    Vec<Range<usize>>,
);

type DiffKey = (
    u16,
    ThemePalette,
    bool,
    GitDiffLayoutMode,
    bool,
    Vec<Range<usize>>,
    Option<GitDiffAnchor>,
    Option<GitDiffAnchor>,
    Option<(usize, usize)>,
);

#[derive(Debug, Default, Clone)]
struct DiffLayout {
    job: preview_layout::Job<DiffKey, Box<GitDiffTab>>,
    colors: preview_layout::Job<ColorKey, Arc<CachedWrap>>,
    previous: Option<Arc<GitDiffTab>>,
}

impl DiffSyntax {
    fn prepare(doc: &GitDiffDocument, palette: ThemePalette) -> Arc<Self> {
        Arc::new(Self {
            palette,
            left: highlighted_diff_side_lines(doc, DiffSide::Left, palette),
            right: highlighted_diff_side_lines(doc, DiffSide::Right, palette),
        })
    }
}

impl GitDiffTab {
    fn with_nav_mut<R>(
        &mut self,
        f: impl FnOnce(&mut GitDiffNavigationState, &GitDiffContent, Option<&CachedWrap>) -> R,
    ) -> R {
        let mut guard = NavGuard {
            state: GitDiffNavigationState {
                scroll: self.scroll,
                continuation: self.continuation,
                reading_position: self.reading_position,
                height: self.height,
                hunk_index: self.hunk_index,
                layout_mode: self.layout_mode,
                collapse_unchanged: self.collapse_unchanged,
                cursor: self.cursor,
                cursor_anchor: self.cursor_anchor.take(),
                viewport_anchor: self.viewport_anchor.take(),
                revealed_ranges: std::mem::take(&mut self.revealed_ranges),
                ensure_visible: self.ensure_visible,
                filter: std::mem::take(&mut self.filter),
                pending_nav: std::mem::take(&mut self.pending_nav),
                pending_wheel: std::mem::take(&mut self.pending_wheel),
            },
            scroll: &mut self.scroll,
            continuation: &mut self.continuation,
            reading_position: &mut self.reading_position,
            height: &mut self.height,
            hunk_index: &mut self.hunk_index,
            layout_mode: &mut self.layout_mode,
            collapse_unchanged: &mut self.collapse_unchanged,
            cursor: &mut self.cursor,
            cursor_anchor: &mut self.cursor_anchor,
            viewport_anchor: &mut self.viewport_anchor,
            revealed_ranges: &mut self.revealed_ranges,
            ensure_visible: &mut self.ensure_visible,
            filter: &mut self.filter,
            pending_nav: &mut self.pending_nav,
            pending_wheel: &mut self.pending_wheel,
        };
        f(&mut guard.state, &self.content, self.wrapped.as_deref())
    }

    fn nav_state_snapshot(&self) -> GitDiffNavigationState {
        GitDiffNavigationState {
            scroll: self.scroll,
            continuation: self.continuation,
            reading_position: self.reading_position,
            height: self.height,
            hunk_index: self.hunk_index,
            layout_mode: self.layout_mode,
            collapse_unchanged: self.collapse_unchanged,
            cursor: self.cursor,
            cursor_anchor: self.cursor_anchor.clone(),
            viewport_anchor: self.viewport_anchor.clone(),
            revealed_ranges: self.revealed_ranges.clone(),
            ensure_visible: self.ensure_visible,
            filter: self.filter.clone(),
            pending_nav: self.pending_nav.clone(),
            pending_wheel: self.pending_wheel.clone(),
        }
    }

    fn execute_command(
        &mut self,
        command: DiffCommand,
        width: u16,
        viewport_height: usize,
    ) -> DiffCommandEffect {
        let waiting = self.waiting();
        let is_picker_target = self.target.path().ends_with('/');
        let can_refresh = matches!(self.target, GitDiffTarget::Worktree(_));
        self.with_nav_mut(|nav, content, wrapped| {
            let ctx = DiffCommandContext {
                content,
                width,
                viewport_height,
                waiting,
                is_picker_target,
                can_refresh,
                visual: wrapped.map(CachedWrap::visual_metrics),
            };
            nav.apply(command, &ctx)
        })
    }

    // A row can reuse a bulk tab before or after the worktree read fails.
    // Only a row request carries a return destination and a saved fallback.
    pub(super) fn retry_unavailable_approval(&mut self) {
        if self.destination.is_some()
            && matches!(self.content, GitDiffContent::Unreadable(_))
            && let GitDiffTarget::AgentWorktree(t) = &self.target
            && let Some(sequence) = t.sequence
        {
            self.target = GitDiffTarget::Saved(Box::new(SavedDiff {
                task: t.task_id,
                step: t.step_id.clone(),
                sequence,
                path: t.path.clone(),
                live: Some(t.as_ref().clone()),
            }));
            self.queued = true;
        }
    }

    #[cfg(test)]
    pub(super) fn prepare_syntax(&mut self, palette: ThemePalette) {
        if let GitDiffContent::Diff(doc) = &self.content {
            self.syntax = Some(DiffSyntax::prepare(doc, palette));
        }
    }

    pub(super) fn new(target: GitDiffTarget, content: GitDiffContent) -> Self {
        let nav = GitDiffNavigationState::for_content(&content);
        Self {
            target,
            destination: None,
            snapshot: SnapshotInfo::default(),
            pending: None,
            queued: false,
            active: false,
            checkpoint_loaded: false,
            warning: None,
            syntax: None,
            recolor: None,
            failed_palette: None,
            continuation: nav.continuation,
            reading_position: nav.reading_position,
            height: nav.height,
            wrapped: None,
            layout: Default::default(),
            ensure_visible: nav.ensure_visible,
            filter: nav.filter,
            pending_nav: nav.pending_nav,
            pending_wheel: nav.pending_wheel,
            title: String::new(),
            content,
            scroll: nav.scroll,
            hunk_index: nav.hunk_index,
            layout_mode: nav.layout_mode,
            collapse_unchanged: nav.collapse_unchanged,
            cursor: nav.cursor,
            cursor_anchor: nav.cursor_anchor,
            viewport_anchor: nav.viewport_anchor,
            revealed_ranges: nav.revealed_ranges,
        }
    }

    pub(super) fn large(&self) -> bool {
        matches!(&self.content, GitDiffContent::Diff(doc) if doc.large)
    }

    pub(super) fn preparing(&self) -> bool {
        self.layout.job.loading || self.layout.colors.loading
    }

    pub(super) fn replace_for_branch(&mut self, mut fresh: Self) {
        self.layout.job.use_cached();
        fresh.layout.job = std::mem::take(&mut self.layout.job);
        *self = fresh;
    }

    pub(super) fn evict_layout(&mut self) {
        self.wrapped = None;
        self.syntax = None;
        self.recolor = None;
        self.layout.colors.use_cached();
        self.layout.job.use_cached();
        self.layout.previous = None;
    }

    fn waiting(&self) -> bool {
        (self.large() && (self.wrapped.is_none() || self.layout.job.loading))
            || ((self.queued || self.pending.is_some()) && self.wrapped.is_none())
    }
}

pub(super) fn build_git_diff_tab(target: GitDiffTarget) -> GitDiffTab {
    let mut tab = GitDiffTab::new(target, GitDiffContent::Unsupported("Loading diff…".into()));
    tab.queued = true;
    tab
}

pub(super) type PendingHistory = Arc<OnceLock<Result<Vec<GitCommitFile>, String>>>;
type DiffJob = Box<dyn FnOnce() + Send>;

fn submit_diff(job: DiffJob) {
    static WORKERS: OnceLock<mpsc::Sender<DiffJob>> = OnceLock::new();
    let pool = WORKERS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DiffJob>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..3 {
            let queue = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let Ok(job) = queue.lock().unwrap().recv() else {
                        break;
                    };
                    job();
                    wake_active_event_loop();
                }
            });
        }
        tx
    });
    let _ = pool.send(job);
}

pub(super) fn apply_reloaded_git_diff_tab(diff: &mut GitDiffTab, reloaded: GitDiffTab) {
    diff.warning = match (&diff.target, &reloaded.content) {
        (GitDiffTarget::Worktree(entry), GitDiffContent::Diff(doc)) if doc.clean => {
            Some(format!("No {} changes", entry.status.diff_label()))
        }
        _ => None,
    };
    if let GitDiffContent::Unreadable(message) = &reloaded.content
        && matches!(
            diff.content,
            GitDiffContent::Diff(_) | GitDiffContent::Picker(_)
        )
    {
        let checkpoint_target = matches!(&diff.target, GitDiffTarget::AgentWorktree(_))
            || matches!(&diff.target, GitDiffTarget::Saved(target) if target.live.is_some());
        if !checkpoint_target {
            diff.warning = Some(format!("Refresh failed: {message}"));
            return;
        }
    }
    if let (GitDiffContent::Diff(old), GitDiffContent::Diff(new)) =
        (&diff.content, &reloaded.content)
        && old == new
    {
        return;
    }
    let had_diff = matches!(diff.content, GitDiffContent::Diff(_));
    diff.layout.job.use_cached();
    if reloaded.large() && diff.wrapped.is_some() {
        let mut previous = diff.clone();
        *previous.layout = Default::default();
        diff.layout.previous = Some(Arc::new(previous));
    } else if !reloaded.large() {
        diff.layout.previous = None;
    }
    diff.wrapped = None;
    diff.recolor = None;
    diff.failed_palette = None;
    diff.layout.colors.use_cached();
    diff.snapshot = reloaded.snapshot;
    diff.syntax = reloaded.syntax;
    diff.content = reloaded.content;
    diff.with_nav_mut(|nav, content, _| {
        nav.apply_reload(
            had_diff,
            content,
            reloaded.scroll,
            reloaded.hunk_index,
            reloaded.cursor,
        );
    });
}

pub(super) fn restore_git_diff_tab_position(
    diff: &mut GitDiffTab,
    layout_mode: GitDiffLayoutMode,
    collapse_unchanged: bool,
    cursor_anchor: Option<GitDiffAnchor>,
    viewport_anchor: Option<GitDiffAnchor>,
) {
    diff.with_nav_mut(|nav, content, _| {
        nav.restore_position(
            content,
            layout_mode,
            collapse_unchanged,
            cursor_anchor,
            viewport_anchor,
        );
    });
}

pub(super) fn navigate_git_diff_hunk(diff: &mut GitDiffTab, delta: isize, width: u16) {
    let _ = diff.execute_command(DiffCommand::NavigateHunk { delta }, width, 1);
}

pub(super) fn scroll_git_diff_tab(diff: &mut GitDiffTab, delta: isize, amount: usize, width: u16) {
    let viewport_height = diff.height;
    let _ = diff.execute_command(
        DiffCommand::Scroll { delta, amount },
        width,
        viewport_height,
    );
}

impl TuiApp {
    pub(super) fn render_git_diff_tab(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        diff: &GitDiffTab,
        pane_focused: bool,
    ) {
        if let Some(previous) = &diff.layout.previous {
            let mut preview = (**previous).clone();
            preview.warning = Some(
                if diff.layout.job.failed {
                    "Layout failed"
                } else {
                    "Refreshing..."
                }
                .into(),
            );
            self.render_git_diff_tab(frame, area, tab_id, &preview, pane_focused);
            return;
        }
        let mut area = area;
        if let Some(message) = diff.warning.as_deref().or_else(|| {
            if diff.layout.job.failed {
                return Some("Layout failed");
            }
            (diff.pending.is_some() && matches!(diff.content, GitDiffContent::Diff(_)))
                .then_some("Refreshing…")
        }) {
            frame.render_widget(
                Paragraph::new(message),
                Rect::new(area.x, area.y, area.width, 1),
            );
            area.y = area.y.saturating_add(1);
            area.height = area.height.saturating_sub(1);
        }
        match &diff.content {
            GitDiffContent::Picker(files) => {
                let block = focused_panel_block(
                    format!("Find: {}  Enter open · Esc close", diff.filter),
                    pane_focused,
                    self.palette,
                );
                let inner = block.inner(area);
                frame.render_widget(block, area);
                let start = diff
                    .cursor
                    .saturating_add(1)
                    .saturating_sub(inner.height as usize);
                if filtered_files(files, &diff.filter).next().is_none() {
                    frame.render_widget(Paragraph::new("No matching files"), inner);
                }
                for (i, path) in filtered_files(files, &diff.filter)
                    .enumerate()
                    .skip(start)
                    .take(inner.height as usize)
                {
                    let row = Rect::new(inner.x, inner.y + (i - start) as u16, inner.width, 1);
                    let style = if i == diff.cursor {
                        Style::default()
                            .fg(self.palette.selection_fg)
                            .bg(self.palette.selection_bg)
                    } else {
                        Style::default()
                    };
                    frame.render_widget(Paragraph::new(git_path_label(path)).style(style), row);
                    self.layout.git_diff_row_hits.push(GitDiffRowHit {
                        tab_id,
                        display_index: i,
                        area: row,
                    });
                }
            }
            GitDiffContent::Diff(document) => {
                if let GitDiffTarget::Saved(saved) = &diff.target
                    && let Some(n) = saved.step.strip_prefix("rework-")
                    && area.height > 1
                {
                    frame.render_widget(
                        Paragraph::new(format!("Rework #{n} · cumulative snapshot")),
                        Rect { height: 1, ..area },
                    );
                    area.y += 1;
                    area.height -= 1;
                }
                let height = diff_note_height(document, area.width).min(area.height);
                if height > 0 {
                    frame.render_widget(
                        Paragraph::new(diff_note_lines(document, area.width)),
                        Rect { height, ..area },
                    );
                    area.y += height;
                    area.height -= height;
                }
                self.render_git_diff_document(frame, area, tab_id, diff, document, pane_focused);
            }
            content => {
                let mut message = git_diff_fallback_message(content);
                if diff.snapshot.saved
                    && matches!(
                        content,
                        GitDiffContent::Binary | GitDiffContent::TooLarge(_)
                    )
                {
                    message.insert_str(0, "Saved snapshot · ");
                }
                frame.render_widget(
                    Paragraph::new(message)
                        .wrap(ratatui::widgets::Wrap { trim: false })
                        .block(focused_panel_block(
                            "git change",
                            pane_focused,
                            self.palette,
                        )),
                    area,
                );
            }
        }
    }

    fn render_git_diff_document(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        diff: &GitDiffTab,
        document: &GitDiffDocument,
        pane_focused: bool,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(0)])
            .split(area);
        let Some(cache) = &diff.wrapped else {
            frame.render_widget(
                Paragraph::new(if diff.layout.job.failed {
                    "Layout failed"
                } else {
                    "Loading preview..."
                }),
                area,
            );
            return;
        };
        let presentation = &cache.presentation;
        let wrapped = &cache.rows;
        let raw_visual = wrapped
            .visual_map
            .clamped_visual_row(diff.scroll, diff.continuation);
        let summary = diff.nav_state_snapshot().toolbar_summary(
            document,
            Some(presentation),
            &cache.hunks,
            cache.totals,
        );
        self.render_git_diff_toolbar(frame, sections[0], tab_id, summary);
        let content = sections[1];

        match presentation.layout {
            EffectiveGitDiffLayout::Split => {
                let panes = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(content);
                let left_block =
                    focused_panel_block(document.left_title.clone(), pane_focused, self.palette);
                let right_block =
                    focused_panel_block(document.right_title.clone(), pane_focused, self.palette);
                let left_inner = left_block.inner(panes[0]);
                let right_inner = right_block.inner(panes[1]);
                let viewport_height = usize::from(left_inner.height.min(right_inner.height));
                let visual = raw_visual.min(
                    wrapped
                        .visual_map
                        .total_rows
                        .saturating_sub(viewport_height),
                );
                frame.render_widget(left_block, panes[0]);
                frame.render_widget(right_block, panes[1]);
                self.render_git_diff_lines(
                    frame,
                    left_inner,
                    wrapped,
                    Some(DiffSide::Left),
                    visual,
                    diff.cursor,
                );
                self.render_git_diff_lines(
                    frame,
                    right_inner,
                    wrapped,
                    Some(DiffSide::Right),
                    visual,
                    diff.cursor,
                );
                self.register_git_diff_row_hits(
                    tab_id,
                    Rect::new(
                        left_inner.x,
                        left_inner.y,
                        right_inner
                            .x
                            .saturating_add(right_inner.width)
                            .saturating_sub(left_inner.x),
                        left_inner.height.min(right_inner.height),
                    ),
                    presentation,
                    &wrapped.visual_map,
                    visual,
                    Some((right_inner.x, right_inner.width)),
                );
            }
            EffectiveGitDiffLayout::Unified => {
                let title = format!("{} → {}", document.left_title, document.right_title);
                let block = focused_panel_block(title, pane_focused, self.palette);
                let inner = block.inner(content);
                let visual = raw_visual.min(
                    wrapped
                        .visual_map
                        .total_rows
                        .saturating_sub(usize::from(inner.height)),
                );
                frame.render_widget(block, content);
                self.render_git_diff_lines(frame, inner, wrapped, None, visual, diff.cursor);
                self.register_git_diff_row_hits(
                    tab_id,
                    inner,
                    presentation,
                    &wrapped.visual_map,
                    visual,
                    None,
                );
            }
        }
    }

    fn render_git_diff_toolbar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        summary: DiffToolbarSummary,
    ) {
        if area.width == 0 {
            return;
        }
        let compact = area.width < 80;
        let labels = if compact {
            [
                ("A", GitDiffControlAction::LayoutAuto),
                ("S", GitDiffControlAction::LayoutSplit),
                ("U", GitDiffControlAction::LayoutUnified),
            ]
        } else {
            [
                ("Auto", GitDiffControlAction::LayoutAuto),
                ("Split", GitDiffControlAction::LayoutSplit),
                ("Unified", GitDiffControlAction::LayoutUnified),
            ]
        };
        let mut x = area.x;
        for (label, action) in labels {
            let selected = matches!(
                (summary.layout_mode, action),
                (GitDiffLayoutMode::Auto, GitDiffControlAction::LayoutAuto)
                    | (GitDiffLayoutMode::Split, GitDiffControlAction::LayoutSplit)
                    | (
                        GitDiffLayoutMode::Unified,
                        GitDiffControlAction::LayoutUnified
                    )
            );
            x = self.render_git_diff_toolbar_control(
                frame, area, tab_id, x, label, action, true, selected,
            );
        }
        let fold_label = if compact {
            if summary.collapse_unchanged {
                "Exp"
            } else {
                "Col"
            }
        } else if summary.collapse_unchanged {
            "Expand"
        } else {
            "Collapse"
        };
        x = self.render_git_diff_toolbar_control(
            frame,
            area,
            tab_id,
            x.saturating_add(1),
            fold_label,
            GitDiffControlAction::ToggleCollapse,
            true,
            summary.collapse_unchanged,
        );

        let previous = diff_previous_icon(self.icon_mode);
        let next = diff_next_icon(self.icon_mode);
        let count = format!("{}/{}", summary.current_hunk_display, summary.total_hunks);
        let nav_width = display_width(previous) + display_width(&count) + display_width(next) + 2;
        let nav_x = area
            .x
            .saturating_add(area.width)
            .saturating_sub(nav_width as u16);
        let totals_label = format!("+{} / -{}", summary.added_lines, summary.deleted_lines);
        let totals_width = display_width(&totals_label);
        if x.saturating_add(totals_width as u16).saturating_add(2) <= nav_x {
            frame.buffer_mut().set_string(
                x.saturating_add(1),
                area.y,
                &totals_label,
                self.palette.muted_style(),
            );
        }
        if x < nav_x {
            self.render_git_diff_toolbar_control(
                frame,
                area,
                tab_id,
                nav_x,
                previous,
                GitDiffControlAction::PreviousHunk,
                summary.previous_hunk_enabled,
                false,
            );
            let count_x = nav_x.saturating_add(display_width(previous) as u16 + 1);
            frame
                .buffer_mut()
                .set_string(count_x, area.y, &count, self.palette.muted_style());
            let next_x = count_x.saturating_add(display_width(&count) as u16 + 1);
            self.render_git_diff_toolbar_control(
                frame,
                area,
                tab_id,
                next_x,
                next,
                GitDiffControlAction::NextHunk,
                summary.next_hunk_enabled,
                false,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_git_diff_toolbar_control(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        tab_id: u64,
        x: u16,
        label: &str,
        action: GitDiffControlAction,
        enabled: bool,
        selected: bool,
    ) -> u16 {
        let width = display_width(label) as u16;
        if width == 0 || x.saturating_add(width) > area.x.saturating_add(area.width) {
            return x;
        }
        let style = if selected {
            Style::default()
                .fg(self.palette.selection_fg)
                .bg(self.palette.selection_bg)
        } else {
            diff_control_style(enabled, self.palette)
        };
        frame.buffer_mut().set_string(x, area.y, label, style);
        self.layout.git_diff_control_hits.push(GitDiffControlHit {
            tab_id,
            action,
            x_start: x,
            x_end: x.saturating_add(width).saturating_sub(1),
            y: area.y,
            enabled,
        });
        x.saturating_add(width).saturating_add(1)
    }

    fn render_git_diff_lines(
        &self,
        frame: &mut Frame<'_>,
        inner: Rect,
        wrapped: &WrappedGitDiffRows,
        side: Option<DiffSide>,
        top: usize,
        cursor: usize,
    ) {
        let selected =
            wrapped.visual_map.visual_start(cursor)..wrapped.visual_map.visual_start(cursor + 1);
        for screen_row in 0..inner.height {
            let visual_row = top + usize::from(screen_row);
            let Some(line) = wrapped.visual_line(side, visual_row) else {
                break;
            };
            let mut highlighted;
            let line = if selected.contains(&visual_row) {
                highlighted = line.clone();
                if let Some(gutter) = highlighted.spans.first_mut() {
                    gutter.style = Style::default()
                        .fg(self.palette.selection_fg)
                        .bg(self.palette.selection_bg);
                }
                &highlighted
            } else {
                line
            };
            frame
                .buffer_mut()
                .set_line(inner.x, inner.y + screen_row, line, inner.width);
        }
    }

    fn register_git_diff_row_hits(
        &mut self,
        tab_id: u64,
        area: Rect,
        presentation: &GitDiffPresentation,
        visual_map: &GitDiffVisualMap,
        scroll: usize,
        secondary_fold: Option<(u16, u16)>,
    ) {
        let visual_scroll = scroll;
        let Some((scroll, _)) = visual_map.visual_row(visual_scroll) else {
            return;
        };
        for (display_index, row) in presentation.rows.iter().enumerate().skip(scroll) {
            let start = visual_map
                .visual_start(display_index)
                .saturating_sub(visual_scroll);
            if start >= area.height as usize {
                break;
            }
            let end = visual_map
                .visual_start(display_index + 1)
                .saturating_sub(visual_scroll)
                .min(area.height as usize);
            let row_area = Rect::new(
                area.x,
                area.y.saturating_add(start as u16),
                area.width,
                (end.saturating_sub(start)).max(1) as u16,
            );
            self.layout.git_diff_row_hits.push(GitDiffRowHit {
                tab_id,
                display_index,
                area: row_area,
            });
            if matches!(row, GitDiffDisplayRow::Placeholder { .. }) {
                register_git_diff_fold_hits(
                    &mut self.layout.git_diff_fold_hits,
                    tab_id,
                    display_index,
                    row_area,
                );
                if let Some((x, width)) = secondary_fold {
                    register_git_diff_fold_hits(
                        &mut self.layout.git_diff_fold_hits,
                        tab_id,
                        display_index,
                        Rect::new(x, row_area.y, width, row_area.height),
                    );
                }
            }
        }
    }

    fn dispatch_git_diff_command(
        &mut self,
        tab_id: u64,
        command: DiffCommand,
        viewport_height: usize,
    ) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        let effect = {
            let Some(diff) = self.git_diff_tab_mut(tab_id) else {
                return;
            };
            diff.execute_command(command, width, viewport_height)
        };
        match effect {
            DiffCommandEffect::None | DiffCommandEffect::StateChanged => {}
            DiffCommandEffect::OpenUntrackedFile(path) => {
                self.close_tab_by_id(tab_id);
                self.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Untracked, path));
            }
            DiffCommandEffect::CloseTab => {
                self.close_tab_by_id(tab_id);
            }
            DiffCommandEffect::RequestRefresh => {
                if let Some(diff) = self.git_diff_tab_mut(tab_id) {
                    diff.queued = true;
                }
            }
        }
    }

    pub(super) fn navigate_git_diff_tab_hunk(&mut self, tab_id: u64, delta: isize) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        if let Some(diff) = self.git_diff_tab_mut(tab_id) {
            navigate_git_diff_hunk(diff, delta, width);
        }
    }

    pub(super) fn set_git_diff_tab_layout(&mut self, tab_id: u64, mode: GitDiffLayoutMode) {
        self.dispatch_git_diff_command(tab_id, DiffCommand::SetLayoutMode(mode), 1);
    }

    pub(super) fn toggle_git_diff_tab_collapse(&mut self, tab_id: u64) {
        self.dispatch_git_diff_command(tab_id, DiffCommand::ToggleCollapse, 1);
    }

    pub(super) fn select_git_diff_tab_row(&mut self, tab_id: u64, display_index: usize) {
        let viewport_height = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map_or(1, |pane| {
                usize::from(pane.content.height.saturating_sub(4)).max(1)
            });
        self.dispatch_git_diff_command(
            tab_id,
            DiffCommand::SelectDisplayRow { display_index },
            viewport_height,
        );
    }

    pub(super) fn reveal_git_diff_tab_fold(
        &mut self,
        tab_id: u64,
        display_index: usize,
        direction: FoldRevealDirection,
    ) {
        self.dispatch_git_diff_command(
            tab_id,
            DiffCommand::RevealFold {
                display_index: Some(display_index),
                direction,
            },
            1,
        );
    }

    fn git_diff_area_width_for_tab(&self, tab_id: u64) -> u16 {
        self.layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map_or(0, |pane| pane.content.width)
    }

    pub(super) fn prepare_git_diff_tab_for_render(&mut self, tab_id: u64, area: Rect) {
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let Some(diff) = self.git_diff_tab_mut(tab_id) else {
            return;
        };
        diff.height = usize::from(area.height.saturating_sub(
            if diff.warning.is_some() || diff.pending.is_some() {
                4
            } else {
                3
            },
        ))
        .max(1);
        let GitDiffContent::Diff(doc) = &diff.content else {
            return;
        };
        diff.height = diff
            .height
            .saturating_sub(usize::from(diff_note_height(doc, area.width)))
            .max(1);
        if !diff.wrapped.as_ref().is_some_and(|c| {
            c.ascii == ascii
                && c.width == area.width
                && c.palette == palette
                && c.mode == diff.layout_mode
                && c.collapsed == diff.collapse_unchanged
                && c.reveals == diff.revealed_ranges
        }) {
            if doc.large {
                diff.layout.colors.use_cached();
                let key = (
                    area.width,
                    palette,
                    ascii,
                    diff.layout_mode,
                    diff.collapse_unchanged,
                    diff.revealed_ranges.clone(),
                    // The worker remaps these anchors. Selection and hunk jumps
                    // on the previous presentation supersede that remapping.
                    diff.cursor_anchor.clone(),
                    diff.viewport_anchor.clone(),
                    diff.reading_position,
                );
                let mut snapshot = diff.clone();
                *snapshot.layout = Default::default();
                snapshot.wrapped = None;
                snapshot.pending = None;
                let Some(prepared) = diff.layout.job.request(key, move || {
                    snapshot.syntax = None;
                    build_wrap(&mut snapshot, area.width, palette, ascii);
                    Box::new(snapshot)
                }) else {
                    return;
                };
                diff.wrapped = prepared.wrapped;
                diff.cursor = prepared.cursor;
                diff.scroll = prepared.scroll;
                diff.continuation = prepared.continuation;
                diff.cursor_anchor = prepared.cursor_anchor;
                diff.viewport_anchor = prepared.viewport_anchor;
                diff.with_nav_mut(|nav, _, wrapped| {
                    if let Some(cache) = wrapped {
                        nav.sync_hunk_index_from_presentation(&cache.presentation, &cache.hunks);
                    }
                });
                diff.layout.previous = None;
            } else {
                build_wrap(diff, area.width, palette, ascii);
            }
        } else if diff.layout.job.loading || diff.layout.job.failed {
            diff.layout.job.use_cached();
        }
        if !diff.wrapped.as_ref().unwrap().colored
            && diff.syntax.as_ref().is_some_and(|s| s.palette == palette)
            && diff.pending.is_none()
            && !diff.queued
        {
            // Only swap the rows. Navigation can continue on the plain layout
            // while this job runs, including scrolling within a wrapped line.
            let key = (
                area.width,
                palette,
                ascii,
                diff.layout_mode,
                diff.collapse_unchanged,
                diff.revealed_ranges.clone(),
            );
            let mut snapshot = diff.clone();
            *snapshot.layout = Default::default();
            snapshot.wrapped = None;
            let color_rows = move || {
                build_wrap(&mut snapshot, area.width, palette, ascii);
                snapshot.wrapped.unwrap()
            };
            let colored = if diff.large() {
                diff.layout.colors.request(key, color_rows)
            } else {
                Some(color_rows())
            };
            if let Some(cache) = colored {
                diff.wrapped = Some(cache);
            }
        }
        diff.with_nav_mut(|nav, content, wrapped| {
            if let Some(cache) = wrapped {
                nav.reconcile_after_layout(content, &cache.visual_metrics());
            }
        });
    }

    pub(super) fn git_diff_tab_mut(&mut self, tab_id: u64) -> Option<&mut GitDiffTab> {
        self.tab_mut_by_id(tab_id)
            .and_then(|tab| match &mut tab.kind {
                MainTabKind::GitDiff(diff) => Some(diff),
                _ => None,
            })
    }

    pub(super) fn open_git_diff_tab(&mut self, entry: GitChangeEntry) {
        self.open_diff_with_mode(GitDiffTarget::Worktree(entry), TabOpenMode::Permanent);
    }

    pub(super) fn open_git_commit_diff_tab(&mut self, file: GitCommitFile) {
        self.open_diff_with_mode(
            GitDiffTarget::CommitFile(Box::new(file)),
            TabOpenMode::Permanent,
        );
    }

    pub(super) fn open_diff_with_mode(&mut self, target: GitDiffTarget, mode: TabOpenMode) {
        if self.request_prompt_settings_continuation(PromptSettingsContinuation::OpenDiff(
            Box::new(target.clone()),
            mode,
        )) {
            self.focus_pane = FocusPane::Main;
            return;
        }
        if let Some(tab_id) = self.find_tab_in_active_pane(
            |tab| matches!(&tab.kind, MainTabKind::GitDiff(diff) if diff.target == target),
        ) {
            self.activate_document_tab(tab_id, mode);
            if let Some(diff) = self.git_diff_tab_mut(tab_id)
                && matches!(diff.target, GitDiffTarget::Worktree(_))
            {
                diff.queued = true;
            }
            return;
        }
        self.push_document_tab(MainTabKind::GitDiff(build_git_diff_tab(target)), mode);
    }

    pub(in crate::tui) fn open_implementation_checkpoint_diff_tabs(
        &mut self,
        task_id: Uuid,
        question_step_id: &str,
    ) -> Result<usize> {
        let run = self
            .recent_task(task_id)
            .ok_or_else(|| anyhow!("task {task_id} is unavailable"))?;
        let pending_question = run
            .metadata
            .step(question_step_id)
            .and_then(|step| step.pending_question.as_deref())
            .ok_or_else(|| anyhow!("checkpoint question is not pending"))?;
        let question_path = run.task_dir.join(pending_question);
        let question_value: serde_json::Value = read_json(&question_path)
            .with_context(|| format!("reading checkpoint question {}", question_path))?;
        let presentation = question_value
            .get("presentation")
            .cloned()
            .map(serde_json::from_value::<UserQuestionPresentation>)
            .transpose()
            .with_context(|| format!("parsing checkpoint presentation {}", question_path))?
            .ok_or_else(|| anyhow!("checkpoint question has no presentation"))?;
        let UserQuestionPresentation::Checkpoint { step } = presentation else {
            bail!("checkpoint is not an implementation result checkpoint");
        };
        let implementation = run
            .metadata
            .step(&step)
            .context("implementation step unavailable")?;
        let artifact_path = implementation
            .artifact
            .as_deref()
            .map(|path| run.task_dir.join(path))
            .ok_or_else(|| anyhow!("implementation result artifact is unavailable"))?;
        let result: ImplementationResult = read_json(&artifact_path)
            .with_context(|| format!("reading implementation result artifact {}", artifact_path))?;
        let changed_files = dedupe_changed_file_paths(&result.changed_files);
        if changed_files.is_empty() {
            bail!("implementation result does not list changed files");
        }
        let sequence = run
            .metadata
            .latest_step_execution(&step)
            .map(|e| e.sequence);
        if uses_saved_checkpoint_diff(implementation) {
            let sequence = sequence.context("missing implementation execution")?;
            let targets = changed_files.into_iter().map(|path| {
                GitDiffTarget::Saved(Box::new(SavedDiff {
                    task: task_id,
                    step: step.clone(),
                    sequence,
                    path,
                    live: None,
                }))
            });
            return Ok(self.open_checkpoint_diff_targets(targets));
        }
        let worktree = implementation
            .worktree
            .clone()
            .or_else(|| {
                run.metadata
                    .step(question_step_id)
                    .and_then(|step| step.worktree.clone())
            })
            .ok_or_else(|| anyhow!("task worktree for step '{step}' is unavailable"))?;
        if !worktree.exists() {
            bail!("task worktree for step '{step}' is unavailable: {worktree}");
        }
        let attempts = implementation.attempts;
        let pending_question = pending_question.to_owned();
        let targets = changed_files.into_iter().map(|path| {
            GitDiffTarget::AgentWorktree(Box::new(AgentWorktreeDiffTarget {
                task_id,
                sequence,
                step_id: step.clone(),
                execution: attempts,
                question_step: question_step_id.to_owned(),
                pending_question: pending_question.to_owned(),
                worktree_path: worktree.clone(),
                path,
                old_path: None,
            }))
        });
        Ok(self.open_checkpoint_diff_targets(targets))
    }

    fn open_checkpoint_diff_targets(
        &mut self,
        targets: impl ExactSizeIterator<Item = GitDiffTarget>,
    ) -> usize {
        let targets = targets.collect::<Vec<_>>();
        let opened = targets.len();
        if !targets.is_empty() {
            // Refreshing one checkpoint execution replaces its shared handle
            // and discards pending loads from the old snapshot without
            // disturbing unrelated tasks.
            let keys = targets
                .iter()
                .filter_map(target_checkpoint_key)
                .collect::<BTreeSet<_>>();
            let saved_keys = targets
                .iter()
                .filter_map(|target| match target {
                    GitDiffTarget::Saved(saved) if saved.live.is_none() => {
                        Some((saved.task, saved.step.clone(), saved.sequence))
                    }
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            if !keys.is_empty()
                && let Ok(mut cache) = self.checkpoint_snapshots.lock()
            {
                cache.invalidate(&keys);
            }
            for tab in &mut self.tabs {
                if let MainTabKind::GitDiff(diff) = &mut tab.kind {
                    let matches_saved = matches!(
                        &diff.target,
                        GitDiffTarget::Saved(saved)
                            if saved.live.is_none()
                                && saved_keys.contains(&(
                                    saved.task,
                                    saved.step.clone(),
                                    saved.sequence
                                ))
                    );
                    if target_checkpoint_key(&diff.target).is_some_and(|key| keys.contains(&key))
                        || matches_saved
                    {
                        diff.pending = None;
                        diff.queued = false;
                        diff.checkpoint_loaded = false;
                    }
                }
            }
        }
        let mut first_tab_id = None;
        for target in targets {
            let tab_id = self.open_implement_diff(target);
            // Only the first tab loads now; the rest load on activation via
            // the focused-tab queue in `service_diffs`.
            if first_tab_id.is_some()
                && let Some(MainTab {
                    kind: MainTabKind::GitDiff(diff),
                    ..
                }) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
            {
                diff.queued = false;
            }
            first_tab_id.get_or_insert(tab_id);
        }
        if let Some(tab_id) = first_tab_id
            && let Some(MainTab {
                kind: MainTabKind::GitDiff(diff),
                ..
            }) = self.tabs.iter_mut().find(|tab| tab.id == tab_id)
        {
            diff.queued = true;
        }
        self.refresh_git_diff_tab_titles();
        if let Some(tab_id) = first_tab_id {
            self.activate_tab_by_id(tab_id);
            self.focus_pane = FocusPane::Main;
        }
        opened
    }

    pub(super) fn open_implement_diff(&mut self, target: GitDiffTarget) -> u64 {
        self.find_tab_in_active_pane(|tab| {
            matches!(&tab.kind, MainTabKind::GitDiff(diff)
                if diff.target.same_execution(&target)
                    && (diff.target.path() == target.path()
                        || diff.snapshot.rename_alias.as_deref() == Some(target.path())))
        })
        .unwrap_or_else(|| self.push_tab(MainTabKind::GitDiff(build_git_diff_tab(target))))
    }

    pub(super) fn refresh_git_diff_tab_titles(&mut self) {
        let targets = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::GitDiff(diff) => Some(diff.target.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let titles = compact_git_diff_tab_titles(&targets);
        let mut titles = titles.into_iter();
        for tab in &mut self.tabs {
            if let MainTabKind::GitDiff(diff) = &mut tab.kind
                && let Some(title) = titles.next()
            {
                diff.title = title;
            }
        }
    }

    pub(super) fn handle_git_diff_tab_key(&mut self, key: KeyEvent) {
        let Some(active_tab) = self.active_tab_id() else {
            return;
        };
        let viewport_height = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(active_tab))
            .map_or(10, |pane| {
                usize::from(pane.content.height.saturating_sub(4)).max(1)
            });
        let (is_picker_target, page_height) = {
            let Some(MainTab {
                kind: MainTabKind::GitDiff(diff),
                ..
            }) = self.tab_by_id(active_tab)
            else {
                return;
            };
            (diff.target.path().ends_with('/'), diff.height)
        };
        let command = if is_picker_target {
            match key.code {
                KeyCode::Esc => Some(DiffCommand::PickerClose),
                KeyCode::Enter => Some(DiffCommand::PickerConfirm),
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    Some(DiffCommand::PickerPushChar(c))
                }
                KeyCode::Backspace => Some(DiffCommand::PickerPopChar),
                KeyCode::Up => Some(DiffCommand::MoveCursor {
                    delta: -1,
                    amount: 1,
                }),
                KeyCode::Down => Some(DiffCommand::MoveCursor {
                    delta: 1,
                    amount: 1,
                }),
                _ => None,
            }
        } else {
            match key.code {
                KeyCode::Char('r') if key.modifiers.is_empty() => Some(DiffCommand::RequestRefresh),
                KeyCode::Down => Some(DiffCommand::MoveCursor {
                    delta: 1,
                    amount: 1,
                }),
                KeyCode::Up => Some(DiffCommand::MoveCursor {
                    delta: -1,
                    amount: 1,
                }),
                KeyCode::PageDown => Some(DiffCommand::Scroll {
                    delta: 1,
                    amount: page_height,
                }),
                KeyCode::PageUp => Some(DiffCommand::Scroll {
                    delta: -1,
                    amount: page_height,
                }),
                KeyCode::Home => Some(DiffCommand::CursorEdge { end: false }),
                KeyCode::End => Some(DiffCommand::CursorEdge { end: true }),
                KeyCode::F(7) => Some(DiffCommand::NavigateHunk {
                    delta: if key.modifiers.contains(KeyModifiers::SHIFT) {
                        -1
                    } else {
                        1
                    },
                }),
                KeyCode::Char('v') if key.modifiers.is_empty() => {
                    Some(DiffCommand::CycleLayoutMode)
                }
                KeyCode::Char('c') if key.modifiers.is_empty() => Some(DiffCommand::ToggleCollapse),
                KeyCode::Left => Some(DiffCommand::RevealFold {
                    display_index: None,
                    direction: FoldRevealDirection::Upper,
                }),
                KeyCode::Enter => Some(DiffCommand::RevealFold {
                    display_index: None,
                    direction: FoldRevealDirection::All,
                }),
                KeyCode::Right => Some(DiffCommand::RevealFold {
                    display_index: None,
                    direction: FoldRevealDirection::Lower,
                }),
                _ => None,
            }
        };
        if let Some(command) = command {
            self.dispatch_git_diff_command(active_tab, command, viewport_height);
        }
    }

    pub(super) fn request_history_files(&mut self, sha: String, short: String) {
        let base = self.git_base_dir().to_owned();
        let slot = Arc::new(OnceLock::new());
        self.history_file_error = None;
        self.pending_history = Some((sha.clone(), slot.clone()));
        submit_diff(Box::new(move || {
            let _ =
                slot.set(load_git_commit_files(&base, &sha, &short).map_err(|e| format!("{e:#}")));
        }));
    }

    pub(super) fn loading_diffs(&self) -> bool {
        self.pending_history.is_some() || self.tabs.iter().any(|t| {
            matches!(
                &t.kind,
                MainTabKind::GitDiff(d) if d.pending.is_some() || d.queued || d.recolor.is_some()
            )
        })
    }

    pub(super) fn service_diffs(&mut self) -> bool {
        let active = self.active_tab_id();
        let base = self.git_base_dir().to_owned();
        let palette = self.palette;
        let mut changed = false;
        if let Some((sha, result)) = self
            .pending_history
            .as_ref()
            .and_then(|(sha, slot)| slot.get().map(|result| (sha.clone(), result.clone())))
        {
            self.pending_history = None;
            self.publish_history_files(sha, result);
            changed = true;
        }
        let mut renames = Vec::new();
        for tab in &mut self.tabs {
            let MainTabKind::GitDiff(diff) = &mut tab.kind else {
                continue;
            };
            if (diff.layout.job.ready() || diff.layout.colors.ready())
                && self
                    .layout
                    .pane_hits
                    .iter()
                    .any(|p| p.tab_id == Some(tab.id))
            {
                changed = true;
            }
            let focused = self.focus_pane == FocusPane::Main && Some(tab.id) == active;
            let queues_on_focus = match &diff.target {
                GitDiffTarget::Worktree(_) => true,
                GitDiffTarget::AgentWorktree(_) | GitDiffTarget::Saved(_) => {
                    !diff.checkpoint_loaded
                }
                GitDiffTarget::CommitFile(_) => false,
            };
            if focused && !diff.active && queues_on_focus {
                diff.queued = true;
            }
            diff.active = focused;
            // Keep one in-flight load and one trailing refresh. Never publish
            // a generation superseded while its worker was running.
            if diff.queued {
                if diff
                    .pending
                    .as_ref()
                    .is_some_and(|slot| slot.get().is_none())
                {
                    continue;
                }
                diff.queued = false;
                diff.recolor = None;
                diff.layout.colors.use_cached();
                diff.failed_palette = None;
                let target = diff.target.clone();
                let base = if matches!(
                    target,
                    GitDiffTarget::AgentWorktree(_) | GitDiffTarget::Saved(_)
                ) {
                    self.state_dir.clone()
                } else {
                    base.clone()
                };
                // Each request owns a fresh publication slot. Replacing or dropping
                // it disconnects stale workers, even when a tab id is reused.
                let slot = Arc::new(OnceLock::new());
                let weak = Arc::downgrade(&slot);
                diff.pending = Some(slot);
                let checkpoint_cache = Arc::clone(&self.checkpoint_snapshots);
                submit_diff(Box::new(move || {
                    if weak.strong_count() == 0 {
                        return;
                    }
                    let mut snapshot = SnapshotInfo::default();
                    let content = load_diff(&base, &target, &mut snapshot, &checkpoint_cache);
                    let mut loaded = GitDiffTab::new(target, content);
                    loaded.snapshot = snapshot;
                    if let Some(slot) = weak.upgrade() {
                        let _ = slot.set(loaded);
                    }
                }));
                changed = true;
            }
            if let Some(result) = diff.pending.as_ref().and_then(|slot| slot.get()).cloned() {
                diff.pending = None;
                apply_reloaded_git_diff_tab(diff, result);
                diff.retry_unavailable_approval();
                if matches!(
                    diff.target,
                    GitDiffTarget::AgentWorktree(_) | GitDiffTarget::Saved(_)
                ) {
                    diff.checkpoint_loaded = !diff.queued;
                }
                if diff.snapshot.rename_alias.is_some() {
                    renames.push(tab.id);
                }
                changed = true;
            }
            if diff
                .recolor
                .as_ref()
                .is_some_and(|job| job.palette != palette)
            {
                diff.recolor = None;
            }
            if let Some(result) = diff
                .recolor
                .as_ref()
                .and_then(|job| job.result.get())
                .cloned()
            {
                diff.recolor = None;
                if let Some(syntax) = result {
                    diff.syntax = Some(syntax);
                    changed = true;
                } else {
                    diff.failed_palette = Some(Box::new(palette));
                }
            }
            if diff.recolor.is_none()
                && diff.pending.is_none()
                && !diff.queued
                && (!diff.large() || diff.active || diff.wrapped.is_some())
                && diff.failed_palette.as_deref() != Some(&palette)
                && diff.syntax.as_ref().is_none_or(|s| s.palette != palette)
                && let GitDiffContent::Diff(doc) = &diff.content
            {
                let doc = doc.clone();
                let result = Arc::new(OnceLock::new());
                let weak = Arc::downgrade(&result);
                diff.recolor = Some(Box::new(PendingSyntax { palette, result }));
                submit_diff(Box::new(move || {
                    if weak.strong_count() == 0 {
                        return;
                    }
                    let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        DiffSyntax::prepare(&doc, palette)
                    }))
                    .ok();
                    if let Some(slot) = weak.upgrade() {
                        let _ = slot.set(prepared);
                    }
                }));
                changed = true;
            }
        }
        for id in renames {
            self.merge_rename_tabs(id);
        }
        changed
    }

    // Both endpoints may have been opened before the first worker published.
    // Keep the first snapshot and viewport, and the latest row's return target.
    fn merge_rename_tabs(&mut self, id: u64) {
        let Some(MainTab {
            kind: MainTabKind::GitDiff(diff),
            ..
        }) = self.tab_by_id(id)
        else {
            return;
        };
        let Some(pane) = self.pane_tree.pane_for_tab(id) else {
            return;
        };
        let Some(other) = self.tabs.iter().find(|tab| {
            tab.id != id
                && self.pane_tree.pane_for_tab(tab.id) == Some(pane)
                && matches!(&tab.kind, MainTabKind::GitDiff(d)
                    if diff.snapshot.rename_alias.as_deref() == Some(d.target.path())
                        && diff.target.same_execution(&d.target))
        }) else {
            return;
        };
        let (keep, remove) = (id.min(other.id), id.max(other.id));
        if let Some(destination) = self
            .git_diff_tab_mut(remove)
            .and_then(|d| d.destination.take())
            && let Some(d) = self.git_diff_tab_mut(keep)
            && d.destination
                .as_ref()
                .is_none_or(|old| old.opened <= destination.opened)
        {
            d.destination = Some(destination);
            d.retry_unavailable_approval();
        }
        if self.pane_tree.tab_id_for_pane(pane) == Some(remove) {
            self.pane_tree.set_active_tab_for_pane(pane, Some(keep));
        }
        self.close_tab_by_id(remove);
    }
}

fn diff_note_lines(document: &GitDiffDocument, width: u16) -> Vec<Line<'static>> {
    soft_wrap_line(&Line::from(document.newline_note.clone()), width)
}

fn diff_note_height(document: &GitDiffDocument, width: u16) -> u16 {
    if document.newline_note.is_empty() || width == 0 {
        return 0;
    }
    diff_note_lines(document, width).len() as u16
}

fn build_wrap(diff: &mut GitDiffTab, width: u16, palette: ThemePalette, ascii: bool) {
    let GitDiffContent::Diff(doc) = &diff.content else {
        return;
    };
    let doc = Arc::clone(doc);
    let presentation = GitDiffPresentation::new(
        &doc,
        diff.layout_mode,
        diff.collapse_unchanged,
        &diff.revealed_ranges,
        width,
    );
    diff.with_nav_mut(|nav, _, _| {
        nav.remap_with_presentation(&doc, &presentation);
    });
    let (left, right) = match presentation.layout {
        EffectiveGitDiffLayout::Split => (width.div_ceil(2), width / 2),
        EffectiveGitDiffLayout::Unified => (width, width),
    };
    let rows = WrappedGitDiffRows::new(
        &doc,
        &presentation,
        left.saturating_sub(2),
        right.saturating_sub(2),
        palette,
        diff.syntax.as_deref(),
        ascii,
    );
    let totals = diff_line_totals(&doc);
    let hunks = diff_hunk_starts(&doc.rows).collect();
    diff.with_nav_mut(|nav, _, _| {
        nav.sync_continuation_from_reading_position(&rows.starts);
    });
    diff.wrapped = Some(Arc::new(CachedWrap {
        colored: diff.syntax.as_ref().is_some_and(|s| s.palette == palette),
        ascii,
        width,
        palette,
        mode: diff.layout_mode,
        collapsed: diff.collapse_unchanged,
        reveals: diff.revealed_ranges.clone(),
        totals,
        hunks,
        presentation: presentation.into(),
        rows,
    }));
}

impl WrappedGitDiffRows {
    #[allow(clippy::too_many_arguments)]
    fn new(
        document: &GitDiffDocument,
        presentation: &GitDiffPresentation,
        left_width: u16,
        right_width: u16,
        palette: ThemePalette,
        syntax: Option<&DiffSyntax>,
        ascii: bool,
    ) -> Self {
        let left_number_width = diff_line_number_width(document, DiffSide::Left);
        let right_number_width = diff_line_number_width(document, DiffSide::Right);
        let syntax = syntax.filter(|s| s.palette == palette);
        let left_highlighted = syntax.map_or(&[][..], |s| s.left.as_slice());
        let right_highlighted = syntax.map_or(&[][..], |s| s.right.as_slice());
        let row_count = presentation.rows.len();
        let mut starts = Vec::with_capacity(row_count);
        let mut row_heights = Vec::with_capacity(row_count);
        let lines = match presentation.layout {
            EffectiveGitDiffLayout::Split => {
                let mut left_rows = Vec::with_capacity(row_count);
                let mut right_rows = Vec::with_capacity(row_count);
                for display_row in &presentation.rows {
                    // Selection is applied only to visible gutters so moving it reuses wrapped rows.
                    let mut row_starts = [Vec::new(), Vec::new()];
                    let (mut left, mut right, split_tones) = match diff_display_row_token(
                        document,
                        display_row,
                        EffectiveGitDiffLayout::Split,
                    ) {
                        DiffDisplayRowToken::Placeholder(placeholder) => (
                            vec![diff_placeholder_line(placeholder, left_width, palette)],
                            vec![diff_placeholder_line(placeholder, right_width, palette)],
                            None,
                        ),
                        DiffDisplayRowToken::Split { left, right } => {
                            let source_index = display_row.source_index();
                            let left_lines = diff_render_wrapped_side_lines(
                                &left,
                                left_highlighted
                                    .get(source_index)
                                    .cloned()
                                    .unwrap_or_default(),
                                left_number_width,
                                left_width,
                                palette,
                                ascii,
                                &mut row_starts[0],
                            );
                            let right_lines = diff_render_wrapped_side_lines(
                                &right,
                                right_highlighted
                                    .get(source_index)
                                    .cloned()
                                    .unwrap_or_default(),
                                right_number_width,
                                right_width,
                                palette,
                                ascii,
                                &mut row_starts[1],
                            );
                            (left_lines, right_lines, Some((left.tone, right.tone)))
                        }
                        DiffDisplayRowToken::Unified(_) => {
                            unreachable!("split layout emits only split or placeholder tokens")
                        }
                    };
                    let row_height = left.len().max(right.len()).max(1);
                    if let Some((left_tone, right_tone)) = split_tones {
                        if left.len() < row_height {
                            let padding = diff_padding_line(
                                left_tone,
                                left_number_width,
                                left_width,
                                palette,
                            );
                            left.resize(row_height, padding);
                        }
                        if right.len() < row_height {
                            let padding = diff_padding_line(
                                right_tone,
                                right_number_width,
                                right_width,
                                palette,
                            );
                            right.resize(row_height, padding);
                        }
                    }
                    row_heights.push(row_height);
                    starts.push(row_starts);
                    left_rows.push(left);
                    right_rows.push(right);
                }
                WrappedDiffLines::Split {
                    left: left_rows,
                    right: right_rows,
                }
            }
            EffectiveGitDiffLayout::Unified => {
                let mut unified_rows = Vec::with_capacity(row_count);
                for display_row in &presentation.rows {
                    let mut row_starts = [Vec::new(), Vec::new()];
                    let unified = match diff_display_row_token(
                        document,
                        display_row,
                        EffectiveGitDiffLayout::Unified,
                    ) {
                        DiffDisplayRowToken::Placeholder(placeholder) => {
                            vec![diff_placeholder_line(placeholder, left_width, palette)]
                        }
                        DiffDisplayRowToken::Unified(unified) => {
                            let source_index = display_row.source_index();
                            let highlighted = match unified.side {
                                DiffSide::Left => left_highlighted
                                    .get(source_index)
                                    .cloned()
                                    .unwrap_or_default(),
                                DiffSide::Right => right_highlighted
                                    .get(source_index)
                                    .cloned()
                                    .unwrap_or_default(),
                            };
                            diff_render_unified_lines(
                                &unified,
                                highlighted,
                                left_number_width,
                                right_number_width,
                                left_width,
                                palette,
                                ascii,
                                &mut row_starts[usize::from(unified.side == DiffSide::Right)],
                            )
                        }
                        DiffDisplayRowToken::Split { .. } => {
                            unreachable!("unified layout emits only unified or placeholder tokens")
                        }
                    };
                    row_heights.push(unified.len().max(1));
                    starts.push(row_starts);
                    unified_rows.push(unified);
                }
                WrappedDiffLines::Unified(unified_rows)
            }
        };
        Self {
            starts,
            lines,
            visual_map: GitDiffVisualMap::from_heights(row_heights),
        }
    }

    fn visual_line(&self, side: Option<DiffSide>, visual_row: usize) -> Option<&Line<'static>> {
        let (logical_row, local_row) = self.visual_map.visual_row(visual_row)?;
        match (&self.lines, side) {
            (WrappedDiffLines::Split { left, .. }, Some(DiffSide::Left)) => {
                left.get(logical_row)?.get(local_row)
            }
            (WrappedDiffLines::Split { right, .. }, Some(DiffSide::Right)) => {
                right.get(logical_row)?.get(local_row)
            }
            (WrappedDiffLines::Unified(unified), None) => unified.get(logical_row)?.get(local_row),
            _ => None,
        }
    }
}

fn register_git_diff_fold_hits(
    hits: &mut Vec<GitDiffFoldHit>,
    tab_id: u64,
    display_index: usize,
    row_area: Rect,
) {
    for (offset, width, direction) in [
        (0, 3, FoldRevealDirection::Upper),
        (4, 3, FoldRevealDirection::All),
        (8, 3, FoldRevealDirection::Lower),
    ] {
        if row_area.width <= offset {
            continue;
        }
        hits.push(GitDiffFoldHit {
            tab_id,
            display_index,
            direction,
            area: Rect::new(
                row_area.x.saturating_add(offset),
                row_area.y,
                width.min(row_area.width.saturating_sub(offset)),
                1,
            ),
        });
    }
}

fn highlighted_diff_side_lines(
    document: &GitDiffDocument,
    side: DiffSide,
    palette: ThemePalette,
) -> Vec<Vec<Span<'static>>> {
    let syntax_path = match side {
        DiffSide::Left => document.left_path.as_deref(),
        DiffSide::Right => document.right_path.as_deref(),
    };
    let line_text = document
        .rows
        .iter()
        .map(|row| {
            diff_row_side(row, side)
                .map(|line| line.text.clone())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let backgrounds = document
        .rows
        .iter()
        .map(|row| diff_row_background(row.kind, side, palette))
        .collect::<Vec<_>>();
    highlight_lines_with_backgrounds(syntax_path, &line_text, palette, &backgrounds)
        .into_iter()
        .zip(&document.rows)
        .map(|(spans, row)| {
            let mut prepared = apply_diff_emphasis(
                spans,
                &diff_emphasis_ranges(row, side),
                diff_emphasis_background(row.kind, side, palette),
            );
            let syntax_light = palette.markdown_light_syntax;
            for span in &mut prepared {
                let bg = span.style.bg.unwrap_or(palette.composer_bg);
                let light = color_rgb(bg).is_some_and(|(r, g, b)| {
                    u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b) > 1450
                });
                if palette.text == Color::White {
                    let ink = if light { Color::Black } else { Color::White };
                    span.style.fg = Some(
                        blend_colors(ink, span.style.fg.unwrap_or(ink), 70, 100).unwrap_or(ink),
                    );
                } else if light && !syntax_light {
                    let ink = Color::Black;
                    span.style.fg = Some(
                        blend_colors(ink, span.style.fg.unwrap_or(ink), 70, 100).unwrap_or(ink),
                    );
                } else if !light && syntax_light {
                    let ink = Color::White;
                    span.style.fg = Some(
                        blend_colors(ink, span.style.fg.unwrap_or(ink), 70, 100).unwrap_or(ink),
                    );
                } else if light
                    && syntax_light
                    && let (Some((br, bg_g, bb)), Some((fr, fg, fb))) =
                        (color_rgb(bg), span.style.fg.and_then(color_rgb))
                {
                    let background_brightness =
                        u32::from(br) * 3 + u32::from(bg_g) * 6 + u32::from(bb);
                    let foreground_brightness =
                        u32::from(fr) * 3 + u32::from(fg) * 6 + u32::from(fb);
                    if foreground_brightness * 4 > background_brightness * 3 {
                        let ink = Color::Black;
                        span.style.fg = Some(
                            blend_colors(ink, span.style.fg.unwrap_or(ink), 70, 100).unwrap_or(ink),
                        );
                    }
                }
            }
            prepared
        })
        .collect()
}

fn wrap_diff_content(
    content: Line<'static>,
    source_text: &str,
    width: usize,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    // Keep tabs atomic and count their original character once, even when
    // the four display cells would straddle a wrap boundary.
    if width == 0
        || source_text.is_empty()
        || (!source_text.contains('\t') && !content.spans.iter().any(|s| s.content.contains('·')))
    {
        return soft_wrap_with_offsets(&content, width as u16, |i| {
            if i > 0 {
                starts.push(i)
            }
        });
    }
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut chars = source_text.chars().enumerate();
    let mut column = 0;
    for span in content.spans {
        let mut chunk = String::new();
        for ch in span.content.chars() {
            let Some((i, original)) = chars.next() else {
                break;
            };
            let cells = if original == '\t' {
                4
            } else {
                unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)
            };
            if column > 0 && column + cells > width {
                if !chunk.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut chunk), span.style));
                }
                rows.push(Line::from(std::mem::take(&mut spans)));
                starts.push(i);
                column = 0;
            }
            match (original, ch, ascii) {
                (' ', '·', true) => chunk.push('.'),
                ('\t', '→', true) => chunk.push_str(">   "),
                ('\t', '→', false) => chunk.push_str("→   "),
                ('\t', _, _) => chunk.push_str("    "),
                _ => chunk.push(ch),
            }
            column += cells;
        }
        if !chunk.is_empty() {
            spans.push(Span::styled(chunk, span.style));
        }
    }
    rows.push(Line::from(spans));
    rows
}

fn diff_render_wrapped_side_lines(
    token: &DiffSideCellToken<'_>,
    highlighted: Vec<Span<'static>>,
    number_width: usize,
    width: u16,
    palette: ThemePalette,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    let background = diff_tone_background(token.tone, palette);
    let content_spans = if highlighted.is_empty() {
        vec![Span::styled(
            token.text.to_owned(),
            style_with_bg(palette.text_style(), background),
        )]
    } else {
        highlighted
    };
    let content_width = usize::from(width).saturating_sub(number_width.saturating_add(3));
    let content_line = Line::from(content_spans);
    let wrapped_content = wrap_diff_content(content_line, token.text, content_width, ascii, starts);
    wrapped_content
        .into_iter()
        .enumerate()
        .map(|(index, content)| {
            let gutter = diff_line_number_gutter(token, number_width, index == 0, palette);
            diff_line_with_gutter(gutter, content, width, background)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn diff_render_unified_lines(
    token: &DiffUnifiedRowToken<'_>,
    highlighted: Vec<Span<'static>>,
    old_number_width: usize,
    new_number_width: usize,
    width: u16,
    palette: ThemePalette,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    let background = diff_tone_background(token.tone, palette);
    let gutter_width = old_number_width
        .saturating_add(new_number_width)
        .saturating_add(4);
    let content_width = usize::from(width).saturating_sub(gutter_width);
    let content = Line::from(if highlighted.is_empty() {
        vec![Span::styled(
            token.text.to_owned(),
            style_with_bg(palette.text_style(), background),
        )]
    } else {
        highlighted
    });
    let gutter_style = style_with_bg(Style::default().fg(palette.muted), background);
    wrap_diff_content(content, token.text, content_width, ascii, starts)
        .into_iter()
        .enumerate()
        .map(|(continuation, content)| {
            let (old, new) = if continuation > 0 {
                (None, None)
            } else {
                (token.old_line, token.new_line)
            };
            let marker = if continuation > 0 {
                ' '
            } else {
                token.marker.as_char()
            };
            let gutter = Span::styled(
                format!(
                    "{marker} {:>old_number_width$} {:>new_number_width$} ",
                    old.map_or_else(String::new, |value| value.to_string()),
                    new.map_or_else(String::new, |value| value.to_string())
                ),
                gutter_style,
            );
            diff_line_with_gutter(gutter, content, width, background)
        })
        .collect()
}

fn diff_placeholder_line(
    placeholder: DiffPlaceholderToken,
    width: u16,
    palette: ThemePalette,
) -> Line<'static> {
    let style = palette.muted_style();
    let mut spans = vec![Span::styled(placeholder.label(), style)];
    let used = usize::from(spans_width(&spans));
    if used < usize::from(width) {
        spans.push(Span::styled(" ".repeat(usize::from(width) - used), style));
    }
    Line::from(truncate_spans_to_width(spans, width))
}

fn diff_padding_line(
    tone: DiffRowTone,
    number_width: usize,
    width: u16,
    palette: ThemePalette,
) -> Line<'static> {
    let background = diff_tone_background(tone, palette);
    let style = style_with_bg(Style::default().fg(palette.muted), background);
    let gutter = Span::styled(format!("  {:>number_width$} ", ""), style);
    diff_line_with_gutter(gutter, Line::default(), width, background)
}

fn diff_line_number_gutter(
    token: &DiffSideCellToken<'_>,
    number_width: usize,
    show_number: bool,
    palette: ThemePalette,
) -> Span<'static> {
    let background = diff_tone_background(token.tone, palette);
    let number_style = style_with_bg(Style::default().fg(palette.muted), background);
    let number = match (show_number, token.line_number) {
        (true, Some(line_number)) => {
            format!("{} {:>number_width$} ", token.marker.as_char(), line_number)
        }
        (true, None) => format!("{} {:>number_width$} ", token.marker.as_char(), ""),
        (false, _) => format!("  {:>number_width$} ", ""),
    };
    Span::styled(number, number_style)
}

fn diff_line_with_gutter(
    gutter: Span<'static>,
    content: Line<'static>,
    width: u16,
    background: Option<Color>,
) -> Line<'static> {
    let mut spans = vec![gutter];
    spans.extend(content.spans);
    let used = usize::from(spans_width(&spans));
    let target_width = usize::from(width);
    if used < target_width {
        spans.push(Span::styled(
            " ".repeat(target_width - used),
            style_with_bg(Style::default(), background),
        ));
    }
    Line::from(truncate_spans_to_width(spans, width))
}

fn apply_diff_emphasis(
    highlighted: Vec<Span<'static>>,
    ranges: &[Range<usize>],
    background: Option<Color>,
) -> Vec<Span<'static>> {
    let Some(background) = background else {
        return highlighted;
    };
    if ranges.is_empty() {
        return highlighted;
    }

    let mut result = Vec::new();
    let mut char_offset = 0;
    let mut range_index = 0;
    for span in highlighted {
        let content = span.content.into_owned();
        if content.is_empty() {
            result.push(Span::styled(content, span.style));
            continue;
        }
        for segment in
            split_diff_inline_segments(&content, ranges, &mut char_offset, &mut range_index)
        {
            let style = if segment.emphasized {
                span.style.bg(background)
            } else {
                span.style
            };
            result.push(Span::styled(segment.text, style));
        }
    }
    result
}

pub(super) fn diff_row_background(
    kind: DiffRowKind,
    side: DiffSide,
    palette: ThemePalette,
) -> Option<Color> {
    diff_tone_background(DiffRowTone::from_row(kind, side), palette)
}

fn diff_tone_background(tone: DiffRowTone, palette: ThemePalette) -> Option<Color> {
    match tone {
        DiffRowTone::Unchanged => None,
        DiffRowTone::Filler => {
            blend_colors(Color::Rgb(128, 128, 128), palette.composer_bg, 12, 100)
        }
        DiffRowTone::Added => Some(diff_colors(DiffSide::Right, palette).0),
        DiffRowTone::Deleted => Some(diff_colors(DiffSide::Left, palette).0),
    }
}

fn diff_emphasis_background(
    kind: DiffRowKind,
    side: DiffSide,
    palette: ThemePalette,
) -> Option<Color> {
    match DiffEmphasisTone::from_row(kind, side) {
        Some(DiffEmphasisTone::Added) => Some(diff_colors(DiffSide::Right, palette).1),
        Some(DiffEmphasisTone::Deleted) => Some(diff_colors(DiffSide::Left, palette).1),
        None => diff_row_background(kind, side, palette),
    }
}

fn diff_colors(side: DiffSide, palette: ThemePalette) -> (Color, Color) {
    let (strong, tint) = match side {
        DiffSide::Left => (palette.diff_delete_bg, palette.diff_delete_tint),
        DiffSide::Right => (palette.diff_add_bg, palette.diff_add_tint),
    };
    let base = palette.composer_bg;
    if tint == DiffTint::Dark {
        let (line, text) = match side {
            DiffSide::Left => (Color::Rgb(201, 60, 55), Color::Rgb(244, 112, 103)),
            DiffSide::Right => (Color::Rgb(52, 125, 57), Color::Rgb(87, 171, 90)),
        };
        return (
            blend_colors(line, base, 38, 255).unwrap_or(strong),
            blend_colors(text, base, 102, 255).unwrap_or(strong),
        );
    }
    if tint == DiffTint::Light {
        let ink = match side {
            DiffSide::Left => Color::Rgb(190, 20, 20),
            DiffSide::Right => Color::Rgb(0, 145, 40),
        };
        return (strong, blend_colors(ink, base, 45, 100).unwrap_or(strong));
    }
    (blended_diff_row_background(strong, palette), strong)
}

fn blended_diff_row_background(strong: Color, palette: ThemePalette) -> Color {
    blend_colors(
        strong,
        palette.composer_bg,
        palette.diff_row_tint_percent,
        100,
    )
    .unwrap_or(strong)
}

pub(super) fn blend_colors(
    strong: Color,
    base: Color,
    numerator: u16,
    denominator: u16,
) -> Option<Color> {
    let (strong_r, strong_g, strong_b) = color_rgb(strong)?;
    let (base_r, base_g, base_b) = color_rgb(base)?;
    let inverse = denominator.checked_sub(numerator)?;
    Some(Color::Rgb(
        blend_channel(strong_r, base_r, numerator, inverse, denominator),
        blend_channel(strong_g, base_g, numerator, inverse, denominator),
        blend_channel(strong_b, base_b, numerator, inverse, denominator),
    ))
}

fn blend_channel(strong: u8, base: u8, numerator: u16, inverse: u16, denominator: u16) -> u8 {
    ((u16::from(strong) * numerator + u16::from(base) * inverse) / denominator) as u8
}

pub(super) fn color_rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Reset => None,
        Color::Black => Some((0, 0, 0)),
        Color::Red => Some((170, 0, 0)),
        Color::Green => Some((0, 170, 0)),
        Color::Yellow => Some((170, 85, 0)),
        Color::Blue => Some((0, 0, 170)),
        Color::Magenta => Some((170, 0, 170)),
        Color::Cyan => Some((0, 170, 170)),
        Color::Gray => Some((170, 170, 170)),
        Color::DarkGray => Some((85, 85, 85)),
        Color::LightRed => Some((255, 85, 85)),
        Color::LightGreen => Some((85, 255, 85)),
        Color::LightYellow => Some((255, 255, 85)),
        Color::LightBlue => Some((85, 85, 255)),
        Color::LightMagenta => Some((255, 85, 255)),
        Color::LightCyan => Some((85, 255, 255)),
        Color::White => Some((255, 255, 255)),
        Color::Indexed(index) => Some(indexed_color_rgb(index)),
        Color::Rgb(r, g, b) => Some((r, g, b)),
    }
}

fn indexed_color_rgb(index: u8) -> (u8, u8, u8) {
    const BASIC_COLORS: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (170, 0, 0),
        (0, 170, 0),
        (170, 85, 0),
        (0, 0, 170),
        (170, 0, 170),
        (0, 170, 170),
        (170, 170, 170),
        (85, 85, 85),
        (255, 85, 85),
        (85, 255, 85),
        (255, 255, 85),
        (85, 85, 255),
        (255, 85, 255),
        (85, 255, 255),
        (255, 255, 255),
    ];
    match index {
        0..=15 => BASIC_COLORS[usize::from(index)],
        16..=231 => {
            let value = index - 16;
            let channel = |component: u8| {
                if component == 0 {
                    0
                } else {
                    55 + component * 40
                }
            };
            (
                channel(value / 36),
                channel((value % 36) / 6),
                channel(value % 6),
            )
        }
        232..=255 => {
            let value = 8 + (index - 232) * 10;
            (value, value, value)
        }
    }
}

fn diff_control_style(enabled: bool, palette: ThemePalette) -> Style {
    if enabled {
        Style::default().fg(palette.accent)
    } else {
        palette.muted_style()
    }
}

fn diff_previous_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "<",
        IconMode::Unicode | IconMode::Nerd => "‹",
    }
}

fn diff_next_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => ">",
        IconMode::Unicode | IconMode::Nerd => "›",
    }
}

#[cfg(test)]
mod tests {
    use super::model::{DiffRow, DiffSide, GitDiffDocument, align_diff_lines, diff_row_side};
    use super::{highlighted_diff_side_lines, wrap_diff_content};
    use crate::tui::config::ThemePalette;
    use camino::Utf8PathBuf;
    use ratatui::text::Line;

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

    #[test]
    fn diff_changed_tabs_preserve_unicode_and_source_offsets() {
        let doc = document(align_diff_lines(&["雪abc".into()], &["\t雪abc ".into()]));
        let spans = highlighted_diff_side_lines(&doc, DiffSide::Right, ThemePalette::dark());
        let source = doc.rows[0].right.as_ref().expect("right line");
        for (ascii, expected) in [(false, "→   雪abc·"), (true, ">   雪abc.")] {
            let mut starts = Vec::new();
            let lines = wrap_diff_content(
                Line::from(spans[0].clone()),
                &source.text,
                6,
                ascii,
                &mut starts,
            );
            assert_eq!(
                lines.iter().map(ToString::to_string).collect::<String>(),
                expected
            );
            assert_eq!(starts, [2]);
        }
        assert_eq!(source.text, "\t雪abc ");
    }

    #[test]
    fn cpp_diff_highlighting_survives_preprocessor_and_comments() {
        let doc = GitDiffDocument {
            large: false,
            clean: false,
            newline_note: String::new(),
            left_title: "base:widget.cpp".to_owned(),
            right_title: "result:widget.cpp".to_owned(),
            left_path: Some(Utf8PathBuf::from("widget.cpp")),
            right_path: Some(Utf8PathBuf::from("widget.cpp")),
            rows: align_diff_lines(
                &[
                    "#include <iostream>".to_owned(),
                    "// comment".to_owned(),
                    "namespace demo {".to_owned(),
                    "}".to_owned(),
                ],
                &[
                    "#include <iostream>".to_owned(),
                    "// comment".to_owned(),
                    "namespace demo {".to_owned(),
                    "    class Widget { public: int value = 42; };".to_owned(),
                    "}".to_owned(),
                ],
            ),
        };
        let spans = highlighted_diff_side_lines(&doc, DiffSide::Right, ThemePalette::dark());
        let right_lines = doc
            .rows
            .iter()
            .map(|row| {
                diff_row_side(row, DiffSide::Right)
                    .map(|line| line.text.clone())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        for (line, line_spans) in right_lines.iter().zip(&spans) {
            let joined = line_spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>();
            assert_eq!(joined.replace('·', " "), *line, "diff row bytes changed");
        }
        let comment_row = right_lines
            .iter()
            .position(|line| line == "// comment")
            .expect("comment row");
        let class_row = right_lines
            .iter()
            .position(|line| line.contains("class Widget"))
            .expect("class row");
        let row_colors = |index: usize| {
            let mut colors = Vec::new();
            for span in &spans[index] {
                if let Some(fg) = span.style.fg
                    && !colors.contains(&fg)
                {
                    colors.push(fg);
                }
            }
            colors
        };
        let comment_colors = row_colors(comment_row);
        let class_colors = row_colors(class_row);
        assert!(
            class_colors
                .iter()
                .any(|color| !comment_colors.contains(color)),
            "C++ row stayed in comment color {comment_colors:?}: {class_colors:?}"
        );
        assert!(
            class_colors.len() >= 3,
            "C++ class row should have multiple token colors: {class_colors:?}"
        );
    }
}
