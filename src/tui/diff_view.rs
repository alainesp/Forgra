use super::git_panel::git_command::{run_tui_git_bytes_at, run_tui_git_raw_at};
use super::syntax::{highlight_lines_with_backgrounds, style_with_bg};
use super::*;
mod conflict;
mod saved;
mod tracked;
pub(super) use conflict::{ConflictDiff, ConflictDiffKind};
use std::sync::{Arc, OnceLock};

use crate::path_containment::{ContainmentRoots, normalize_untrusted_relative_path};
use similar::{DiffTag, TextDiff};
use std::ops::Range;

const DIFF_HUNK_CONTEXT: usize = 3;
const DIFF_FOLD_CONTEXT: usize = 3;
const DIFF_MIN_HIDDEN_ROWS: usize = 4;
const DIFF_REVEAL_ROWS: usize = 20;
const DIFF_AUTO_SPLIT_CODE_WIDTH: u16 = 40;
const DIFF_PINNED_SPLIT_CODE_WIDTH: u16 = 12;
pub(super) const DIFF_INTRALINE_DIFF_BYTE_LIMIT: usize = 8 * 1024;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum GitDiffLayoutMode {
    #[default]
    Auto,
    Split,
    Unified,
}

impl GitDiffLayoutMode {
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Split => "split",
            Self::Unified => "unified",
        }
    }

    pub(super) fn from_id(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "split" => Some(Self::Split),
            "unified" => Some(Self::Unified),
            _ => None,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Auto => Self::Split,
            Self::Split => Self::Unified,
            Self::Unified => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum GitDiffAnchorSide {
    Both,
    Old,
    New,
    Placeholder,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GitDiffAnchor {
    #[serde(default)]
    pub(super) old_line: Option<usize>,
    #[serde(default)]
    pub(super) new_line: Option<usize>,
    pub(super) side: GitDiffAnchorSide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffectiveGitDiffLayout {
    Split,
    Unified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GitDiffDisplayRow {
    Source {
        source_index: usize,
        side: GitDiffAnchorSide,
    },
    Placeholder {
        start: usize,
        end: usize,
    },
}

impl GitDiffDisplayRow {
    fn source_index(&self) -> usize {
        match self {
            Self::Source { source_index, .. } => *source_index,
            Self::Placeholder { start, .. } => *start,
        }
    }
}

#[derive(Debug, Clone)]
struct GitDiffPresentation {
    rows: Vec<GitDiffDisplayRow>,
    layout: EffectiveGitDiffLayout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GitDiffTarget {
    Worktree(GitChangeEntry),
    CommitFile(Box<GitCommitFile>),
    AgentWorktree(Box<AgentWorktreeDiffTarget>),
    Saved(Box<SavedDiff>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SavedDiff {
    pub(super) task: Uuid,
    pub(super) step: String,
    pub(super) sequence: u32,
    pub(super) path: String,
    pub(super) live: Option<AgentWorktreeDiffTarget>,
}

pub(super) fn uses_saved_checkpoint_diff(step: &crate::artifacts::StepTaskMetadata) -> bool {
    step.id == "refactor" || step.retry_state.rework.is_some()
}

#[derive(Debug, Clone, Default)]
struct SnapshotInfo {
    rename_alias: Option<String>,
    saved: bool,
}

impl GitDiffTarget {
    fn approval(&self) -> Option<&AgentWorktreeDiffTarget> {
        match self {
            Self::AgentWorktree(t) => Some(t),
            Self::Saved(t) => t.live.as_ref(),
            _ => None,
        }
    }

    fn same_execution(&self, other: &Self) -> bool {
        match (self.approval(), other.approval()) {
            (Some(a), Some(b)) => {
                a.task_id == b.task_id
                    && a.step_id == b.step_id
                    && a.execution == b.execution
                    && a.sequence == b.sequence
                    && a.question_step == b.question_step
                    && a.pending_question == b.pending_question
            }
            (None, None) => matches!((self, other), (Self::Saved(a), Self::Saved(b))
                if a.task == b.task && a.step == b.step && a.sequence == b.sequence),
            _ => false,
        }
    }

    fn path(&self) -> &str {
        match self {
            Self::Worktree(entry) => &entry.path,
            Self::CommitFile(file) => &file.path,
            Self::Saved(t) => &t.path,
            Self::AgentWorktree(target) => &target.path,
        }
    }

    fn old_path(&self) -> Option<&str> {
        match self {
            Self::Worktree(entry) => entry.old_path.as_deref(),
            Self::CommitFile(file) => file.old_path.as_deref(),
            Self::Saved(_) => None,
            Self::AgentWorktree(target) => target.old_path.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AgentWorktreeDiffTarget {
    pub(super) task_id: Uuid,
    pub(super) step_id: String,
    pub(super) execution: u32,
    pub(super) question_step: String,
    pub(super) pending_question: String,
    pub(super) sequence: Option<u32>,
    pub(super) worktree_path: Utf8PathBuf,
    pub(super) path: String,
    pub(super) old_path: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum GitDiffContent {
    Diff(Arc<GitDiffDocument>),
    Picker(Arc<Vec<String>>),
    Unsupported(String),
    Binary,
    TooLarge(u64),
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GitDiffDocument {
    pub(super) large: bool,
    pub(super) clean: bool,
    pub(super) newline_note: String,
    pub(super) left_title: String,
    pub(super) right_title: String,
    pub(super) left_path: Option<Utf8PathBuf>,
    pub(super) right_path: Option<Utf8PathBuf>,
    pub(super) rows: Vec<DiffRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffRow {
    pub(super) left: Option<DiffLine>,
    pub(super) right: Option<DiffLine>,
    pub(super) kind: DiffRowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffLine {
    pub(super) number: usize,
    pub(super) text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffRowKind {
    Unchanged,
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone)]
struct GitDiffVisualMap {
    row_starts: Vec<usize>,
    total_rows: usize,
}

#[derive(Debug, Clone)]
struct WrappedGitDiffRows {
    rows: Vec<WrappedDiffRow>,
    visual_map: GitDiffVisualMap,
}

#[derive(Debug, Clone)]
struct WrappedDiffRow {
    starts: [Vec<usize>; 2],
    left: Vec<Line<'static>>,
    right: Vec<Line<'static>>,
    unified: Vec<Line<'static>>,
}

#[derive(Debug, Clone)]
struct GitDiffSide {
    title: String,
    path: Option<Utf8PathBuf>,
    source: GitContentSource,
}

#[derive(Debug, Clone)]
enum GitContentSource {
    Empty,
    Revision {
        revision: String,
        path: String,
        missing_is_empty: bool,
    },
    Head {
        path: String,
        missing_is_empty: bool,
    },
    Index {
        path: String,
        missing_is_empty: bool,
    },
    IndexOrHead {
        path: String,
    },
    Worktree {
        path: String,
        missing_is_empty: bool,
    },
}

#[derive(Debug, Clone)]
enum GitSideContentError {
    Binary,
    TooLarge(u64),
    Unreadable(String),
}

impl From<GitSideContentError> for GitDiffContent {
    fn from(error: GitSideContentError) -> Self {
        match error {
            GitSideContentError::Binary => Self::Binary,
            GitSideContentError::TooLarge(size) => Self::TooLarge(size),
            GitSideContentError::Unreadable(error) => Self::Unreadable(error),
        }
    }
}

pub(super) fn git_diff_fallback_message(content: &GitDiffContent) -> String {
    match content {
        GitDiffContent::Unsupported(message) => message.clone(),
        GitDiffContent::Binary => "Binary file. Diff preview is unavailable.".to_owned(),
        GitDiffContent::TooLarge(size) => {
            format!("File is too large to preview ({size} bytes, limit {FILE_SIZE_LIMIT} bytes).")
        }
        GitDiffContent::Unreadable(error) => format!("Could not read git change: {error}"),
        GitDiffContent::Diff(_) | GitDiffContent::Picker(_) => String::new(),
    }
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
                let height = document.note_height(area.width).min(area.height);
                if height > 0 {
                    frame.render_widget(
                        Paragraph::new(document.note_lines(area.width)),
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
        let raw_visual = (wrapped.visual_map.visual_start(diff.scroll) + diff.continuation).min(
            wrapped
                .visual_map
                .visual_start(diff.scroll + 1)
                .saturating_sub(1),
        );
        self.render_git_diff_toolbar(frame, sections[0], tab_id, diff, document);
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
        diff: &GitDiffTab,
        document: &GitDiffDocument,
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
                (diff.layout_mode, action),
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
            if diff.collapse_unchanged {
                "Exp"
            } else {
                "Col"
            }
        } else if diff.collapse_unchanged {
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
            diff.collapse_unchanged,
        );

        let total = diff.wrapped.as_ref().unwrap().hunks.len();
        let current = diff.hunk_index.filter(|index| *index < total);
        let current_display = current.map_or(0, |index| index + 1);
        let previous = diff_previous_icon(self.icon_mode);
        let next = diff_next_icon(self.icon_mode);
        let count = format!("{current_display}/{total}");
        let nav_width = display_width(previous) + display_width(&count) + display_width(next) + 2;
        let nav_x = area
            .x
            .saturating_add(area.width)
            .saturating_sub(nav_width as u16);
        let totals = diff.wrapped.as_ref().unwrap().totals;
        let totals_label = format!("+{} / -{}", totals.0, totals.1);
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
            let prev_enabled =
                current.is_some_and(|index| index > 0 || selection_after_hunk(diff, document));
            let next_enabled = current.map_or(total > 0, |index| index + 1 < total);
            self.render_git_diff_toolbar_control(
                frame,
                area,
                tab_id,
                nav_x,
                previous,
                GitDiffControlAction::PreviousHunk,
                prev_enabled,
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
                next_enabled,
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
            let line = match side {
                Some(side) => wrapped.visual_line(side, visual_row),
                None => wrapped.unified_visual_line(visual_row),
            };
            let Some(line) = line else { break };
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

    pub(super) fn navigate_git_diff_tab_hunk(&mut self, tab_id: u64, delta: isize) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        let Some(diff) = self.git_diff_tab_mut(tab_id) else {
            return;
        };
        navigate_git_diff_hunk(diff, delta, width);
    }

    pub(super) fn set_git_diff_tab_layout(&mut self, tab_id: u64, mode: GitDiffLayoutMode) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        if let Some(diff) = self.git_diff_tab_mut(tab_id) {
            diff.layout_mode = mode;
            remap_git_diff_anchors(diff, width);
        }
    }

    pub(super) fn toggle_git_diff_tab_collapse(&mut self, tab_id: u64) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        if let Some(diff) = self.git_diff_tab_mut(tab_id) {
            toggle_git_diff_collapse(diff, width);
        }
    }

    pub(super) fn select_git_diff_tab_row(&mut self, tab_id: u64, display_index: usize) {
        if let Some(diff) = self.git_diff_tab_mut(tab_id)
            && let GitDiffContent::Picker(files) = &diff.content
        {
            let selected = filtered_files(files, &diff.filter)
                .nth(display_index)
                .cloned();
            if let Some(path) = selected {
                self.close_tab_by_id(tab_id);
                self.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Untracked, path));
            }
            return;
        }
        let width = self.git_diff_area_width_for_tab(tab_id);
        let viewport_height = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map_or(1, |pane| {
                usize::from(pane.content.height.saturating_sub(4)).max(1)
            });
        let Some(diff) = self.git_diff_tab_mut(tab_id) else {
            return;
        };
        let GitDiffContent::Diff(document) = &diff.content else {
            return;
        };
        let Some(presentation) = current_presentation(document, diff, width) else {
            return;
        };
        select_git_diff_display_row(diff, &presentation, display_index, viewport_height);
    }

    pub(super) fn reveal_git_diff_tab_fold(
        &mut self,
        tab_id: u64,
        display_index: usize,
        direction: FoldRevealDirection,
    ) {
        let width = self.git_diff_area_width_for_tab(tab_id);
        let Some(diff) = self.git_diff_tab_mut(tab_id) else {
            return;
        };
        diff.cursor = display_index;
        reveal_selected_placeholder(diff, direction, width);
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
            .saturating_sub(usize::from(doc.note_height(area.width)))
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
                if let Some(cache) = &diff.wrapped
                    && let Some(row) = cache.presentation.rows.get(diff.cursor)
                {
                    diff.hunk_index = cache
                        .hunks
                        .partition_point(|&start| start <= row.source_index())
                        .checked_sub(1);
                }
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
        let cache = diff.wrapped.clone().unwrap();
        if diff.layout.nav.pending() {
            let target = diff
                .layout
                .nav
                .apply(diff.cursor, cache.presentation.rows.len().saturating_sub(1));
            select_git_diff_display_row(diff, &cache.presentation, target, diff.height);
        }
        let map = &cache.rows.visual_map;
        let max_visual_top = map.total_rows.saturating_sub(diff.height);
        let mut top = (map.visual_start(diff.scroll) + diff.continuation)
            .min(map.visual_start(diff.scroll + 1).saturating_sub(1));
        let mut updated = false;
        if diff.ensure_visible {
            let cursor = map.visual_start(diff.cursor);
            let visible_top = top.min(max_visual_top);
            let next_top = visible_top
                .min(cursor)
                .max((cursor + 1).saturating_sub(diff.height));
            if next_top != visible_top {
                top = next_top;
                updated = true;
            }
            diff.ensure_visible = false;
        }
        if diff.layout.wheel.delta != 0 {
            top = diff
                .layout
                .wheel
                .apply(top.min(max_visual_top), max_visual_top);
            updated = true;
        }
        if updated {
            set_visual_top(diff, &cache, top);
        }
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
                .collect::<std::collections::BTreeSet<_>>();
            let saved_keys = targets
                .iter()
                .filter_map(|target| match target {
                    GitDiffTarget::Saved(saved) if saved.live.is_none() => {
                        Some((saved.task, saved.step.clone(), saved.sequence))
                    }
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>();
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
        let Some(index) = self.tab_index_by_id(active_tab) else {
            return;
        };
        let width = self.git_diff_area_width_for_tab(active_tab);
        let viewport_height = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(active_tab))
            .map_or(10, |pane| {
                usize::from(pane.content.height.saturating_sub(4)).max(1)
            });
        let Some(MainTab {
            kind: MainTabKind::GitDiff(diff),
            ..
        }) = self.tabs.get_mut(index)
        else {
            return;
        };
        if diff.target.path().ends_with('/') {
            match key.code {
                KeyCode::Esc => self.close_tab_by_id(active_tab),
                KeyCode::Enter => {
                    let cursor = diff.cursor;
                    self.select_git_diff_tab_row(active_tab, cursor);
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    diff.filter.push(c);
                    diff.cursor = 0;
                }
                KeyCode::Backspace => {
                    diff.filter.pop();
                    diff.cursor = 0;
                }
                KeyCode::Up => diff.cursor = diff.cursor.saturating_sub(1),
                KeyCode::Down => {
                    if let GitDiffContent::Picker(files) = &diff.content {
                        diff.cursor = (diff.cursor + 1).min(
                            filtered_files(files, &diff.filter)
                                .count()
                                .saturating_sub(1),
                        );
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('r')
                if matches!(diff.target, GitDiffTarget::Worktree(_))
                    && key.modifiers.is_empty() =>
            {
                diff.queued = true
            }
            KeyCode::Down => move_git_diff_cursor(diff, 1, 1, viewport_height, width),
            KeyCode::Up => move_git_diff_cursor(diff, -1, 1, viewport_height, width),
            KeyCode::PageDown => scroll_git_diff_tab(diff, 1, diff.height, width),
            KeyCode::PageUp => scroll_git_diff_tab(diff, -1, diff.height, width),
            KeyCode::Home => set_git_diff_cursor_edge(diff, false, viewport_height, width),
            KeyCode::End => set_git_diff_cursor_edge(diff, true, viewport_height, width),
            KeyCode::F(7) => navigate_git_diff_hunk(
                diff,
                if key.modifiers.contains(KeyModifiers::SHIFT) {
                    -1
                } else {
                    1
                },
                width,
            ),
            KeyCode::Char('v') if key.modifiers.is_empty() => {
                diff.layout_mode = diff.layout_mode.next();
                remap_git_diff_anchors(diff, width);
            }
            KeyCode::Char('c') if key.modifiers.is_empty() => toggle_git_diff_collapse(diff, width),
            KeyCode::Left => reveal_selected_placeholder(diff, FoldRevealDirection::Upper, width),
            KeyCode::Enter => reveal_selected_placeholder(diff, FoldRevealDirection::All, width),
            KeyCode::Right => reveal_selected_placeholder(diff, FoldRevealDirection::Lower, width),
            _ => {}
        }
    }
}
#[cfg(test)]
pub(super) fn load_git_diff_content(base: &Utf8Path, entry: &GitChangeEntry) -> GitDiffContent {
    load_git_diff_target_content(base, &GitDiffTarget::Worktree(entry.clone()))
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

pub(super) fn build_git_diff_tab(target: GitDiffTarget) -> GitDiffTab {
    let mut tab = GitDiffTab::new(target, GitDiffContent::Unsupported("Loading diff…".into()));
    tab.queued = true;
    tab
}

pub(super) type PendingHistory = Arc<OnceLock<Result<Vec<GitCommitFile>, String>>>;
type DiffJob = Box<dyn FnOnce() + Send>;
fn submit_diff(job: DiffJob) {
    static WORKERS: OnceLock<std::sync::mpsc::Sender<DiffJob>> = OnceLock::new();
    let pool = WORKERS.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<DiffJob>();
        let rx = Arc::new(std::sync::Mutex::new(rx));
        for _ in 0..3 {
            let queue = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let Ok(job) = queue.lock().unwrap().recv() else {
                        break;
                    };
                    job();
                    super::terminal::wake_active_event_loop();
                }
            });
        }
        tx
    });
    let _ = pool.send(job);
}

impl TuiApp {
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
        self.pending_history.is_some()
            || self.tabs.iter().any(
                |t| matches!(&t.kind,MainTabKind::GitDiff(d) if d.pending.is_some() || d.queued || d.recolor.is_some()),
            )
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

impl GitDiffDocument {
    fn note_lines(&self, width: u16) -> Vec<Line<'static>> {
        soft_wrap_line(&Line::from(self.newline_note.clone()), width)
    }
    fn note_height(&self, width: u16) -> u16 {
        if self.newline_note.is_empty() || width == 0 {
            return 0;
        }
        self.note_lines(width).len() as u16
    }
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
        let mut tab = Self {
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
            continuation: 0,
            reading_position: None,
            height: 1,
            wrapped: None,
            layout: Default::default(),
            ensure_visible: false,
            filter: String::new(),
            title: String::new(),
            content,
            scroll: 0,
            hunk_index: None,
            layout_mode: GitDiffLayoutMode::Auto,
            collapse_unchanged: true,
            cursor: 0,
            cursor_anchor: None,
            viewport_anchor: None,
            revealed_ranges: Vec::new(),
        };
        if let GitDiffContent::Diff(document) = &tab.content {
            let first = diff_hunk_starts(&document.rows).next();
            let presentation = GitDiffPresentation::new(document, &tab, 0);
            tab.hunk_index = first.map(|_| 0);
            position_git_diff_at_source(&mut tab, &presentation, first.unwrap_or(0));
        }
        tab
    }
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
    if matches!(diff.content, GitDiffContent::Diff(_)) {
        diff.layout.nav = Default::default();
        diff.layout.wheel = Default::default();
    }
    diff.layout.job.use_cached();
    if reloaded.large() && diff.wrapped.is_some() {
        let mut previous = diff.clone();
        *previous.layout = Default::default();
        diff.layout.previous = Some(Arc::new(previous));
    } else if !reloaded.large() {
        diff.layout.previous = None;
    }
    diff.wrapped = None;
    diff.continuation = 0;
    diff.reading_position = None;
    diff.recolor = None;
    diff.failed_palette = None;
    diff.layout.colors.use_cached();
    diff.snapshot = reloaded.snapshot;
    diff.syntax = reloaded.syntax;
    diff.content = reloaded.content;
    diff.ensure_visible = diff.viewport_anchor.is_none();
    diff.scroll = reloaded.scroll;
    diff.hunk_index = reloaded.hunk_index;
    diff.cursor = reloaded.cursor;
    diff.revealed_ranges.clear();
    restore_git_diff_anchors(diff);
}

pub(super) fn restore_git_diff_tab_position(
    diff: &mut GitDiffTab,
    layout_mode: GitDiffLayoutMode,
    collapse_unchanged: bool,
    cursor_anchor: Option<GitDiffAnchor>,
    viewport_anchor: Option<GitDiffAnchor>,
) {
    diff.layout_mode = layout_mode;
    diff.collapse_unchanged = collapse_unchanged;
    diff.cursor_anchor = cursor_anchor;
    diff.viewport_anchor = viewport_anchor;
    restore_git_diff_anchors(diff);
}

fn restore_git_diff_anchors(diff: &mut GitDiffTab) {
    if let Some(source) = remap_git_diff_anchors(diff, 0) {
        update_git_diff_hunk_index(diff, source);
    }
}

#[cfg(test)]
pub(super) fn load_git_diff_target_content(
    base: &Utf8Path,
    target: &GitDiffTarget,
) -> GitDiffContent {
    let checkpoint_cache = std::sync::Mutex::new(Default::default());
    load_diff(
        base,
        target,
        &mut SnapshotInfo::default(),
        &checkpoint_cache,
    )
}

fn load_diff(
    base: &Utf8Path,
    target: &GitDiffTarget,
    info: &mut SnapshotInfo,
    checkpoint_cache: &std::sync::Mutex<CheckpointSnapshotCache>,
) -> GitDiffContent {
    match target {
        GitDiffTarget::Worktree(entry) => load_worktree_git_diff_content(base, entry),
        GitDiffTarget::CommitFile(file) => load_committed_git_diff_content(base, file),
        GitDiffTarget::AgentWorktree(target) => {
            load_agent_worktree_git_diff_content(base, target, info, checkpoint_cache)
        }
        GitDiffTarget::Saved(t) => saved::load(base, t, info, checkpoint_cache),
    }
}

fn filtered_files<'a>(files: &'a [String], filter: &str) -> impl Iterator<Item = &'a String> {
    let needle = filter.to_lowercase();
    files
        .iter()
        .filter(move |path| path.to_lowercase().contains(&needle))
}

fn load_worktree_git_diff_content(base: &Utf8Path, entry: &GitChangeEntry) -> GitDiffContent {
    if entry.status == GitFileStatus::Untracked
        && let Some(dir) = entry.path.strip_suffix('/')
    {
        let files = normalized_git_object_path(dir).and_then(|path| {
            run_tui_git_bytes_at(
                base,
                [
                    "--literal-pathspecs",
                    "ls-files",
                    "-z",
                    "--others",
                    "--exclude-standard",
                    "--",
                    &path,
                ],
            )
        });
        return match files {
            Ok(bytes) => GitDiffContent::Picker(Arc::new(
                bytes
                    .split(|b| *b == 0)
                    .filter_map(|b| std::str::from_utf8(b).ok())
                    .filter(|p| p.starts_with(&entry.path))
                    .map(str::to_owned)
                    .collect(),
            )),
            Err(e) => GitDiffContent::Unreadable(format!("{e:#}")),
        };
    }
    if entry.status == GitFileStatus::Conflict {
        return GitDiffContent::Unsupported(format!(
            "Conflicted file '{}' cannot be opened in the change viewer yet.",
            entry.display_path()
        ));
    }

    let resolve = || -> Result<GitDiffContent> {
        let path = normalized_git_object_path(&entry.path)?;
        if entry.status == GitFileStatus::Untracked {
            // Git can omit paths below symlinks from status. Check containment first.
            resolve_git_worktree_file_path(base, &path)?;
        }
        if let Some(old) = &entry.old_path {
            normalized_git_object_path(old)?;
        }
        if let Some(content) = tracked::load(base, entry, &path) {
            return Ok(content);
        }
        // A destination-only pathspec turns a rename into an addition.
        let mut args = vec![
            "--literal-pathspecs",
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
        ];
        if entry.status == GitFileStatus::Untracked {
            args.extend(["--untracked-files=all", "--", &path]);
        } else {
            args.push(if entry.status == GitFileStatus::Unstaged {
                "--untracked-files=all"
            } else {
                "--untracked-files=no"
            });
        }
        let bytes = run_tui_git_bytes_at(base, args)?;
        let records = crate::git::parse_git_status_porcelain_z(&bytes);
        let mut matching = records.iter().filter(|r| r.paths.first() == Some(&path));
        let untracked = matching.clone().any(|r| r.status == "??");
        let tracked = matching.find(|r| r.status != "??");
        let status = tracked.map_or("  ", |r| r.status.as_str()).as_bytes();
        let old = tracked.and_then(|r| r.paths.get(1));
        let mut current = entry.clone();
        current.old_path = old.cloned();
        let (mut left, mut right) = git_diff_sides(&current);
        let clean =
            || GitDiffContent::Unsupported(format!("No {} changes", entry.status.diff_label()));
        match entry.status {
            GitFileStatus::Untracked if !untracked => return Ok(clean()),
            GitFileStatus::Unstaged if status == b"D " || (tracked.is_none() && untracked) => {
                return Ok(clean());
            }
            GitFileStatus::Deleted if status[0] == b'D' => {
                left = git_diff_sides(&GitChangeEntry::new(GitFileStatus::Staged, &path)).0;
            }
            GitFileStatus::Deleted if status[1] != b'D' => return Ok(clean()),
            GitFileStatus::Renamed if entry.old_path.is_some() && !status.contains(&b'R') => {
                return Ok(clean());
            }
            GitFileStatus::Staged if status == b" R" => return Ok(clean()),
            GitFileStatus::Renamed | GitFileStatus::Unstaged if status[1] == b'R' => {
                let original = old.context("Missing original rename path")?;
                left = git_diff_sides(&GitChangeEntry::new(GitFileStatus::Unstaged, original)).0;
                right = git_diff_sides(&GitChangeEntry::new(GitFileStatus::Unstaged, &path)).1;
            }
            _ => {}
        }
        let unchanged = match entry.status {
            GitFileStatus::Staged => status[0] == b' ',
            GitFileStatus::Unstaged => status[1] == b' ',
            _ => false,
        };
        Ok(match load_git_diff_document(base, left, right) {
            Ok(mut doc) => {
                // Equal text alone cannot establish cleanliness (mode changes, empty additions).
                doc.clean = unchanged && diff_hunk_starts(&doc.rows).next().is_none();
                if doc.clean {
                    doc.newline_note.clear();
                }
                GitDiffContent::Diff(Arc::new(doc))
            }
            Err(err) => err.into(),
        })
    };
    resolve().unwrap_or_else(|e| GitDiffContent::Unreadable(format!("{e:#}")))
}

fn load_committed_git_diff_content(base: &Utf8Path, file: &GitCommitFile) -> GitDiffContent {
    let (left, right) = git_committed_diff_sides(file);
    load_git_diff_document(base, left, right)
        .map(|doc| GitDiffContent::Diff(Arc::new(doc)))
        .unwrap_or_else(GitDiffContent::from)
}

/// One verified change map per checkpoint execution, shared by every tab.
/// Ownership and metadata are verified once while building it; a failed
/// verification is shared so no tab can load content. Entries expire with
/// the fallback interval so a later refresh re-verifies from fresh state.
pub(super) struct CheckpointSnapshot {
    verification: Result<(), String>,
    changes: Result<std::collections::BTreeMap<String, WorktreeChange>, String>,
}

pub(super) type CheckpointSnapshotKey = (Utf8PathBuf, Uuid, String, u32, Option<u32>, String);

#[derive(Default)]
pub(super) struct CheckpointSnapshotCache {
    generation: u64,
    entries: std::collections::BTreeMap<
        CheckpointSnapshotKey,
        (std::time::Instant, Arc<CheckpointSnapshot>),
    >,
}

impl CheckpointSnapshotCache {
    fn invalidate(&mut self, keys: &std::collections::BTreeSet<CheckpointSnapshotKey>) {
        self.generation = self.generation.wrapping_add(1);
        for key in keys {
            self.entries.remove(key);
        }
    }
}

const CHECKPOINT_SNAPSHOT_TTL: std::time::Duration = std::time::Duration::from_secs(30);

fn checkpoint_snapshot_key(target: &AgentWorktreeDiffTarget) -> CheckpointSnapshotKey {
    (
        target.worktree_path.clone(),
        target.task_id,
        target.step_id.clone(),
        target.execution,
        target.sequence,
        target.pending_question.clone(),
    )
}

fn target_checkpoint_key(target: &GitDiffTarget) -> Option<CheckpointSnapshotKey> {
    match target {
        GitDiffTarget::AgentWorktree(target) => Some(checkpoint_snapshot_key(target)),
        GitDiffTarget::Saved(target) => target.live.as_ref().map(checkpoint_snapshot_key),
        GitDiffTarget::Worktree(_) | GitDiffTarget::CommitFile(_) => None,
    }
}

fn verify_agent_worktree_checkpoint(
    base: &Utf8Path,
    target: &AgentWorktreeDiffTarget,
) -> Result<()> {
    let path = &target.worktree_path;
    let repo = crate::git::GitRepo::require(base)?;
    let recovered = path.file_name().filter(|name| {
        name.strip_prefix("run-")
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
    });
    if !repo.owns_task_worktree(path, target.task_id, "run")?
        && !repo.owns_task_worktree(path, target.task_id, recovered.unwrap_or(&target.step_id))?
    {
        bail!("Cannot verify ownership of task worktree {path}")
    }
    let metadata = ArtifactStore::find_from(base, target.task_id)?.read_metadata()?;
    if metadata
        .step(&target.step_id)
        .is_none_or(|step| step.attempts != target.execution)
        || metadata
            .latest_step_execution(&target.step_id)
            .map(|e| e.sequence)
            != target.sequence
        || metadata
            .step(&target.question_step)
            .and_then(|s| s.pending_question.as_ref())
            != Some(&target.pending_question)
        || metadata
            .step(&target.step_id)
            .and_then(|s| s.worktree.as_ref())
            .or_else(|| {
                metadata
                    .step(&target.question_step)
                    .and_then(|s| s.worktree.as_ref())
            })
            != Some(path)
    {
        bail!("Checkpoint execution has changed")
    }
    Ok(())
}

fn checkpoint_snapshot(
    cache: &std::sync::Mutex<CheckpointSnapshotCache>,
    base: &Utf8Path,
    target: &AgentWorktreeDiffTarget,
) -> Arc<CheckpointSnapshot> {
    let key = checkpoint_snapshot_key(target);
    let start_generation = if let Ok(entries) = cache.lock() {
        if let Some((built_at, snapshot)) = entries.entries.get(&key)
            && built_at.elapsed() < CHECKPOINT_SNAPSHOT_TTL
        {
            return Arc::clone(snapshot);
        }
        entries.generation
    } else {
        0
    };
    let verification =
        verify_agent_worktree_checkpoint(base, target).map_err(|error| format!("{error:#}"));
    let changes = if verification.is_ok() {
        agent_worktree_changes(&target.worktree_path).map_err(|error| format!("{error:#}"))
    } else {
        Ok(Default::default())
    };
    let snapshot = Arc::new(CheckpointSnapshot {
        verification,
        changes,
    });
    if let Ok(mut entries) = cache.lock() {
        // Do not install a snapshot built before a refresh invalidated this
        // execution's shared handle.
        if entries.generation == start_generation {
            if entries.entries.len() >= 64 {
                entries
                    .entries
                    .retain(|_, (built_at, _)| built_at.elapsed() < CHECKPOINT_SNAPSHOT_TTL);
            }
            entries
                .entries
                .insert(key, (std::time::Instant::now(), Arc::clone(&snapshot)));
        }
    }
    snapshot
}

fn load_agent_worktree_git_diff_content(
    base: &Utf8Path,
    target: &AgentWorktreeDiffTarget,
    info: &mut SnapshotInfo,
    checkpoint_cache: &std::sync::Mutex<CheckpointSnapshotCache>,
) -> GitDiffContent {
    if !target.worktree_path.exists() {
        return GitDiffContent::Unreadable(format!(
            "task worktree is unavailable: {}",
            target.worktree_path
        ));
    }
    let snapshot = checkpoint_snapshot(checkpoint_cache, base, target);
    if let Err(error) = &snapshot.verification {
        return GitDiffContent::Unreadable(format!("Checkpoint capture failed: {error}"));
    }
    let changes = match &snapshot.changes {
        Ok(changes) => changes,
        Err(error) => {
            return GitDiffContent::Unreadable(format!("Checkpoint capture failed: {error}"));
        }
    };
    let change = changes
        .get(&target.path)
        .cloned()
        .unwrap_or_else(|| WorktreeChange {
            old: target.path.clone(),
            new: target.path.clone(),
            mode: None,
        });
    let left_path = change.old.clone();
    let path = &change.new;
    let alias = if left_path == target.path {
        path.clone()
    } else {
        left_path.clone()
    };
    let left = GitDiffSide {
        title: format!("HEAD:{}", git_path_label(&left_path)),
        path: Some(Utf8PathBuf::from(left_path.clone())),
        source: GitContentSource::Head {
            path: left_path.clone(),
            missing_is_empty: true,
        },
    };
    let right = GitDiffSide {
        title: format!(
            "snapshot {} #{}:{}",
            target.step_id,
            target.execution,
            git_path_label(path)
        ),
        path: Some(Utf8PathBuf::from(path.clone())),
        source: GitContentSource::Worktree {
            path: path.clone(),
            missing_is_empty: true,
        },
    };
    let result = load_git_diff_document(&target.worktree_path, left, right);
    info.rename_alias = (alias != target.path).then_some(alias);
    result
        .map(|mut doc| {
            if let Some(mode) = &change.mode {
                doc.clean = false;
                if !doc.newline_note.is_empty() {
                    doc.newline_note.push_str(" · ");
                }
                doc.newline_note.push_str(mode);
            }
            GitDiffContent::Diff(doc.into())
        })
        .unwrap_or_else(GitDiffContent::from)
}

fn load_git_diff_document(
    base: &Utf8Path,
    mut left: GitDiffSide,
    mut right: GitDiffSide,
) -> std::result::Result<GitDiffDocument, GitSideContentError> {
    let read = |side: &mut GitDiffSide| {
        let content = load_git_diff_side(base, side)
            .map_err(|e| GitSideContentError::Unreadable(format!("{}: {e:#}", side.title)))?;
        git_side_lines(content)
    };
    let left_lines = read(&mut left)?;
    let right_lines = read(&mut right)?;
    Ok(document_from_lines(left, right, left_lines, right_lines))
}

fn document_from_lines(
    left: GitDiffSide,
    right: GitDiffSide,
    mut left_lines: Vec<String>,
    mut right_lines: Vec<String>,
) -> GitDiffDocument {
    let large = [&left_lines, &right_lines].iter().any(|lines| {
        lines.iter().map(String::len).sum::<usize>() > preview_layout::INLINE as usize
    });
    let normalize = |lines: &mut Vec<String>| {
        let mut endings = Vec::new();
        let mut crlf = 0;
        let mut lf = 0;
        let missing = lines.last().is_some_and(|line| !line.ends_with('\n'));
        for line in lines {
            if line.ends_with('\n') {
                line.pop();
                endings.push(line.ends_with('\r'));
                if line.ends_with('\r') {
                    line.pop();
                    crlf += 1;
                } else {
                    lf += 1;
                }
            }
        }
        (
            missing,
            endings,
            match (crlf, lf) {
                (0, 0) => "",
                (0, _) => "LF",
                (_, 0) => "CRLF",
                _ => "mixed",
            },
        )
    };
    let (left_missing, left_types, left_ending) = normalize(&mut left_lines);
    let (right_missing, right_types, right_ending) = normalize(&mut right_lines);
    let mut notes = Vec::new();
    if left_missing || right_missing {
        let side = match (left_missing, right_missing) {
            (true, true) => "Both sides",
            (true, false) => "Baseline",
            _ => "Result",
        };
        notes.push(format!("{side} · no final newline"));
    }
    if left_ending != right_ending && !left_ending.is_empty() && !right_ending.is_empty() {
        notes.push(format!("{left_ending} → {right_ending}"))
    }
    let mut rows = align_diff_lines(&left_lines, &right_lines);
    if left_ending == "mixed"
        && right_ending == "mixed"
        && rows.iter().any(|row| {
            if let (Some(l), Some(r)) = (&row.left, &row.right) {
                return left_types
                    .get(l.number - 1)
                    .zip(right_types.get(r.number - 1))
                    .is_some_and(|(a, b)| a != b);
            }
            false
        })
    {
        notes.push("mixed LF → CRLF or CRLF → LF".into());
    }
    for row in &mut rows {
        if row.kind == DiffRowKind::Unchanged
            && (left_missing
                && row
                    .left
                    .as_ref()
                    .is_some_and(|l| l.number == left_lines.len()))
                != (right_missing
                    && row
                        .right
                        .as_ref()
                        .is_some_and(|l| l.number == right_lines.len()))
        {
            row.kind = DiffRowKind::Modified;
        }
    }
    GitDiffDocument {
        large,
        newline_note: notes.join(" · "),
        clean: left_types == right_types
            && left_missing == right_missing
            && diff_hunk_starts(&rows).next().is_none(),
        left_title: left.title,
        right_title: right.title,
        left_path: left.path,
        right_path: right.path,
        rows,
    }
}

fn dedupe_changed_file_paths(paths: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut deduped = Vec::new();
    for path in paths {
        let path = path.as_str();
        if path.is_empty() || !seen.insert(path.to_owned()) {
            continue;
        }
        deduped.push(path.to_owned());
    }
    deduped
}

#[derive(Clone)]
struct WorktreeChange {
    old: String,
    new: String,
    mode: Option<String>,
}

/// Full raw comparison parsed once into a path-keyed map (both rename
/// endpoints keyed), so a pathspec cannot hide a rename endpoint.
fn agent_worktree_changes(
    worktree: &Utf8Path,
) -> Result<std::collections::BTreeMap<String, WorktreeChange>> {
    let bytes = run_tui_git_bytes_at(worktree, ["diff", "--raw", "-z", "HEAD", "--"])?;
    let raw = String::from_utf8_lossy(&bytes);
    let mut fields = raw.split_terminator('\0');
    let mut changes = std::collections::BTreeMap::new();
    while let Some(header) = fields.next() {
        let mut parts = header.trim_start_matches(':').split_whitespace();
        let before = parts.next().context("missing original mode")?;
        let after = parts.next().context("missing result mode")?;
        let status = parts.next_back().context("missing change status")?;
        let first = fields.next().context("missing change path")?;
        let new = if status.starts_with(['R', 'C']) {
            fields.next().context("missing destination path")?
        } else {
            first
        };
        let old = if status.starts_with('R') { first } else { new };
        let change = WorktreeChange {
            old: old.to_owned(),
            new: new.to_owned(),
            mode: (before != after).then(|| format!("Mode {before} → {after}")),
        };
        changes
            .entry(change.old.clone())
            .or_insert_with(|| change.clone());
        changes.entry(change.new.clone()).or_insert(change);
    }
    Ok(changes)
}

pub(super) fn align_diff_lines(left: &[String], right: &[String]) -> Vec<DiffRow> {
    let old = left.iter().map(String::as_str).collect::<Vec<_>>();
    let new = right.iter().map(String::as_str).collect::<Vec<_>>();
    let mut rows = Vec::new();
    let mut push = |a: Option<usize>, b: Option<usize>, kind| {
        rows.push(DiffRow {
            left: a.map(|i| diff_line(i, old[i])),
            right: b.map(|j| diff_line(j, new[j])),
            kind,
        })
    };
    for op in TextDiff::from_slices(&old, &new).ops() {
        let mut a = op.old_range();
        let mut b = op.new_range();
        if op.tag() == DiffTag::Equal {
            for (i, j) in a.zip(b) {
                push(Some(i), Some(j), DiffRowKind::Unchanged);
            }
            continue;
        }
        let (x, y) = (a.start, b.start);
        for (i, j) in replacement_pairs(&old[a.clone()], &new[b.clone()]) {
            for k in a.start..x + i {
                push(Some(k), None, DiffRowKind::Deleted);
            }
            for k in b.start..y + j {
                push(None, Some(k), DiffRowKind::Added);
            }
            push(Some(x + i), Some(y + j), DiffRowKind::Modified);
            a.start = x + i + 1;
            b.start = y + j + 1;
        }
        for k in a {
            push(Some(k), None, DiffRowKind::Deleted);
        }
        for k in b {
            push(None, Some(k), DiffRowKind::Added);
        }
    }
    rows
}

// Weighted increasing subsequence. A prefix-max tree avoids a dense matrix
// when only the eight nearest lines in either direction are candidates.
fn replacement_pairs(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    if old.is_empty() || new.is_empty() {
        return Vec::new();
    }
    const MAX_PAIRS: usize = 1024;
    const MAX_BYTES: usize = 16 * 1024;
    const RADIUS: usize = 8;
    const MIN_RATIO: f32 = 0.55;
    let bounded = old.len().saturating_mul(new.len()) > MAX_PAIRS
        || old.iter().chain(new).map(|s| s.len()).sum::<usize>() > MAX_BYTES;
    #[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
    struct Score {
        trimmed: usize,
        similarity: u64,
        proximity: std::cmp::Reverse<usize>,
        path: usize,
    }
    let mut tree = vec![Score::default(); new.len() + 1];
    let mut paths = Vec::new();
    let best = |tree: &[Score], mut end: usize| {
        let mut score = Score::default();
        while end > 0 {
            score = score.max(tree[end]);
            end &= end - 1;
        }
        score
    };
    for (i, &left) in old.iter().enumerate() {
        let window = if bounded {
            i.saturating_sub(RADIUS)..(i + RADIUS + 1).min(new.len())
        } else {
            0..new.len()
        };
        // Descending updates prevent reusing the same old line.
        for j in window.rev() {
            let right = new[j];
            let trimmed = left.trim() == right.trim();
            let ratio = if trimmed {
                1.0
            } else if bounded {
                // Keep each nearby comparison linear even for many long lines.
                let (a, b) = (left.chars().count(), right.chars().count());
                let prefix = common_prefix_char_count(left, right);
                let suffix = common_suffix_char_count(left, right, prefix, a, b);
                2.0 * (prefix + suffix) as f32 / (a + b) as f32
            } else {
                TextDiff::from_chars(left, right).ratio()
            };
            if ratio < MIN_RATIO {
                continue;
            }
            let mut score = best(&tree, j);
            paths.push(((i, j), score.path));
            score.path = paths.len();
            score.trimmed += usize::from(trimmed);
            score.similarity += (ratio * 1_000_000.0).round() as u64;
            score.proximity.0 += i.abs_diff(j);
            let mut k = j + 1;
            while k < tree.len() {
                tree[k] = tree[k].max(score);
                k += k & k.wrapping_neg();
            }
        }
    }
    let mut path = best(&tree, new.len()).path;
    let mut pairs = Vec::new();
    while path > 0 {
        let (pair, previous) = paths[path - 1];
        pairs.push(pair);
        path = previous;
    }
    pairs.reverse();
    pairs
}

impl GitDiffPresentation {
    fn new(document: &GitDiffDocument, tab: &GitDiffTab, width: u16) -> Self {
        let layout = effective_git_diff_layout(tab.layout_mode, document, width);
        let visible =
            git_diff_folded_source_rows(document, tab.collapse_unchanged, &tab.revealed_ranges);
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

    fn hunk_start(&self, source: usize) -> usize {
        // Unified may display a later removal before the first aligned addition.
        self.rows
            .iter()
            .position(|row| row.source_index() >= source)
            .unwrap_or(0)
    }

    fn display_index_for_source(&self, source: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| match row {
                GitDiffDisplayRow::Source { source_index, .. } => *source_index == source,
                GitDiffDisplayRow::Placeholder { start, end } => source >= *start && source < *end,
            })
            .or_else(|| self.rows.len().checked_sub(1))
    }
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
        let mut rows = Vec::with_capacity(presentation.rows.len());
        let mut row_heights = Vec::with_capacity(presentation.rows.len());
        for display_row in &presentation.rows {
            // Apply selection only to visible gutters, so moving it reuses the wrapped rows.
            let is_selected = false;
            let mut starts = [Vec::new(), Vec::new()];
            let (mut left, mut right, unified) = match display_row {
                GitDiffDisplayRow::Placeholder { start, end } => {
                    let placeholder =
                        diff_placeholder_line(*start, *end, left_width, is_selected, palette);
                    let right_placeholder =
                        diff_placeholder_line(*start, *end, right_width, is_selected, palette);
                    (
                        vec![placeholder.clone()],
                        vec![right_placeholder],
                        vec![placeholder],
                    )
                }
                GitDiffDisplayRow::Source { source_index, side } => {
                    let row = &document.rows[*source_index];
                    if presentation.layout == EffectiveGitDiffLayout::Split {
                        let left = diff_render_wrapped_side_lines(
                            row,
                            DiffSide::Left,
                            left_highlighted
                                .get(*source_index)
                                .cloned()
                                .unwrap_or_default(),
                            left_number_width,
                            left_width,
                            is_selected,
                            palette,
                            ascii,
                            &mut starts[0],
                        );
                        let right = diff_render_wrapped_side_lines(
                            row,
                            DiffSide::Right,
                            right_highlighted
                                .get(*source_index)
                                .cloned()
                                .unwrap_or_default(),
                            right_number_width,
                            right_width,
                            is_selected,
                            palette,
                            ascii,
                            &mut starts[1],
                        );
                        (left, right, Vec::new())
                    } else {
                        let unified_side = match side {
                            GitDiffAnchorSide::Old => DiffSide::Left,
                            GitDiffAnchorSide::New
                            | GitDiffAnchorSide::Both
                            | GitDiffAnchorSide::Placeholder => DiffSide::Right,
                        };
                        let highlighted = match unified_side {
                            DiffSide::Left => left_highlighted
                                .get(*source_index)
                                .cloned()
                                .unwrap_or_default(),
                            DiffSide::Right => right_highlighted
                                .get(*source_index)
                                .cloned()
                                .unwrap_or_default(),
                        };
                        let unified = diff_render_unified_lines(
                            row,
                            *side,
                            highlighted,
                            left_number_width,
                            right_number_width,
                            left_width,
                            is_selected,
                            palette,
                            ascii,
                            &mut starts[usize::from(unified_side == DiffSide::Right)],
                        );
                        (Vec::new(), Vec::new(), unified)
                    }
                }
            };
            let row_height = match presentation.layout {
                EffectiveGitDiffLayout::Split => left.len().max(right.len()).max(1),
                EffectiveGitDiffLayout::Unified => unified.len().max(1),
            };
            if presentation.layout == EffectiveGitDiffLayout::Split {
                let left_padding = diff_padding_line(
                    document,
                    display_row,
                    DiffSide::Left,
                    left_number_width,
                    left_width,
                    is_selected,
                    palette,
                );
                let right_padding = diff_padding_line(
                    document,
                    display_row,
                    DiffSide::Right,
                    right_number_width,
                    right_width,
                    is_selected,
                    palette,
                );
                while left.len() < row_height {
                    left.push(left_padding.clone());
                }
                while right.len() < row_height {
                    right.push(right_padding.clone());
                }
            }
            row_heights.push(row_height);
            rows.push(WrappedDiffRow {
                starts,
                left,
                right,
                unified,
            });
        }
        Self {
            rows,
            visual_map: GitDiffVisualMap::from_heights(row_heights),
        }
    }

    fn visual_line(&self, side: DiffSide, visual_row: usize) -> Option<&Line<'static>> {
        let (logical_row, local_row) = self.visual_map.visual_row(visual_row)?;
        let row = self.rows.get(logical_row)?;
        match side {
            DiffSide::Left => row.left.get(local_row),
            DiffSide::Right => row.right.get(local_row),
        }
    }

    fn unified_visual_line(&self, visual_row: usize) -> Option<&Line<'static>> {
        let (logical_row, local_row) = self.visual_map.visual_row(visual_row)?;
        self.rows.get(logical_row)?.unified.get(local_row)
    }
}

impl GitDiffVisualMap {
    fn from_heights(row_heights: Vec<usize>) -> Self {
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

    fn visual_start(&self, logical_row: usize) -> usize {
        if logical_row >= self.row_starts.len() {
            self.total_rows
        } else {
            self.row_starts[logical_row]
        }
    }

    fn visual_row(&self, visual_row: usize) -> Option<(usize, usize)> {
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

pub(super) fn diff_line_totals(document: &GitDiffDocument) -> (usize, usize) {
    document
        .rows
        .iter()
        .fold((0, 0), |(added, deleted), row| match row.kind {
            DiffRowKind::Added => (added + 1, deleted),
            DiffRowKind::Deleted => (added, deleted + 1),
            DiffRowKind::Modified => (
                added + usize::from(row.right.is_some()),
                deleted + usize::from(row.left.is_some()),
            ),
            DiffRowKind::Unchanged => (added, deleted),
        })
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

fn position_git_diff_at_source(
    diff: &mut GitDiffTab,
    presentation: &GitDiffPresentation,
    source: usize,
) {
    diff.ensure_visible = true;
    diff.continuation = 0;
    diff.reading_position = None;
    diff.cursor = presentation.hunk_start(source);
    diff.scroll = presentation
        .display_index_for_source(source.saturating_sub(DIFF_HUNK_CONTEXT))
        .unwrap_or(diff.cursor)
        .min(diff.cursor);
    update_git_diff_anchors(diff, presentation);
}

fn update_git_diff_anchors(diff: &mut GitDiffTab, presentation: &GitDiffPresentation) {
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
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
    diff.cursor_anchor = anchored(diff.cursor, diff.cursor_anchor.as_ref());
    diff.viewport_anchor = anchored(diff.scroll, diff.viewport_anchor.as_ref());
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
    nav: preview_layout::Navigation,
    wheel: preview_layout::Navigation,
}

impl GitDiffTab {
    pub(super) fn large(&self) -> bool {
        matches!(&self.content,GitDiffContent::Diff(doc) if doc.large)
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

fn build_wrap(diff: &mut GitDiffTab, width: u16, palette: ThemePalette, ascii: bool) {
    remap_now(diff, width);
    let GitDiffContent::Diff(doc) = &diff.content else {
        return;
    };
    let presentation = GitDiffPresentation::new(doc, diff, width);
    let (left, right) = match presentation.layout {
        EffectiveGitDiffLayout::Split => (width.div_ceil(2), width / 2),
        EffectiveGitDiffLayout::Unified => (width, width),
    };
    let rows = WrappedGitDiffRows::new(
        doc,
        &presentation,
        left.saturating_sub(2),
        right.saturating_sub(2),
        palette,
        diff.syntax.as_deref(),
        ascii,
    );
    if let Some((side, offset)) = diff.reading_position
        && let Some(row) = rows.rows.get(diff.scroll)
    {
        diff.continuation = row.starts[side].partition_point(|&start| start <= offset);
    }
    diff.wrapped = Some(Arc::new(CachedWrap {
        colored: diff.syntax.as_ref().is_some_and(|s| s.palette == palette),
        ascii,
        width,
        palette,
        mode: diff.layout_mode,
        collapsed: diff.collapse_unchanged,
        reveals: diff.revealed_ranges.clone(),
        totals: diff_line_totals(doc),
        hunks: diff_hunk_starts(&doc.rows).collect(),
        presentation: presentation.into(),
        rows,
    }));
}

fn remap_git_diff_anchors(diff: &mut GitDiffTab, width: u16) -> Option<usize> {
    if diff.large() {
        return None;
    }
    remap_now(diff, width)
}

fn remap_now(diff: &mut GitDiffTab, width: u16) -> Option<usize> {
    let GitDiffContent::Diff(document) = &diff.content else {
        return None;
    };
    let presentation = GitDiffPresentation::new(document, diff, width);
    if presentation.rows.is_empty() {
        diff.cursor = 0;
        diff.scroll = 0;
        return None;
    }
    let cursor = diff
        .cursor_anchor
        .as_ref()
        .and_then(|anchor| resolve_git_diff_anchor(document, &presentation, anchor));
    let viewport = diff
        .viewport_anchor
        .as_ref()
        .and_then(|anchor| resolve_git_diff_anchor(document, &presentation, anchor));
    diff.cursor = cursor.unwrap_or_else(|| {
        let source = diff_hunk_starts(&document.rows)
            .nth(diff.hunk_index.unwrap_or(0))
            .unwrap_or(0);
        presentation.hunk_start(source)
    });
    diff.scroll = viewport
        .unwrap_or(diff.scroll)
        .min(presentation.rows.len() - 1);
    update_git_diff_anchors(diff, &presentation);
    cursor.map(|index| presentation.rows[index].source_index())
}

fn select_git_diff_display_row(
    diff: &mut GitDiffTab,
    presentation: &GitDiffPresentation,
    index: usize,
    viewport_height: usize,
) {
    if presentation.rows.is_empty() {
        return;
    }
    diff.ensure_visible = true;
    diff.continuation = 0;
    diff.reading_position = None;
    diff.cursor = index.min(presentation.rows.len() - 1);
    if diff.cursor < diff.scroll {
        diff.scroll = diff.cursor;
    }
    if diff.cursor >= diff.scroll.saturating_add(viewport_height.max(1)) {
        diff.scroll = diff
            .cursor
            .saturating_add(1)
            .saturating_sub(viewport_height.max(1));
    }
    update_git_diff_hunk_index(diff, presentation.rows[diff.cursor].source_index());
    update_git_diff_anchors(diff, presentation);
}

fn update_git_diff_hunk_index(diff: &mut GitDiffTab, source: usize) {
    if let Some(cache) = &diff.wrapped {
        diff.hunk_index = cache
            .hunks
            .partition_point(|&start| start <= source)
            .checked_sub(1);
    } else if let GitDiffContent::Diff(document) = &diff.content {
        diff.hunk_index = diff_hunk_starts(&document.rows)
            .take_while(|&start| start <= source)
            .count()
            .checked_sub(1);
    }
}

fn current_presentation(
    document: &GitDiffDocument,
    diff: &GitDiffTab,
    width: u16,
) -> Option<Arc<GitDiffPresentation>> {
    if document.large {
        return diff
            .wrapped
            .as_ref()
            .map(|cache| cache.presentation.clone());
    }
    Some(Arc::new(GitDiffPresentation::new(document, diff, width)))
}

fn move_git_diff_cursor(
    diff: &mut GitDiffTab,
    delta: isize,
    amount: usize,
    viewport_height: usize,
    width: u16,
) {
    if diff.waiting() {
        diff.layout.nav.shift(delta, amount);
        return;
    }
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
    let Some(presentation) = current_presentation(document, diff, width) else {
        return;
    };
    let target = if delta > 0 {
        diff.cursor.saturating_add(amount)
    } else {
        diff.cursor.saturating_sub(amount)
    };
    select_git_diff_display_row(diff, &presentation, target, viewport_height);
}

fn set_git_diff_cursor_edge(diff: &mut GitDiffTab, end: bool, viewport_height: usize, width: u16) {
    if diff.waiting() {
        diff.layout.nav.edge(end);
        diff.layout.wheel = Default::default();
        return;
    }
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
    let Some(presentation) = current_presentation(document, diff, width) else {
        return;
    };
    let target = if end {
        presentation.rows.len().saturating_sub(1)
    } else {
        0
    };
    select_git_diff_display_row(diff, &presentation, target, viewport_height);
}

fn toggle_git_diff_collapse(diff: &mut GitDiffTab, width: u16) {
    let anchor = diff.cursor_anchor.clone();
    diff.collapse_unchanged = !diff.collapse_unchanged;
    diff.revealed_ranges.clear();
    diff.cursor_anchor = anchor;
    remap_git_diff_anchors(diff, width);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum FoldRevealDirection {
    Upper,
    All,
    Lower,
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

fn reveal_selected_placeholder(diff: &mut GitDiffTab, direction: FoldRevealDirection, width: u16) {
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
    let Some(presentation) = current_presentation(document, diff, width) else {
        return;
    };
    let Some(GitDiffDisplayRow::Placeholder { start, end }) =
        presentation.rows.get(diff.cursor).cloned()
    else {
        return;
    };
    let reveal = match direction {
        FoldRevealDirection::Upper => start..start.saturating_add(DIFF_REVEAL_ROWS).min(end),
        FoldRevealDirection::All => start..end,
        FoldRevealDirection::Lower => end.saturating_sub(DIFF_REVEAL_ROWS).max(start)..end,
    };
    diff.revealed_ranges.push(reveal.clone());

    let source = if direction == FoldRevealDirection::Lower {
        reveal.end.saturating_sub(1)
    } else {
        reveal.start
    };
    if document.large {
        let row = &document.rows[source];
        let anchor = GitDiffAnchor {
            old_line: row.left.as_ref().map(|l| l.number),
            new_line: row.right.as_ref().map(|l| l.number),
            side: GitDiffAnchorSide::Both,
        };
        diff.cursor_anchor = Some(anchor.clone());
        diff.viewport_anchor = Some(anchor);
        diff.ensure_visible = true;
        return;
    }
    let next = GitDiffPresentation::new(document, diff, width);
    let index = next.display_index_for_source(source).unwrap_or(diff.cursor);
    select_git_diff_display_row(diff, &next, index, 1);
}

fn selection_after_hunk(diff: &GitDiffTab, document: &GitDiffDocument) -> bool {
    if let Some(cache) = &diff.wrapped
        && let Some(row) = cache.presentation.rows.get(diff.cursor)
    {
        return document.rows[row.source_index()].kind == DiffRowKind::Unchanged;
    }
    let Some(anchor) = &diff.cursor_anchor else {
        return false;
    };
    document.rows.iter().any(|row| {
        row.kind == DiffRowKind::Unchanged
            && row.left.as_ref().map(|line| line.number) == anchor.old_line
            && row.right.as_ref().map(|line| line.number) == anchor.new_line
    })
}

pub(super) fn navigate_git_diff_hunk(diff: &mut GitDiffTab, delta: isize, width: u16) {
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
    let Some(target) = diff.hunk_index.map_or_else(
        || (delta > 0).then_some(0),
        |index| {
            if delta < 0 && selection_after_hunk(diff, document) {
                Some(index)
            } else {
                index.checked_add_signed(delta)
            }
        },
    ) else {
        return;
    };
    let source = if let Some(cache) = &diff.wrapped {
        cache.hunks.get(target).copied()
    } else {
        diff_hunk_starts(&document.rows).nth(target)
    };
    let Some(source) = source else {
        return;
    };
    let Some(presentation) = current_presentation(document, diff, width) else {
        return;
    };
    diff.hunk_index = Some(target);
    position_git_diff_at_source(diff, &presentation, source);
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

fn set_visual_top(diff: &mut GitDiffTab, cache: &CachedWrap, top: usize) {
    let map = &cache.rows.visual_map;
    if let Some((row, offset)) = map.visual_row(top.min(map.total_rows.saturating_sub(diff.height)))
    {
        diff.scroll = row;
        diff.continuation = offset;
        update_git_diff_anchors(diff, &cache.presentation);
        // Continuation starts exclude the implicit first row at character zero.
        let starts = &cache.rows.rows[row].starts;
        let preferred = diff.reading_position.map_or(0, |(side, _)| side);
        let side = if starts[preferred].len() >= offset {
            preferred
        } else {
            1 - preferred
        };
        diff.reading_position = offset
            .checked_sub(1)
            .and_then(|i| starts[side].get(i))
            .map(|&pos| (side, pos));
        if offset > 0
            && cache.presentation.layout == EffectiveGitDiffLayout::Split
            && let Some(anchor) = &mut diff.viewport_anchor
        {
            anchor.side = if side == 0 {
                GitDiffAnchorSide::Old
            } else {
                GitDiffAnchorSide::New
            };
        }
    }
}

pub(super) fn scroll_git_diff_tab(diff: &mut GitDiffTab, delta: isize, amount: usize, width: u16) {
    if let GitDiffContent::Picker(files) = &diff.content {
        let last = filtered_files(files, &diff.filter)
            .count()
            .saturating_sub(1);
        diff.cursor = if delta > 0 {
            (diff.cursor + amount).min(last)
        } else {
            diff.cursor.saturating_sub(amount)
        };
        return;
    }
    if diff.waiting() {
        diff.layout.wheel.shift(delta, amount);
        return;
    }
    let GitDiffContent::Diff(document) = &diff.content else {
        return;
    };
    if let Some(cache) = diff.wrapped.clone() {
        let map = &cache.rows.visual_map;
        let max_visual_top = map.total_rows.saturating_sub(diff.height);
        let top = (map.visual_start(diff.scroll) + diff.continuation)
            .min(map.visual_start(diff.scroll + 1).saturating_sub(1))
            .min(max_visual_top);
        diff.ensure_visible = false;
        set_visual_top(
            diff,
            &cache,
            if delta > 0 {
                top.saturating_add(amount)
            } else {
                top.saturating_sub(amount)
            },
        );
        return;
    }
    let presentation = GitDiffPresentation::new(document, diff, width);
    let max_scroll = presentation.rows.len().saturating_sub(1);
    let scroll = if delta > 0 {
        diff.scroll.saturating_add(amount).min(max_scroll)
    } else {
        diff.scroll.saturating_sub(amount)
    };
    diff.scroll = scroll;
    update_git_diff_anchors(diff, &presentation);
}

pub(super) fn diff_hunk_starts(rows: &[DiffRow]) -> impl Iterator<Item = usize> {
    rows.iter().enumerate().filter_map(|(index, row)| {
        (row.kind != DiffRowKind::Unchanged
            && (index == 0 || rows[index - 1].kind == DiffRowKind::Unchanged))
            .then_some(index)
    })
}

fn compact_git_diff_tab_titles(targets: &[GitDiffTarget]) -> Vec<String> {
    let basenames = targets
        .iter()
        .map(git_diff_filename_label)
        .collect::<Vec<_>>();
    targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let same_basename = basenames
                .iter()
                .enumerate()
                .filter_map(|(candidate, basename)| {
                    (basename == &basenames[index]).then_some(candidate)
                })
                .collect::<Vec<_>>();
            if same_basename.len() == 1 {
                return basenames[index].clone();
            }
            let max_depth = same_basename
                .iter()
                .map(|candidate| git_path_parent_components(targets[*candidate].path()).len())
                .max()
                .unwrap_or(0);
            for depth in 1..=max_depth {
                let labels = same_basename
                    .iter()
                    .map(|candidate| git_diff_label_with_parent_depth(&targets[*candidate], depth))
                    .collect::<Vec<_>>();
                let unique = labels
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == labels.len();
                if unique {
                    return git_diff_label_with_parent_depth(target, depth);
                }
            }
            git_diff_collision_label(target, max_depth)
        })
        .collect()
}

fn git_diff_label_with_parent_depth(target: &GitDiffTarget, depth: usize) -> String {
    let base = git_diff_filename_label(target);
    if depth == 0 {
        return base;
    }
    let parents = git_path_parent_components(target.path());
    if parents.is_empty() {
        return base;
    }
    let start = parents.len().saturating_sub(depth);
    let parent = parents[start..]
        .iter()
        .map(|component| git_path_label(component))
        .collect::<Vec<_>>()
        .join("/");
    format!("{base} ({parent})")
}

fn git_diff_filename_label(target: &GitDiffTarget) -> String {
    let new_name = git_path_label(&git_path_basename(target.path().trim_end_matches('/')));
    match target.old_path() {
        Some(old_path) => {
            let old_name = git_path_label(&git_path_basename(old_path));
            if old_name == new_name {
                new_name
            } else {
                format!("{old_name} -> {new_name}")
            }
        }
        None => new_name,
    }
}

fn git_diff_collision_label(target: &GitDiffTarget, max_depth: usize) -> String {
    let base = git_diff_label_with_parent_depth(target, max_depth);
    match target {
        GitDiffTarget::Worktree(entry) => format!("{} ({})", base, entry.status.diff_label()),
        GitDiffTarget::CommitFile(file) => format!("{} ({})", base, file.short_commit),
        GitDiffTarget::Saved(t) => format!("{} (#{} {})", base, t.sequence, t.task),
        GitDiffTarget::AgentWorktree(target) => {
            format!(
                "{} ({} #{} {})",
                base,
                target.step_id,
                target.execution,
                &target.task_id.to_string()[..8]
            )
        }
    }
}

fn git_path_basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn git_path_parent_components(path: &str) -> Vec<String> {
    let mut components = path
        .split('/')
        .filter(|component| !component.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    components.pop();
    components
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffEmphasisRangeSource {
    Raw,
    ReplacementSubword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingDiffEmphasisRange {
    start: usize,
    end: usize,
    source: DiffEmphasisRangeSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WordSubwordRanges {
    range: Range<usize>,
    subwords: Vec<Range<usize>>,
}

fn git_diff_sides(entry: &GitChangeEntry) -> (GitDiffSide, GitDiffSide) {
    let path = entry.path.clone();
    let old_path = entry.old_path.clone().unwrap_or_else(|| path.clone());
    match entry.status {
        GitFileStatus::Staged => (
            GitDiffSide {
                title: format!("HEAD:{}", git_path_label(&old_path)),
                path: Some(Utf8PathBuf::from(old_path.clone())),
                source: GitContentSource::Head {
                    path: old_path,
                    missing_is_empty: true,
                },
            },
            GitDiffSide {
                title: format!("index:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::Index {
                    path,
                    missing_is_empty: true,
                },
            },
        ),
        GitFileStatus::Unstaged => (
            GitDiffSide {
                title: format!("index:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::IndexOrHead { path: path.clone() },
            },
            GitDiffSide {
                title: format!("worktree:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::Worktree {
                    path,
                    missing_is_empty: true,
                },
            },
        ),
        GitFileStatus::Untracked => (
            GitDiffSide {
                title: "empty".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
            GitDiffSide {
                title: format!("worktree:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::Worktree {
                    path,
                    missing_is_empty: false,
                },
            },
        ),
        GitFileStatus::Deleted => (
            GitDiffSide {
                title: format!("index:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::IndexOrHead { path },
            },
            GitDiffSide {
                title: "empty".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
        ),
        GitFileStatus::Renamed => (
            GitDiffSide {
                title: format!("HEAD:{}", git_path_label(&old_path)),
                path: Some(Utf8PathBuf::from(old_path.clone())),
                source: GitContentSource::Head {
                    path: old_path,
                    missing_is_empty: true,
                },
            },
            GitDiffSide {
                title: format!("index:{}", git_path_label(&path)),
                path: Some(Utf8PathBuf::from(path.clone())),
                source: GitContentSource::Index {
                    path,
                    missing_is_empty: true,
                },
            },
        ),
        GitFileStatus::Conflict => (
            GitDiffSide {
                title: "unsupported".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
            GitDiffSide {
                title: "unsupported".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
        ),
    }
}

fn git_committed_diff_sides(file: &GitCommitFile) -> (GitDiffSide, GitDiffSide) {
    let path = file.path.clone();
    let old_path = file.old_path.clone().unwrap_or_else(|| path.clone());
    let right = GitDiffSide {
        title: format!("{}:{}", file.short_commit, git_path_label(&path)),
        path: Some(Utf8PathBuf::from(path.clone())),
        source: GitContentSource::Revision {
            revision: file.commit.clone(),
            path: path.clone(),
            missing_is_empty: false,
        },
    };
    let parent_label = file.parent_short.as_deref().unwrap_or("empty");
    match file.status {
        GitCommitFileStatus::Added => (
            GitDiffSide {
                title: "empty".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
            right,
        ),
        GitCommitFileStatus::Deleted => (
            GitDiffSide {
                title: format!("{parent_label}:{}", git_path_label(&old_path)),
                path: Some(Utf8PathBuf::from(old_path.clone())),
                source: file
                    .parent
                    .as_ref()
                    .map_or(GitContentSource::Empty, |parent| {
                        GitContentSource::Revision {
                            revision: parent.clone(),
                            path: old_path,
                            missing_is_empty: false,
                        }
                    }),
            },
            GitDiffSide {
                title: "empty".to_owned(),
                path: None,
                source: GitContentSource::Empty,
            },
        ),
        GitCommitFileStatus::Modified | GitCommitFileStatus::Renamed => (
            GitDiffSide {
                title: format!("{parent_label}:{}", git_path_label(&old_path)),
                path: Some(Utf8PathBuf::from(old_path.clone())),
                source: file
                    .parent
                    .as_ref()
                    .map_or(GitContentSource::Empty, |parent| {
                        GitContentSource::Revision {
                            revision: parent.clone(),
                            path: old_path,
                            missing_is_empty: false,
                        }
                    }),
            },
            right,
        ),
    }
}

fn load_git_diff_side(base: &Utf8Path, side: &mut GitDiffSide) -> Result<FileContent> {
    let (data, optional) = match &side.source {
        GitContentSource::Empty => (None, true),
        GitContentSource::Revision {
            revision,
            path,
            missing_is_empty,
        } => (git_blob(base, revision, path)?, *missing_is_empty),
        GitContentSource::Head {
            path,
            missing_is_empty,
        } => (git_blob(base, "HEAD", path)?, *missing_is_empty),
        GitContentSource::Index {
            path,
            missing_is_empty,
        } => (git_blob(base, "", path)?, *missing_is_empty),
        GitContentSource::IndexOrHead { path } => {
            if let Some(content) = git_blob(base, "", path)? {
                return Ok(content);
            }
            side.title = format!("HEAD:{}", git_path_label(path));
            (git_blob(base, "HEAD", path)?, true)
        }
        GitContentSource::Worktree {
            path,
            missing_is_empty,
        } => {
            let path = resolve_git_worktree_file_path(base, path)?;
            let content = match fs::symlink_metadata(&path) {
                Ok(meta) if !meta.is_file() => bail!("Unsupported file type: {path}"),
                Ok(meta) if meta.len() > FILE_SIZE_LIMIT => Some(FileContent::TooLarge(meta.len())),
                Ok(_) => Some(diff_bytes(fs::read(&path)?)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            (content, *missing_is_empty)
        }
    };
    if let Some(content) = data {
        return Ok(content);
    }
    if !optional {
        bail!("Missing Git object {}", side.title)
    }
    side.title = "empty".into();
    side.path = None;
    Ok(FileContent::Text(Vec::new()))
}

fn diff_bytes(bytes: Vec<u8>) -> FileContent {
    if bytes.len() as u64 > FILE_SIZE_LIMIT {
        return FileContent::TooLarge(bytes.len() as u64);
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            FileContent::Text(text.split_inclusive('\n').map(str::to_owned).collect())
        }
        _ => FileContent::Binary,
    }
}

fn git_blob(base: &Utf8Path, revision: &str, path: &str) -> Result<Option<FileContent>> {
    let path = normalized_git_object_path(path)?;
    let listing = if revision.is_empty() {
        run_tui_git_bytes_at(
            base,
            [
                "--literal-pathspecs",
                "ls-files",
                "--stage",
                "-z",
                "--",
                &path,
            ],
        )?
    } else {
        if revision == "HEAD" {
            let head = run_tui_git_raw_at(base, ["rev-parse", "--verify", "--quiet", "HEAD"])?;
            if head.status_code == Some(1) {
                let name = run_tui_git_bytes_at(base, ["symbolic-ref", "HEAD"])?;
                if run_tui_git_raw_at(
                    base,
                    [
                        "show-ref",
                        "--verify",
                        "--quiet",
                        std::str::from_utf8(&name)?.trim(),
                    ],
                )?
                .status_code
                    == Some(1)
                {
                    return Ok(None);
                }
            }
        } else if !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("Invalid commit {revision}")
        }
        run_tui_git_bytes_at(
            base,
            [
                "--literal-pathspecs",
                "ls-tree",
                "-z",
                revision,
                "--",
                &path,
            ],
        )?
    };
    if listing.is_empty() {
        return Ok(None);
    }
    let record = std::str::from_utf8(&listing)?.trim_end_matches('\0');
    let (fields, name) = record.split_once('\t').context("invalid Git listing")?;
    if name != path || !fields.starts_with("100") {
        bail!("Unsupported or conflicted Git entry: {path}")
    }
    let oid = if revision.is_empty() {
        if !fields.ends_with(" 0") {
            bail!("Conflicted file: {path}")
        }
        fields.split_whitespace().nth(1)
    } else {
        fields.split_whitespace().nth(2)
    }
    .context("missing Git object ID")?;
    let objects = crate::git::cat_file_batch_at(
        base,
        &[oid.to_owned()],
        FILE_SIZE_LIMIT,
        super::git_panel::git_command::TUI_GIT_COMMAND_TIMEOUT,
    )?;
    match objects.into_iter().next() {
        Some(crate::git::BatchObject::Object { bytes, .. }) => Ok(Some(diff_bytes(bytes))),
        Some(crate::git::BatchObject::TooLarge { size, .. }) => {
            Ok(Some(FileContent::TooLarge(size)))
        }
        Some(crate::git::BatchObject::Missing { spec }) => {
            bail!("Missing Git object {spec}")
        }
        Some(crate::git::BatchObject::Error { message, .. }) => bail!("{message}"),
        None => bail!("Missing Git object {oid}"),
    }
}

pub(super) fn normalized_git_object_path(path: &str) -> Result<String> {
    normalize_untrusted_relative_path(Utf8Path::new(path))
        .with_context(|| format!("invalid git object path: {path}"))?;
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    if path.contains('\0')
        || (cfg!(windows) && path.contains(':'))
        || path
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git"))
    {
        bail!("invalid git object path: {path}")
    }
    Ok(path)
}

fn resolve_git_worktree_file_path(base: &Utf8Path, path: &str) -> Result<Utf8PathBuf> {
    let roots = ContainmentRoots::from_existing_dirs([(base, "git repository")])?;
    let path = normalized_git_object_path(path)?;
    roots.resolve_exact_relative_or_missing(base, Utf8Path::new(&path), "git worktree file")
}

fn git_side_lines(content: FileContent) -> std::result::Result<Vec<String>, GitSideContentError> {
    match content {
        FileContent::Text(lines) => Ok(lines),
        FileContent::Large(lines) => Ok(Arc::unwrap_or_clone(lines)),
        FileContent::Binary => Err(GitSideContentError::Binary),
        FileContent::TooLarge(size) => Err(GitSideContentError::TooLarge(size)),
        FileContent::Unreadable(error) => Err(GitSideContentError::Unreadable(error)),
    }
}

fn diff_row_side(row: &DiffRow, side: DiffSide) -> Option<&DiffLine> {
    match side {
        DiffSide::Left => row.left.as_ref(),
        DiffSide::Right => row.right.as_ref(),
    }
}

fn diff_line_number_width(document: &GitDiffDocument, side: DiffSide) -> usize {
    document
        .rows
        .iter()
        .filter_map(|row| diff_row_side(row, side).map(|line| line.number))
        .max()
        .unwrap_or(0)
        .max(1)
        .to_string()
        .len()
}

fn wrap_diff_content(
    content: Line<'static>,
    source: Option<&DiffLine>,
    width: usize,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    // Keep tabs atomic and count their original character once, even when
    // the four display cells would straddle a wrap boundary.
    let Some(line) = source.filter(|l| {
        width > 0
            && (l.text.contains('\t') || content.spans.iter().any(|s| s.content.contains('·')))
    }) else {
        return soft_wrap_with_offsets(&content, width as u16, |i| {
            if i > 0 {
                starts.push(i)
            }
        });
    };
    let mut rows = Vec::new();
    let mut spans = Vec::new();
    let mut chars = line.text.chars().enumerate();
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

#[allow(clippy::too_many_arguments)]
fn diff_render_wrapped_side_lines(
    row: &DiffRow,
    side: DiffSide,
    highlighted: Vec<Span<'static>>,
    number_width: usize,
    width: u16,
    selected: bool,
    palette: ThemePalette,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    let background = diff_row_background(row.kind, side, palette);
    let highlighted = if highlighted.is_empty()
        && let Some(line) = diff_row_side(row, side)
    {
        vec![Span::styled(
            line.text.clone(),
            style_with_bg(palette.text_style(), background),
        )]
    } else {
        highlighted
    };
    let content_spans = if highlighted.is_empty() {
        vec![Span::styled(
            String::new(),
            style_with_bg(palette.text_style(), background),
        )]
    } else {
        highlighted
    };
    let content_width = usize::from(width).saturating_sub(number_width.saturating_add(3));
    let content_line = Line::from(content_spans);
    let wrapped_content = wrap_diff_content(
        content_line,
        diff_row_side(row, side),
        content_width,
        ascii,
        starts,
    );
    wrapped_content
        .into_iter()
        .enumerate()
        .map(|(index, content)| {
            let gutter =
                diff_line_number_gutter(row, side, number_width, index == 0, selected, palette);
            diff_line_with_gutter(gutter, content, width, background)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn diff_render_unified_lines(
    row: &DiffRow,
    anchor_side: GitDiffAnchorSide,
    highlighted: Vec<Span<'static>>,
    old_number_width: usize,
    new_number_width: usize,
    width: u16,
    selected: bool,
    palette: ThemePalette,
    ascii: bool,
    starts: &mut Vec<usize>,
) -> Vec<Line<'static>> {
    let side = if anchor_side == GitDiffAnchorSide::Old {
        DiffSide::Left
    } else {
        DiffSide::Right
    };
    let background = diff_row_background(row.kind, side, palette);
    let gutter_width = old_number_width
        .saturating_add(new_number_width)
        .saturating_add(4);
    let content_width = usize::from(width).saturating_sub(gutter_width);
    let content = Line::from(if highlighted.is_empty() {
        vec![Span::styled(
            diff_row_side(row, side).map_or_else(String::new, |line| line.text.clone()),
            style_with_bg(palette.text_style(), background),
        )]
    } else {
        highlighted
    });
    wrap_diff_content(
        content,
        diff_row_side(row, side),
        content_width,
        ascii,
        starts,
    )
    .into_iter()
    .enumerate()
    .map(|(continuation, content)| {
        let style = if selected {
            Style::default()
                .fg(palette.selection_fg)
                .bg(palette.selection_bg)
        } else {
            style_with_bg(Style::default().fg(palette.muted), background)
        };
        let (old, new) = if continuation > 0 {
            (None, None)
        } else {
            match anchor_side {
                GitDiffAnchorSide::Old => (row.left.as_ref().map(|line| line.number), None),
                GitDiffAnchorSide::New => (None, row.right.as_ref().map(|line| line.number)),
                GitDiffAnchorSide::Both => (
                    row.left.as_ref().map(|line| line.number),
                    row.right.as_ref().map(|line| line.number),
                ),
                GitDiffAnchorSide::Placeholder => (None, None),
            }
        };
        let marker = if continuation > 0 {
            ' '
        } else {
            diff_semantic_marker(row.kind, side)
        };
        let gutter = Span::styled(
            format!(
                "{marker} {:>old_number_width$} {:>new_number_width$} ",
                old.filter(|&n| n != 0)
                    .map_or_else(String::new, |value| value.to_string()),
                new.filter(|&n| n != 0)
                    .map_or_else(String::new, |value| value.to_string())
            ),
            style,
        );
        diff_line_with_gutter(gutter, content, width, background)
    })
    .collect()
}

fn diff_placeholder_line(
    start: usize,
    end: usize,
    width: u16,
    selected: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let hidden = end.saturating_sub(start);
    let label = format!("↑20 all 20↓  {hidden} unchanged lines");
    let style = if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
    } else {
        palette.muted_style()
    };
    let mut spans = vec![Span::styled(label, style)];
    let used = usize::from(spans_width(&spans));
    if used < usize::from(width) {
        spans.push(Span::styled(
            " ".repeat(usize::from(width) - used),
            palette.muted_style(),
        ));
    }
    Line::from(truncate_spans_to_width(spans, width))
}

fn diff_padding_line(
    document: &GitDiffDocument,
    display_row: &GitDiffDisplayRow,
    side: DiffSide,
    number_width: usize,
    width: u16,
    selected: bool,
    palette: ThemePalette,
) -> Line<'static> {
    let GitDiffDisplayRow::Source { source_index, .. } = display_row else {
        return blank_line(width);
    };
    let row = &document.rows[*source_index];
    let background = diff_row_background(row.kind, side, palette);
    diff_line_with_gutter(
        diff_line_number_gutter(row, side, number_width, false, selected, palette),
        Line::default(),
        width,
        background,
    )
}

fn diff_line_number_gutter(
    row: &DiffRow,
    side: DiffSide,
    number_width: usize,
    show_number: bool,
    selected: bool,
    palette: ThemePalette,
) -> Span<'static> {
    let background = diff_row_background(row.kind, side, palette);
    let number_style = if selected {
        Style::default()
            .fg(palette.selection_fg)
            .bg(palette.selection_bg)
    } else {
        style_with_bg(Style::default().fg(palette.muted), background)
    };
    let marker = if show_number {
        diff_semantic_marker(row.kind, side)
    } else {
        ' '
    };
    let number = if show_number {
        diff_row_side(row, side)
            .filter(|line| line.number != 0)
            .map_or_else(
                || format!("{marker} {:>number_width$} ", ""),
                |line| format!("{marker} {:>number_width$} ", line.number),
            )
    } else {
        format!("  {:>number_width$} ", "")
    };
    Span::styled(number, number_style)
}

fn diff_semantic_marker(kind: DiffRowKind, side: DiffSide) -> char {
    match (kind, side) {
        (DiffRowKind::Added, DiffSide::Right) | (DiffRowKind::Modified, DiffSide::Right) => '+',
        (DiffRowKind::Deleted, DiffSide::Left) | (DiffRowKind::Modified, DiffSide::Left) => '-',
        _ => ' ',
    }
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

fn blank_line(width: u16) -> Line<'static> {
    Line::from(Span::raw(" ".repeat(usize::from(width))))
}

pub(super) fn diff_emphasis_ranges(row: &DiffRow, side: DiffSide) -> Vec<Range<usize>> {
    match row.kind {
        DiffRowKind::Added if side == DiffSide::Right => {
            whole_line_emphasis_range(row.right.as_ref())
        }
        DiffRowKind::Deleted if side == DiffSide::Left => {
            whole_line_emphasis_range(row.left.as_ref())
        }
        DiffRowKind::Modified => match (row.left.as_ref(), row.right.as_ref()) {
            (Some(left), Some(right)) => {
                modified_line_emphasis_ranges(&left.text, &right.text, side)
            }
            _ => Vec::new(),
        },
        DiffRowKind::Unchanged | DiffRowKind::Added | DiffRowKind::Deleted => Vec::new(),
    }
}

fn whole_line_emphasis_range(line: Option<&DiffLine>) -> Vec<Range<usize>> {
    let Some(line) = line else {
        return Vec::new();
    };
    let len = line.text.chars().count();
    single_emphasis_range(0, len)
}

fn modified_line_emphasis_ranges(left: &str, right: &str, side: DiffSide) -> Vec<Range<usize>> {
    if left == right {
        return Vec::new();
    }
    if left.len().saturating_add(right.len()) > DIFF_INTRALINE_DIFF_BYTE_LIMIT {
        return modified_line_edge_emphasis_ranges(left, right, side);
    }
    modified_line_text_diff_emphasis_ranges(left, right, side)
}

fn modified_line_text_diff_emphasis_ranges(
    left: &str,
    right: &str,
    side: DiffSide,
) -> Vec<Range<usize>> {
    let diff = TextDiff::from_chars(left, right);
    let mut ranges = Vec::new();
    for op in diff.ops() {
        let (tag, left_range, right_range) = op.as_tag_tuple();
        match (tag, side) {
            (DiffTag::Equal, _) => {}
            (DiffTag::Delete, DiffSide::Left) => {
                push_pending_emphasis_range(&mut ranges, left_range, DiffEmphasisRangeSource::Raw);
            }
            (DiffTag::Insert, DiffSide::Right) => {
                push_pending_emphasis_range(&mut ranges, right_range, DiffEmphasisRangeSource::Raw);
            }
            (DiffTag::Replace, DiffSide::Left) => {
                push_replacement_subword_emphasis_ranges(&mut ranges, left, left_range);
            }
            (DiffTag::Replace, DiffSide::Right) => {
                push_replacement_subword_emphasis_ranges(&mut ranges, right, right_range);
            }
            (DiffTag::Delete, DiffSide::Right) | (DiffTag::Insert, DiffSide::Left) => {}
        }
    }
    let text = match side {
        DiffSide::Left => left,
        DiffSide::Right => right,
    };
    finalize_modified_line_emphasis_ranges(text, ranges)
}

fn push_replacement_subword_emphasis_ranges(
    ranges: &mut Vec<PendingDiffEmphasisRange>,
    text: &str,
    changed: Range<usize>,
) {
    if changed.start >= changed.end {
        return;
    }

    let mut cursor = changed.start;
    for word in word_subword_ranges(text) {
        if !ranges_overlap(&word.range, &changed) {
            continue;
        }

        let overlap_start = word.range.start.max(changed.start);
        let overlap_end = word.range.end.min(changed.end);
        if cursor < overlap_start {
            push_pending_emphasis_range(
                ranges,
                cursor..overlap_start,
                DiffEmphasisRangeSource::Raw,
            );
        }

        if let Some(range) = changed_subword_range(&word, &changed) {
            push_pending_emphasis_range(ranges, range, DiffEmphasisRangeSource::ReplacementSubword);
        } else {
            push_pending_emphasis_range(
                ranges,
                overlap_start..overlap_end,
                DiffEmphasisRangeSource::Raw,
            );
        }
        cursor = overlap_end;
    }

    if cursor < changed.end {
        push_pending_emphasis_range(ranges, cursor..changed.end, DiffEmphasisRangeSource::Raw);
    }
}

fn push_pending_emphasis_range(
    ranges: &mut Vec<PendingDiffEmphasisRange>,
    range: Range<usize>,
    source: DiffEmphasisRangeSource,
) {
    if range.start >= range.end {
        return;
    }
    ranges.push(PendingDiffEmphasisRange {
        start: range.start,
        end: range.end,
        source,
    });
}

fn word_subword_ranges(text: &str) -> Vec<WordSubwordRanges> {
    let chars = text.chars().collect::<Vec<_>>();
    let mut words = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !is_word_char(chars[index]) {
            index += 1;
            continue;
        }

        let start = index;
        index += 1;
        while index < chars.len() && is_word_char(chars[index]) {
            index += 1;
        }
        words.push(WordSubwordRanges {
            range: start..index,
            subwords: subword_ranges_for_word(&chars[start..index], start),
        });
    }
    words
}

fn subword_ranges_for_word(chars: &[char], word_start: usize) -> Vec<Range<usize>> {
    let mut subwords = Vec::new();
    let mut segment_start = None;
    for (index, ch) in chars.iter().copied().enumerate() {
        if ch == '_' {
            if let Some(start) = segment_start.take() {
                push_camel_subword_ranges(&mut subwords, &chars[start..index], word_start + start);
            }
        } else if segment_start.is_none() {
            segment_start = Some(index);
        }
    }
    if let Some(start) = segment_start {
        push_camel_subword_ranges(&mut subwords, &chars[start..], word_start + start);
    }
    subwords
}

fn push_camel_subword_ranges(subwords: &mut Vec<Range<usize>>, chars: &[char], offset: usize) {
    if chars.is_empty() {
        return;
    }

    let mut start = 0;
    for index in 1..chars.len() {
        let previous = chars[index - 1];
        let current = chars[index];
        let next = chars.get(index + 1).copied();
        if is_camel_subword_boundary(previous, current, next) {
            subwords.push(offset + start..offset + index);
            start = index;
        }
    }
    subwords.push(offset + start..offset + chars.len());
}

fn is_camel_subword_boundary(previous: char, current: char, next: Option<char>) -> bool {
    if !current.is_uppercase() {
        return false;
    }
    previous.is_lowercase()
        || previous.is_numeric()
        || (previous.is_uppercase() && next.is_some_and(char::is_lowercase))
}

fn changed_subword_range(word: &WordSubwordRanges, changed: &Range<usize>) -> Option<Range<usize>> {
    let mut start = None;
    let mut end = 0;
    for subword in &word.subwords {
        if ranges_overlap(subword, changed) {
            start.get_or_insert(subword.start);
            end = subword.end;
        }
    }
    start.map(|start| start..end)
}

fn finalize_modified_line_emphasis_ranges(
    text: &str,
    mut ranges: Vec<PendingDiffEmphasisRange>,
) -> Vec<Range<usize>> {
    ranges.retain(|range| range.start < range.end);
    ranges.sort_by_key(|range| (range.start, range.end));

    let mut merged: Vec<PendingDiffEmphasisRange> = Vec::new();
    for range in ranges {
        let Some(last) = merged.last_mut() else {
            merged.push(range);
            continue;
        };

        if range.start <= last.end {
            last.end = last.end.max(range.end);
            last.source = merge_emphasis_range_sources(last.source, range.source);
        } else if can_merge_replacement_subwords_across_separator(text, last, &range) {
            last.end = range.end;
            last.source = DiffEmphasisRangeSource::ReplacementSubword;
        } else {
            merged.push(range);
        }
    }

    merged
        .into_iter()
        .map(|range| range.start..range.end)
        .collect()
}

fn merge_emphasis_range_sources(
    left: DiffEmphasisRangeSource,
    right: DiffEmphasisRangeSource,
) -> DiffEmphasisRangeSource {
    if left == DiffEmphasisRangeSource::ReplacementSubword
        && right == DiffEmphasisRangeSource::ReplacementSubword
    {
        DiffEmphasisRangeSource::ReplacementSubword
    } else {
        DiffEmphasisRangeSource::Raw
    }
}

fn can_merge_replacement_subwords_across_separator(
    text: &str,
    left: &PendingDiffEmphasisRange,
    right: &PendingDiffEmphasisRange,
) -> bool {
    left.source == DiffEmphasisRangeSource::ReplacementSubword
        && right.source == DiffEmphasisRangeSource::ReplacementSubword
        && left.end < right.start
        && chars_in_range_are_underscores(text, left.end, right.start)
}

fn chars_in_range_are_underscores(text: &str, start: usize, end: usize) -> bool {
    if start >= end {
        return false;
    }
    text.chars()
        .enumerate()
        .skip(start)
        .take(end - start)
        .all(|(_, ch)| ch == '_')
}

fn ranges_overlap(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start < right.end && right.start < left.end
}

fn is_word_char(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn modified_line_edge_emphasis_ranges(
    left: &str,
    right: &str,
    side: DiffSide,
) -> Vec<Range<usize>> {
    let left_len = left.chars().count();
    let right_len = right.chars().count();
    let prefix = common_prefix_char_count(left, right);
    let suffix = common_suffix_char_count(left, right, prefix, left_len, right_len);
    let target_len = match side {
        DiffSide::Left => left_len,
        DiffSide::Right => right_len,
    };
    let start = prefix.min(target_len);
    let end = target_len.saturating_sub(suffix);
    single_emphasis_range(start, end)
}

fn common_prefix_char_count(left: &str, right: &str) -> usize {
    left.chars()
        .zip(right.chars())
        .take_while(|(left, right)| left == right)
        .count()
}

fn common_suffix_char_count(
    left: &str,
    right: &str,
    prefix: usize,
    left_len: usize,
    right_len: usize,
) -> usize {
    let max_suffix = left_len.min(right_len).saturating_sub(prefix);
    left.chars()
        .rev()
        .zip(right.chars().rev())
        .take(max_suffix)
        .take_while(|(left, right)| left == right)
        .count()
}

fn push_emphasis_range(ranges: &mut Vec<Range<usize>>, start: usize, end: usize) {
    if start >= end {
        return;
    }
    if let Some(last) = ranges.last_mut()
        && last.end == start
    {
        last.end = end;
        return;
    }
    ranges.push(start..end);
}

fn single_emphasis_range(start: usize, end: usize) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    push_emphasis_range(&mut ranges, start, end);
    ranges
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

        let mut chunk = String::new();
        let mut chunk_emphasized = None;
        for ch in content.chars() {
            while range_index < ranges.len() && ranges[range_index].end <= char_offset {
                range_index += 1;
            }
            let emphasized = range_index < ranges.len()
                && ranges[range_index].start <= char_offset
                && char_offset < ranges[range_index].end;
            if chunk_emphasized.is_some_and(|current| current != emphasized) {
                push_styled_emphasis_span(
                    &mut result,
                    &mut chunk,
                    span.style,
                    chunk_emphasized.unwrap_or(false),
                    background,
                );
            }
            chunk_emphasized = Some(emphasized);
            chunk.push(match (ch, emphasized) {
                (' ', true) => '·',
                ('\t', true) => '→',
                _ => ch,
            });
            char_offset += 1;
        }
        push_styled_emphasis_span(
            &mut result,
            &mut chunk,
            span.style,
            chunk_emphasized.unwrap_or(false),
            background,
        );
    }
    result
}

fn push_styled_emphasis_span(
    spans: &mut Vec<Span<'static>>,
    text: &mut String,
    style: Style,
    emphasized: bool,
    background: Color,
) {
    if text.is_empty() {
        return;
    }
    let style = if emphasized {
        style.bg(background)
    } else {
        style
    };
    spans.push(Span::styled(std::mem::take(text), style));
}

pub(super) fn diff_row_background(
    kind: DiffRowKind,
    side: DiffSide,
    palette: ThemePalette,
) -> Option<Color> {
    match (kind, side) {
        (DiffRowKind::Unchanged, _) => None,
        (DiffRowKind::Added, DiffSide::Left) | (DiffRowKind::Deleted, DiffSide::Right) => {
            blend_colors(Color::Rgb(128, 128, 128), palette.composer_bg, 12, 100)
        }
        _ => Some(diff_colors(side, palette).0),
    }
}

fn diff_emphasis_background(
    kind: DiffRowKind,
    side: DiffSide,
    palette: ThemePalette,
) -> Option<Color> {
    if kind == DiffRowKind::Modified {
        Some(diff_colors(side, palette).1)
    } else {
        diff_row_background(kind, side, palette)
    }
}

fn diff_colors(side: DiffSide, palette: ThemePalette) -> (Color, Color) {
    use super::config::DiffTint;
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
#[allow(clippy::items_after_test_module)]
mod presentation_tests {
    use super::*;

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

    fn tab(document: GitDiffDocument) -> GitDiffTab {
        GitDiffTab::new(
            GitDiffTarget::Worktree(GitChangeEntry {
                path: "file.rs".to_owned(),
                old_path: None,
                status: GitFileStatus::Unstaged,
            }),
            GitDiffContent::Diff(document.into()),
        )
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
    fn mixed_changes_form_one_hunk_until_an_unchanged_row() {
        let rows = [
            DiffRow {
                left: Some(line(1, "deleted")),
                right: None,
                kind: DiffRowKind::Deleted,
            },
            DiffRow {
                left: None,
                right: Some(line(1, "added")),
                kind: DiffRowKind::Added,
            },
            modified(2),
            unchanged(3),
            modified(4),
        ];
        assert!(diff_hunk_starts(&rows).eq([0, 4]));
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
    fn diff_shifted_replacements_and_trimmed_duplicates() {
        assert_eq!(
            replacement_pairs(&["abcdefghijk123456789"], &["abcdefghijkXXXXXXXXX"]),
            [(0, 0)]
        );
        assert!(replacement_pairs(&["abcdefghijk123456789"], &["abcdefghijXXXXXXXXXX"]).is_empty());
        let old = ["discard", "let alpha = 1;", "let beta = 2;"];
        let new = ["let alpha = 3;", "let beta = 4;", "XXXXX"];
        assert_eq!(replacement_pairs(&old, &new), [(1, 0), (2, 1)]);
        assert_eq!(replacement_pairs(&["a", "a"], &[" a "]), [(0, 0)]);
        assert!(replacement_pairs(&["a", "b"], &["x", "y"]).is_empty());
        let doc = document(align_diff_lines(
            &old.map(String::from),
            &new.map(String::from),
        ));
        assert_eq!(diff_line_totals(&doc), (3, 3));
        assert_eq!(doc.rows.len(), 4);
        let rows = align_diff_lines(&["  x".into(), "x".into()], &["x".into()]);
        assert_eq!(rows[1].kind, DiffRowKind::Unchanged);
    }

    #[test]
    fn diff_large_windows_and_long_edges() {
        let mut old = ["x"; 33];
        let mut new = ["z"; 33];
        old[0] = "alpha";
        new[8] = " alpha";
        assert_eq!(replacement_pairs(&old, &new), [(0, 8)]);
        new.swap(8, 9);
        assert!(replacement_pairs(&old, &new).is_empty());
        let middle = "a".repeat(4200);
        assert_eq!(
            replacement_pairs(&[&format!("x{middle}x")], &[&format!("y{middle}y")]),
            [(0, 0)]
        );
        let long = "雪".repeat(6000);
        assert_eq!(
            replacement_pairs(&[&long], &[&format!("{long}!")]),
            [(0, 0)]
        );
        assert!(
            replacement_pairs(
                &[&long],
                &["a", "b", "c", "d", "e", "f", "g", "h", "i", &long]
            )
            .is_empty()
        );
    }

    #[test]
    fn diff_changed_tabs_preserve_unicode_and_source_offsets() {
        let doc = document(align_diff_lines(&["雪abc".into()], &["\t雪abc ".into()]));
        let spans = highlighted_diff_side_lines(&doc, DiffSide::Right, ThemePalette::dark());
        let source = doc.rows[0].right.as_ref();
        for (ascii, expected) in [(false, "→   雪abc·"), (true, ">   雪abc.")] {
            let mut starts = Vec::new();
            let lines =
                wrap_diff_content(Line::from(spans[0].clone()), source, 6, ascii, &mut starts);
            assert_eq!(
                lines.iter().map(ToString::to_string).collect::<String>(),
                expected
            );
            assert_eq!(starts, [2]);
        }
        assert_eq!(source.unwrap().text, "\t雪abc ");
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

    #[test]
    fn diff_large_block_bounds_even_individually_small_pairs() {
        let middle = "a".repeat(8188);
        let left = format!("x{middle}x");
        let right = format!("y{middle}y");
        assert_eq!(replacement_pairs(&[&left], &[&right]), [(0, 0)]);
        assert!(replacement_pairs(&[left.as_str(); 8], &[right.as_str(); 8]).is_empty());
        let similar = format!("{middle}zz");
        assert_eq!(
            replacement_pairs(&[middle.as_str(); 8], &[similar.as_str(); 8]).len(),
            8
        );
    }

    #[test]
    fn diff_grouped_hunk_starts_before_leading_addition() {
        let doc = document(align_diff_lines(
            &["alpha1", "beta1", "same", "end"].map(String::from),
            &["ZZZ", "alpha2", "beta2", "same", "tail"].map(String::from),
        ));
        assert_eq!(doc.rows[0].kind, DiffRowKind::Added);
        let mut view = tab(doc.clone());
        let presentation = GitDiffPresentation::new(&doc, &view, 70);
        assert_eq!(presentation.display_index_for_source(0), Some(2));
        assert_eq!((view.cursor, view.scroll), (0, 0));
        navigate_git_diff_hunk(&mut view, 1, 70);
        assert_eq!(view.cursor, 6);
        navigate_git_diff_hunk(&mut view, -1, 70);
        assert_eq!((view.cursor, view.scroll), (0, 0));
        assert_eq!(view.cursor_anchor.unwrap().old_line, Some(1));
    }

    #[test]
    fn diff_restore_separated_pair_by_saved_side() {
        let doc = document(align_diff_lines(&["old".into()], &["new".into()]));
        let mut view = tab(doc);
        for width in [70, 140] {
            view.cursor_anchor = Some(GitDiffAnchor {
                old_line: Some(1),
                new_line: Some(1),
                side: GitDiffAnchorSide::New,
            });
            view.viewport_anchor = Some(GitDiffAnchor {
                old_line: Some(1),
                new_line: Some(1),
                side: GitDiffAnchorSide::Old,
            });
            remap_git_diff_anchors(&mut view, width);
            assert_eq!((view.cursor, view.scroll), (1, 0));
        }
    }

    #[test]
    fn diff_grouped_navigation_keeps_new_side_across_resize_and_fold() {
        let mut rows = vec![modified(1), modified(2)];
        rows.extend((3..20).map(unchanged));
        rows.push(modified(20));
        let doc = document(rows);
        let mut view = tab(doc.clone());
        let narrow = GitDiffPresentation::new(&doc, &view, 70);
        assert_eq!(
            narrow.rows[..4]
                .iter()
                .map(GitDiffDisplayRow::source_index)
                .collect::<Vec<_>>(),
            [0, 1, 0, 1]
        );
        assert_eq!(narrow.display_index_for_source(1), Some(1));
        select_git_diff_display_row(&mut view, &narrow, 2, 1);
        let saved = view.cursor_anchor.clone();
        remap_git_diff_anchors(&mut view, 140);
        assert_eq!((view.cursor, view.scroll), (0, 0));
        remap_git_diff_anchors(&mut view, 70);
        assert_eq!((view.cursor, view.scroll), (2, 2));
        assert_eq!(view.cursor_anchor, saved);
        toggle_git_diff_collapse(&mut view, 70);
        assert_eq!(view.cursor_anchor, saved);
        navigate_git_diff_hunk(&mut view, 1, 70);
        assert_eq!(view.cursor_anchor.unwrap().old_line, Some(20));
    }

    #[test]
    fn unified_projection_emits_modified_old_then_new() {
        let document = document(vec![unchanged(1), modified(2)]);
        let mut tab = tab(document.clone());
        tab.layout_mode = GitDiffLayoutMode::Unified;
        tab.collapse_unchanged = false;
        let presentation = GitDiffPresentation::new(&document, &tab, 120);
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
        let mut tab = tab(document.clone());
        let presentation = GitDiffPresentation::new(&document, &tab, 120);
        tab.cursor = presentation
            .rows
            .iter()
            .position(|row| matches!(row, GitDiffDisplayRow::Placeholder { .. }))
            .unwrap();
        reveal_selected_placeholder(&mut tab, FoldRevealDirection::Upper, 120);
        assert_eq!(tab.revealed_ranges, vec![0..20]);

        tab.revealed_ranges.clear();
        let presentation = GitDiffPresentation::new(&document, &tab, 120);
        tab.cursor = presentation
            .rows
            .iter()
            .position(|row| matches!(row, GitDiffDisplayRow::Placeholder { .. }))
            .unwrap();
        reveal_selected_placeholder(&mut tab, FoldRevealDirection::Lower, 120);
        assert_eq!(tab.revealed_ranges, vec![27..47]);

        tab.revealed_ranges.clear();
        let presentation = GitDiffPresentation::new(&document, &tab, 120);
        tab.cursor = presentation
            .rows
            .iter()
            .position(|row| matches!(row, GitDiffDisplayRow::Placeholder { .. }))
            .unwrap();
        reveal_selected_placeholder(&mut tab, FoldRevealDirection::All, 120);
        assert_eq!(tab.revealed_ranges, vec![0..47]);
    }

    #[test]
    fn line_totals_count_modified_pairs_as_add_and_delete() {
        let document = document(vec![
            unchanged(1),
            modified(2),
            DiffRow {
                left: None,
                right: Some(line(3, "added")),
                kind: DiffRowKind::Added,
            },
        ]);
        assert_eq!(diff_line_totals(&document), (2, 1));
    }
}

fn diff_line(index: usize, text: &str) -> DiffLine {
    DiffLine {
        number: index + 1,
        text: text.to_owned(),
    }
}

#[cfg(test)]
impl GitDiffTab {}
