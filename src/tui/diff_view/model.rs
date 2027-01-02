use super::{saved, tracked};
use crate::artifacts::{ArtifactStore, StepTaskMetadata};
use crate::path_containment::{ContainmentRoots, normalize_untrusted_relative_path};
use crate::tui::explorer::FILE_SIZE_LIMIT;
use crate::tui::git_panel::git_command::{
    TUI_GIT_COMMAND_TIMEOUT, run_tui_git_bytes_at, run_tui_git_raw_at,
};
use crate::tui::git_panel::{
    GitChangeEntry, GitCommitFile, GitCommitFileStatus, GitFileStatus, git_path_label,
};
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::preview_layout;
use crate::tui::tabs::FileContent;
use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use similar::{DiffTag, TextDiff};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(test))]
use std::fs;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(in crate::tui) const DIFF_INTRALINE_DIFF_BYTE_LIMIT: usize = 8 * 1024;
pub(in crate::tui) const DIFF_REVEAL_ROWS: usize = 20;
const CHECKPOINT_SNAPSHOT_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::tui) enum GitDiffLayoutMode {
    #[default]
    Auto,
    Split,
    Unified,
}

impl GitDiffLayoutMode {
    pub(in crate::tui) fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Split => "split",
            Self::Unified => "unified",
        }
    }

    pub(in crate::tui) fn from_id(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "split" => Some(Self::Split),
            "unified" => Some(Self::Unified),
            _ => None,
        }
    }

    pub(in crate::tui) fn next(self) -> Self {
        match self {
            Self::Auto => Self::Split,
            Self::Split => Self::Unified,
            Self::Unified => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::tui) enum GitDiffAnchorSide {
    Both,
    Old,
    New,
    Placeholder,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tui) struct GitDiffAnchor {
    #[serde(default)]
    pub(in crate::tui) old_line: Option<usize>,
    #[serde(default)]
    pub(in crate::tui) new_line: Option<usize>,
    pub(in crate::tui) side: GitDiffAnchorSide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum EffectiveGitDiffLayout {
    Split,
    Unified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum GitDiffDisplayRow {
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
    pub(in crate::tui) fn source_index(&self) -> usize {
        match self {
            Self::Source { source_index, .. } => *source_index,
            Self::Placeholder { start, .. } => *start,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum FoldRevealDirection {
    Upper,
    All,
    Lower,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum GitDiffTarget {
    Worktree(GitChangeEntry),
    CommitFile(Box<GitCommitFile>),
    AgentWorktree(Box<AgentWorktreeDiffTarget>),
    Saved(Box<SavedDiff>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct SavedDiff {
    pub(in crate::tui) task: Uuid,
    pub(in crate::tui) step: String,
    pub(in crate::tui) sequence: u32,
    pub(in crate::tui) path: String,
    pub(in crate::tui) live: Option<AgentWorktreeDiffTarget>,
}

pub(in crate::tui) fn uses_saved_checkpoint_diff(step: &StepTaskMetadata) -> bool {
    step.id == "refactor" || step.retry_state.rework.is_some()
}

#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct SnapshotInfo {
    pub(in crate::tui) rename_alias: Option<String>,
    pub(in crate::tui) saved: bool,
}

impl GitDiffTarget {
    pub(in crate::tui) fn approval(&self) -> Option<&AgentWorktreeDiffTarget> {
        match self {
            Self::AgentWorktree(t) => Some(t),
            Self::Saved(t) => t.live.as_ref(),
            _ => None,
        }
    }

    pub(in crate::tui) fn same_execution(&self, other: &Self) -> bool {
        match (self.approval(), other.approval()) {
            (Some(a), Some(b)) => {
                a.task_id == b.task_id
                    && a.step_id == b.step_id
                    && a.execution == b.execution
                    && a.sequence == b.sequence
                    && a.question_step == b.question_step
                    && a.pending_question == b.pending_question
            }
            (None, None) => matches!(
                (self, other),
                (Self::Saved(a), Self::Saved(b))
                    if a.task == b.task && a.step == b.step && a.sequence == b.sequence
            ),
            _ => false,
        }
    }

    pub(in crate::tui) fn path(&self) -> &str {
        match self {
            Self::Worktree(entry) => &entry.path,
            Self::CommitFile(file) => &file.path,
            Self::Saved(t) => &t.path,
            Self::AgentWorktree(target) => &target.path,
        }
    }

    pub(in crate::tui) fn old_path(&self) -> Option<&str> {
        match self {
            Self::Worktree(entry) => entry.old_path.as_deref(),
            Self::CommitFile(file) => file.old_path.as_deref(),
            Self::Saved(_) => None,
            Self::AgentWorktree(target) => target.old_path.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct AgentWorktreeDiffTarget {
    pub(in crate::tui) task_id: Uuid,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) execution: u32,
    pub(in crate::tui) question_step: String,
    pub(in crate::tui) pending_question: String,
    pub(in crate::tui) sequence: Option<u32>,
    pub(in crate::tui) worktree_path: Utf8PathBuf,
    pub(in crate::tui) path: String,
    pub(in crate::tui) old_path: Option<String>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum GitDiffContent {
    Diff(Arc<GitDiffDocument>),
    Picker(Arc<Vec<String>>),
    Unsupported(String),
    Binary,
    TooLarge(u64),
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitDiffDocument {
    pub(in crate::tui) large: bool,
    pub(in crate::tui) clean: bool,
    pub(in crate::tui) newline_note: String,
    pub(in crate::tui) left_title: String,
    pub(in crate::tui) right_title: String,
    pub(in crate::tui) left_path: Option<Utf8PathBuf>,
    pub(in crate::tui) right_path: Option<Utf8PathBuf>,
    pub(in crate::tui) rows: Vec<DiffRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DiffRow {
    pub(in crate::tui) left: Option<DiffLine>,
    pub(in crate::tui) right: Option<DiffLine>,
    pub(in crate::tui) kind: DiffRowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DiffLine {
    pub(in crate::tui) number: usize,
    pub(in crate::tui) text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffRowKind {
    Unchanged,
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffRowTone {
    Unchanged,
    Added,
    Deleted,
    Filler,
}

impl DiffRowTone {
    pub(in crate::tui) fn from_row(kind: DiffRowKind, side: DiffSide) -> Self {
        match (kind, side) {
            (DiffRowKind::Unchanged, _) => Self::Unchanged,
            (DiffRowKind::Added, DiffSide::Left) | (DiffRowKind::Deleted, DiffSide::Right) => {
                Self::Filler
            }
            (DiffRowKind::Added, DiffSide::Right) | (DiffRowKind::Modified, DiffSide::Right) => {
                Self::Added
            }
            (DiffRowKind::Deleted, DiffSide::Left) | (DiffRowKind::Modified, DiffSide::Left) => {
                Self::Deleted
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffEmphasisTone {
    Added,
    Deleted,
}

impl DiffEmphasisTone {
    pub(in crate::tui) fn from_row(kind: DiffRowKind, side: DiffSide) -> Option<Self> {
        if kind != DiffRowKind::Modified {
            return None;
        }
        Some(match side {
            DiffSide::Left => Self::Deleted,
            DiffSide::Right => Self::Added,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffLineMarker {
    Context,
    Added,
    Deleted,
}

impl DiffLineMarker {
    pub(in crate::tui) fn from_row(kind: DiffRowKind, side: DiffSide) -> Self {
        match (kind, side) {
            (DiffRowKind::Added, DiffSide::Right) | (DiffRowKind::Modified, DiffSide::Right) => {
                Self::Added
            }
            (DiffRowKind::Deleted, DiffSide::Left) | (DiffRowKind::Modified, DiffSide::Left) => {
                Self::Deleted
            }
            _ => Self::Context,
        }
    }

    pub(in crate::tui) fn as_char(self) -> char {
        match self {
            Self::Context => ' ',
            Self::Added => '+',
            Self::Deleted => '-',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct DiffInlineSegment {
    pub(in crate::tui) text: String,
    pub(in crate::tui) emphasized: bool,
}

pub(in crate::tui) fn format_emphasized_diff_char(ch: char, emphasized: bool) -> char {
    match (ch, emphasized) {
        (' ', true) => '·',
        ('\t', true) => '→',
        _ => ch,
    }
}

pub(in crate::tui) fn split_diff_inline_segments(
    text: &str,
    ranges: &[Range<usize>],
    char_offset: &mut usize,
    range_index: &mut usize,
) -> Vec<DiffInlineSegment> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut chunk = String::new();
    let mut chunk_emphasized = None;
    for ch in text.chars() {
        while *range_index < ranges.len() && ranges[*range_index].end <= *char_offset {
            *range_index += 1;
        }
        let emphasized = *range_index < ranges.len()
            && ranges[*range_index].start <= *char_offset
            && *char_offset < ranges[*range_index].end;
        if chunk_emphasized.is_some_and(|current| current != emphasized) && !chunk.is_empty() {
            segments.push(DiffInlineSegment {
                text: std::mem::take(&mut chunk),
                emphasized: chunk_emphasized.unwrap_or(false),
            });
        }
        chunk_emphasized = Some(emphasized);
        chunk.push(format_emphasized_diff_char(ch, emphasized));
        *char_offset += 1;
    }
    if !chunk.is_empty() {
        segments.push(DiffInlineSegment {
            text: chunk,
            emphasized: chunk_emphasized.unwrap_or(false),
        });
    }
    segments
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DiffPlaceholderToken {
    pub(in crate::tui) start: usize,
    pub(in crate::tui) end: usize,
    pub(in crate::tui) hidden_lines: usize,
}

impl DiffPlaceholderToken {
    pub(in crate::tui) fn from_range(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            hidden_lines: end.saturating_sub(start),
        }
    }

    pub(in crate::tui) fn label(&self) -> String {
        format!("↑20 all 20↓  {} unchanged lines", self.hidden_lines)
    }

    pub(in crate::tui) fn reveal_range(&self, direction: FoldRevealDirection) -> Range<usize> {
        match direction {
            FoldRevealDirection::Upper => {
                self.start..self.start.saturating_add(DIFF_REVEAL_ROWS).min(self.end)
            }
            FoldRevealDirection::All => self.start..self.end,
            FoldRevealDirection::Lower => {
                self.end.saturating_sub(DIFF_REVEAL_ROWS).max(self.start)..self.end
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DiffSideCellToken<'a> {
    pub(in crate::tui) line_number: Option<usize>,
    pub(in crate::tui) marker: DiffLineMarker,
    pub(in crate::tui) tone: DiffRowTone,
    pub(in crate::tui) text: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct DiffUnifiedRowToken<'a> {
    pub(in crate::tui) old_line: Option<usize>,
    pub(in crate::tui) new_line: Option<usize>,
    pub(in crate::tui) marker: DiffLineMarker,
    pub(in crate::tui) tone: DiffRowTone,
    pub(in crate::tui) side: DiffSide,
    pub(in crate::tui) text: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DiffDisplayRowToken<'a> {
    Split {
        left: DiffSideCellToken<'a>,
        right: DiffSideCellToken<'a>,
    },
    Unified(DiffUnifiedRowToken<'a>),
    Placeholder(DiffPlaceholderToken),
}

pub(in crate::tui) fn diff_display_row_token<'a>(
    document: &'a GitDiffDocument,
    display_row: &GitDiffDisplayRow,
    layout: EffectiveGitDiffLayout,
) -> DiffDisplayRowToken<'a> {
    match display_row {
        GitDiffDisplayRow::Placeholder { start, end } => {
            DiffDisplayRowToken::Placeholder(DiffPlaceholderToken::from_range(*start, *end))
        }
        GitDiffDisplayRow::Source { source_index, side } => {
            let row = &document.rows[*source_index];
            match layout {
                EffectiveGitDiffLayout::Split => DiffDisplayRowToken::Split {
                    left: diff_side_cell_token(row, DiffSide::Left),
                    right: diff_side_cell_token(row, DiffSide::Right),
                },
                EffectiveGitDiffLayout::Unified => {
                    let unified_side = match side {
                        GitDiffAnchorSide::Old => DiffSide::Left,
                        GitDiffAnchorSide::New
                        | GitDiffAnchorSide::Both
                        | GitDiffAnchorSide::Placeholder => DiffSide::Right,
                    };
                    let (old_line, new_line) = match side {
                        GitDiffAnchorSide::Old => (visible_line_number(row.left.as_ref()), None),
                        GitDiffAnchorSide::New => (None, visible_line_number(row.right.as_ref())),
                        GitDiffAnchorSide::Both => (
                            visible_line_number(row.left.as_ref()),
                            visible_line_number(row.right.as_ref()),
                        ),
                        GitDiffAnchorSide::Placeholder => (None, None),
                    };
                    DiffDisplayRowToken::Unified(DiffUnifiedRowToken {
                        old_line,
                        new_line,
                        marker: DiffLineMarker::from_row(row.kind, unified_side),
                        tone: DiffRowTone::from_row(row.kind, unified_side),
                        side: unified_side,
                        text: diff_row_side(row, unified_side)
                            .map_or("", |line| line.text.as_str()),
                    })
                }
            }
        }
    }
}

fn visible_line_number(line: Option<&DiffLine>) -> Option<usize> {
    line.map(|line| line.number).filter(|&n| n != 0)
}

fn diff_side_cell_token(row: &DiffRow, side: DiffSide) -> DiffSideCellToken<'_> {
    let line = diff_row_side(row, side);
    DiffSideCellToken {
        line_number: visible_line_number(line),
        marker: DiffLineMarker::from_row(row.kind, side),
        tone: DiffRowTone::from_row(row.kind, side),
        text: line.map_or("", |line| line.text.as_str()),
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct GitDiffSide {
    pub(in crate::tui) title: String,
    pub(in crate::tui) path: Option<Utf8PathBuf>,
    pub(in crate::tui) source: GitContentSource,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum GitContentSource {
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
pub(in crate::tui) enum GitSideContentError {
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

pub(in crate::tui) fn git_diff_fallback_message(content: &GitDiffContent) -> String {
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

#[cfg(test)]
pub(in crate::tui) fn load_git_diff_content(
    base: &Utf8Path,
    entry: &GitChangeEntry,
) -> GitDiffContent {
    load_git_diff_target_content(base, &GitDiffTarget::Worktree(entry.clone()))
}

#[cfg(test)]
pub(in crate::tui) fn load_git_diff_target_content(
    base: &Utf8Path,
    target: &GitDiffTarget,
) -> GitDiffContent {
    let checkpoint_cache = Mutex::new(CheckpointSnapshotCache::default());
    load_diff(
        base,
        target,
        &mut SnapshotInfo::default(),
        &checkpoint_cache,
    )
}

pub(in crate::tui) fn load_diff(
    base: &Utf8Path,
    target: &GitDiffTarget,
    info: &mut SnapshotInfo,
    checkpoint_cache: &Mutex<CheckpointSnapshotCache>,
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

pub(in crate::tui) fn filtered_files<'a>(
    files: &'a [String],
    filter: &str,
) -> impl Iterator<Item = &'a String> {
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
struct CheckpointSnapshot {
    verification: Result<(), String>,
    changes: Result<BTreeMap<String, WorktreeChange>, String>,
}

pub(in crate::tui) type CheckpointSnapshotKey =
    (Utf8PathBuf, Uuid, String, u32, Option<u32>, String);

#[derive(Default)]
pub(in crate::tui) struct CheckpointSnapshotCache {
    generation: u64,
    entries: BTreeMap<CheckpointSnapshotKey, (Instant, Arc<CheckpointSnapshot>)>,
}

impl CheckpointSnapshotCache {
    pub(in crate::tui) fn invalidate(&mut self, keys: &BTreeSet<CheckpointSnapshotKey>) {
        self.generation = self.generation.wrapping_add(1);
        for key in keys {
            self.entries.remove(key);
        }
    }
}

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

pub(in crate::tui) fn target_checkpoint_key(
    target: &GitDiffTarget,
) -> Option<CheckpointSnapshotKey> {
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
    cache: &Mutex<CheckpointSnapshotCache>,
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
                .insert(key, (Instant::now(), Arc::clone(&snapshot)));
        }
    }
    snapshot
}

pub(in crate::tui) fn load_agent_worktree_git_diff_content(
    base: &Utf8Path,
    target: &AgentWorktreeDiffTarget,
    info: &mut SnapshotInfo,
    checkpoint_cache: &Mutex<CheckpointSnapshotCache>,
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

pub(in crate::tui) fn document_from_lines(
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

pub(in crate::tui) fn dedupe_changed_file_paths(paths: &[String]) -> Vec<String> {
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
fn agent_worktree_changes(worktree: &Utf8Path) -> Result<BTreeMap<String, WorktreeChange>> {
    let bytes = run_tui_git_bytes_at(worktree, ["diff", "--raw", "-z", "HEAD", "--"])?;
    let raw = String::from_utf8_lossy(&bytes);
    let mut fields = raw.split_terminator('\0');
    let mut changes = BTreeMap::new();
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

pub(in crate::tui) fn align_diff_lines(left: &[String], right: &[String]) -> Vec<DiffRow> {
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

fn diff_line(index: usize, text: &str) -> DiffLine {
    DiffLine {
        number: index + 1,
        text: text.to_owned(),
    }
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

pub(in crate::tui) fn diff_line_totals(document: &GitDiffDocument) -> (usize, usize) {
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

pub(in crate::tui) fn diff_hunk_starts(rows: &[DiffRow]) -> impl Iterator<Item = usize> {
    rows.iter().enumerate().filter_map(|(index, row)| {
        (row.kind != DiffRowKind::Unchanged
            && (index == 0 || rows[index - 1].kind == DiffRowKind::Unchanged))
            .then_some(index)
    })
}

pub(in crate::tui) fn compact_git_diff_tab_titles(targets: &[GitDiffTarget]) -> Vec<String> {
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
                let unique = labels.iter().collect::<BTreeSet<_>>().len() == labels.len();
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

pub(in crate::tui) fn git_diff_sides(entry: &GitChangeEntry) -> (GitDiffSide, GitDiffSide) {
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

pub(in crate::tui) fn load_git_diff_side(
    base: &Utf8Path,
    side: &mut GitDiffSide,
) -> Result<FileContent> {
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

pub(in crate::tui) fn diff_bytes(bytes: Vec<u8>) -> FileContent {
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
        TUI_GIT_COMMAND_TIMEOUT,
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

pub(in crate::tui) fn normalized_git_object_path(path: &str) -> Result<String> {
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

pub(in crate::tui) fn git_side_lines(
    content: FileContent,
) -> std::result::Result<Vec<String>, GitSideContentError> {
    match content {
        FileContent::Text(lines) => Ok(lines),
        FileContent::Large(lines) => Ok(Arc::unwrap_or_clone(lines)),
        FileContent::Binary => Err(GitSideContentError::Binary),
        FileContent::TooLarge(size) => Err(GitSideContentError::TooLarge(size)),
        FileContent::Unreadable(error) => Err(GitSideContentError::Unreadable(error)),
    }
}

pub(in crate::tui) fn diff_row_side(row: &DiffRow, side: DiffSide) -> Option<&DiffLine> {
    match side {
        DiffSide::Left => row.left.as_ref(),
        DiffSide::Right => row.right.as_ref(),
    }
}

pub(in crate::tui) fn diff_line_number_width(document: &GitDiffDocument, side: DiffSide) -> usize {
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

pub(in crate::tui) fn diff_emphasis_ranges(row: &DiffRow, side: DiffSide) -> Vec<Range<usize>> {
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

#[cfg(test)]
mod tests {
    use super::{
        DiffDisplayRowToken, DiffEmphasisTone, DiffInlineSegment, DiffLine, DiffLineMarker,
        DiffPlaceholderToken, DiffRow, DiffRowKind, DiffRowTone, DiffSide, DiffSideCellToken,
        DiffUnifiedRowToken, EffectiveGitDiffLayout, FoldRevealDirection, GitDiffAnchor,
        GitDiffAnchorSide, GitDiffDisplayRow, GitDiffDocument, align_diff_lines,
        diff_display_row_token, diff_hunk_starts, diff_line_totals, replacement_pairs,
        split_diff_inline_segments,
    };
    use camino::Utf8PathBuf;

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

    #[test]
    fn git_diff_anchor_serde_schema_round_trips_defaults_and_rejects_unknown_fields() {
        for (side, wire) in [
            (GitDiffAnchorSide::Both, "both"),
            (GitDiffAnchorSide::Old, "old"),
            (GitDiffAnchorSide::New, "new"),
            (GitDiffAnchorSide::Placeholder, "placeholder"),
        ] {
            let anchor = GitDiffAnchor {
                old_line: Some(12),
                new_line: Some(15),
                side,
            };
            let json = serde_json::to_string(&anchor).expect("serialize anchor");
            assert!(json.contains(&format!("\"side\":\"{wire}\"")));
            let round_tripped: GitDiffAnchor =
                serde_json::from_str(&json).expect("deserialize anchor");
            assert_eq!(round_tripped, anchor);
        }

        let defaulted: GitDiffAnchor =
            serde_json::from_str(r#"{"side":"placeholder"}"#).expect("default optional lines");
        assert_eq!(
            defaulted,
            GitDiffAnchor {
                old_line: None,
                new_line: None,
                side: GitDiffAnchorSide::Placeholder,
            }
        );

        assert!(
            serde_json::from_str::<GitDiffAnchor>(r#"{"side":"old","extra":1}"#).is_err(),
            "unknown fields must be rejected"
        );
    }

    #[test]
    fn semantic_row_tokens_placeholder_and_inline_segments_match_contract() {
        assert_eq!(
            DiffRowTone::from_row(DiffRowKind::Added, DiffSide::Left),
            DiffRowTone::Filler
        );
        assert_eq!(
            DiffRowTone::from_row(DiffRowKind::Deleted, DiffSide::Right),
            DiffRowTone::Filler
        );
        assert_eq!(
            DiffRowTone::from_row(DiffRowKind::Modified, DiffSide::Left),
            DiffRowTone::Deleted
        );
        assert_eq!(
            DiffRowTone::from_row(DiffRowKind::Modified, DiffSide::Right),
            DiffRowTone::Added
        );
        assert_eq!(
            DiffEmphasisTone::from_row(DiffRowKind::Modified, DiffSide::Left),
            Some(DiffEmphasisTone::Deleted)
        );
        assert_eq!(
            DiffEmphasisTone::from_row(DiffRowKind::Modified, DiffSide::Right),
            Some(DiffEmphasisTone::Added)
        );
        assert_eq!(
            DiffEmphasisTone::from_row(DiffRowKind::Added, DiffSide::Right),
            None
        );
        assert_eq!(
            DiffLineMarker::from_row(DiffRowKind::Unchanged, DiffSide::Left).as_char(),
            ' '
        );
        assert_eq!(
            DiffLineMarker::from_row(DiffRowKind::Added, DiffSide::Right).as_char(),
            '+'
        );
        assert_eq!(
            DiffLineMarker::from_row(DiffRowKind::Deleted, DiffSide::Left).as_char(),
            '-'
        );

        let placeholder = DiffPlaceholderToken::from_range(5, 50);
        assert_eq!(placeholder.label(), "↑20 all 20↓  45 unchanged lines");
        assert_eq!(placeholder.reveal_range(FoldRevealDirection::Upper), 5..25);
        assert_eq!(placeholder.reveal_range(FoldRevealDirection::Lower), 30..50);
        assert_eq!(placeholder.reveal_range(FoldRevealDirection::All), 5..50);

        let doc = document(vec![
            modified(2),
            DiffRow {
                left: None,
                right: Some(line(3, "added")),
                kind: DiffRowKind::Added,
            },
        ]);
        assert_eq!(
            diff_display_row_token(
                &doc,
                &GitDiffDisplayRow::Source {
                    source_index: 1,
                    side: GitDiffAnchorSide::Both,
                },
                EffectiveGitDiffLayout::Split,
            ),
            DiffDisplayRowToken::Split {
                left: DiffSideCellToken {
                    line_number: None,
                    marker: DiffLineMarker::Context,
                    tone: DiffRowTone::Filler,
                    text: "",
                },
                right: DiffSideCellToken {
                    line_number: Some(3),
                    marker: DiffLineMarker::Added,
                    tone: DiffRowTone::Added,
                    text: "added",
                },
            }
        );
        assert_eq!(
            diff_display_row_token(
                &doc,
                &GitDiffDisplayRow::Source {
                    source_index: 0,
                    side: GitDiffAnchorSide::Old,
                },
                EffectiveGitDiffLayout::Unified,
            ),
            DiffDisplayRowToken::Unified(DiffUnifiedRowToken {
                old_line: Some(2),
                new_line: None,
                marker: DiffLineMarker::Deleted,
                tone: DiffRowTone::Deleted,
                side: DiffSide::Left,
                text: "old",
            })
        );
        assert_eq!(
            diff_display_row_token(
                &doc,
                &GitDiffDisplayRow::Placeholder { start: 5, end: 50 },
                EffectiveGitDiffLayout::Split,
            ),
            DiffDisplayRowToken::Placeholder(placeholder)
        );

        let mut char_offset = 0;
        let mut range_index = 0;
        let segments = split_diff_inline_segments(
            "\tfoo bar ",
            &[0..1, 4..5, 8..9],
            &mut char_offset,
            &mut range_index,
        );
        assert_eq!(char_offset, 9);
        assert_eq!(
            segments,
            vec![
                DiffInlineSegment {
                    text: "→".to_owned(),
                    emphasized: true,
                },
                DiffInlineSegment {
                    text: "foo".to_owned(),
                    emphasized: false,
                },
                DiffInlineSegment {
                    text: "·".to_owned(),
                    emphasized: true,
                },
                DiffInlineSegment {
                    text: "bar".to_owned(),
                    emphasized: false,
                },
                DiffInlineSegment {
                    text: "·".to_owned(),
                    emphasized: true,
                },
            ]
        );

        let gap_doc = document(vec![DiffRow {
            left: Some(line(0, "⋯ omitted lines ⋯")),
            right: Some(line(0, "⋯ omitted lines ⋯")),
            kind: DiffRowKind::Unchanged,
        }]);
        assert_eq!(
            diff_display_row_token(
                &gap_doc,
                &GitDiffDisplayRow::Source {
                    source_index: 0,
                    side: GitDiffAnchorSide::Both,
                },
                EffectiveGitDiffLayout::Split,
            ),
            DiffDisplayRowToken::Split {
                left: DiffSideCellToken {
                    line_number: None,
                    marker: DiffLineMarker::Context,
                    tone: DiffRowTone::Unchanged,
                    text: "⋯ omitted lines ⋯",
                },
                right: DiffSideCellToken {
                    line_number: None,
                    marker: DiffLineMarker::Context,
                    tone: DiffRowTone::Unchanged,
                    text: "⋯ omitted lines ⋯",
                },
            }
        );
        assert_eq!(
            diff_display_row_token(
                &gap_doc,
                &GitDiffDisplayRow::Source {
                    source_index: 0,
                    side: GitDiffAnchorSide::Both,
                },
                EffectiveGitDiffLayout::Unified,
            ),
            DiffDisplayRowToken::Unified(DiffUnifiedRowToken {
                old_line: None,
                new_line: None,
                marker: DiffLineMarker::Context,
                tone: DiffRowTone::Unchanged,
                side: DiffSide::Right,
                text: "⋯ omitted lines ⋯",
            })
        );

        let mut offset = 0;
        let mut range_idx = 0;
        let ranges = [1..3, 4..5];
        let first = split_diff_inline_segments("雪a", &ranges, &mut offset, &mut range_idx);
        let second = split_diff_inline_segments("b c", &ranges, &mut offset, &mut range_idx);
        assert_eq!(offset, 5);
        assert_eq!(
            first,
            vec![
                DiffInlineSegment {
                    text: "雪".to_owned(),
                    emphasized: false,
                },
                DiffInlineSegment {
                    text: "a".to_owned(),
                    emphasized: true,
                },
            ]
        );
        assert_eq!(
            second,
            vec![
                DiffInlineSegment {
                    text: "b".to_owned(),
                    emphasized: true,
                },
                DiffInlineSegment {
                    text: " ".to_owned(),
                    emphasized: false,
                },
                DiffInlineSegment {
                    text: "c".to_owned(),
                    emphasized: true,
                },
            ]
        );
    }
}
