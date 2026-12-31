use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct GitStatusSnapshot {
    pub(in crate::tui) branch: Option<String>,
    pub(in crate::tui) upstream: Option<String>,
    /// HEAD object id from `# branch.oid` (`(initial)` before first commit).
    pub(in crate::tui) head_oid: Option<String>,
    pub(in crate::tui) ahead: usize,
    pub(in crate::tui) behind: usize,
    /// Stash count reported by the status command itself (`--show-stash`).
    /// `None` when the snapshot came from the legacy v1 parser in tests.
    pub(in crate::tui) stash_count: Option<usize>,
    pub(in crate::tui) groups: GitStatusGroups,
    pub(in crate::tui) stashes: Vec<GitStashEntry>,
    pub(in crate::tui) error: Option<String>,
}

impl GitStatusSnapshot {
    pub(in crate::tui) fn unavailable(error: String) -> Self {
        Self {
            branch: None,
            upstream: None,
            head_oid: None,
            ahead: 0,
            behind: 0,
            stash_count: None,
            groups: GitStatusGroups::default(),
            stashes: Vec::new(),
            error: Some(error),
        }
    }

    pub(in crate::tui) fn is_clean(&self) -> bool {
        self.error.is_none() && self.groups.changed_count() == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct GitStatusGroups {
    pub(in crate::tui) staged: Vec<GitChangeEntry>,
    pub(in crate::tui) unstaged: Vec<GitChangeEntry>,
    pub(in crate::tui) untracked: Vec<GitChangeEntry>,
    // Keep porcelain XY separate from the persisted diff target and its baseline.
    pub(super) changes: BTreeMap<String, [char; 2]>,
    pub(super) parent_depths: BTreeMap<String, usize>,
    pub(in crate::tui) conflicts: Vec<GitChangeEntry>,
}

impl GitStatusGroups {
    pub(in crate::tui) fn changed_count(&self) -> usize {
        self.changes.len()
    }

    pub(super) fn change(&self, entry: &GitChangeEntry) -> (char, bool) {
        let [index, worktree] = self.changes[&entry.path];
        let marker = match entry.status {
            GitFileStatus::Conflict => return ('!', false),
            GitFileStatus::Untracked => return ('?', false),
            GitFileStatus::Staged => index,
            _ => worktree,
        };
        (
            marker,
            is_changed_status(index) && is_changed_status(worktree),
        )
    }

    pub(super) fn group_for_path(&self, path: &str) -> Option<GitFileStatus> {
        self.groups()
            .into_iter()
            .find_map(|(status, entries)| entries.iter().any(|e| e.path == path).then_some(status))
    }

    pub(in crate::tui) fn groups(&self) -> [(GitFileStatus, &[GitChangeEntry]); 4] {
        use GitFileStatus::*;
        [
            (Conflict, &self.conflicts),
            (Staged, &self.staged),
            (Unstaged, &self.unstaged),
            (Untracked, &self.untracked),
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) enum GitFileStatus {
    Staged,
    Unstaged,
    Untracked,
    Renamed,
    Deleted,
    Conflict,
}

impl GitFileStatus {
    fn info(self) -> &'static GitFileStatusInfo {
        GIT_FILE_STATUS_INFOS
            .iter()
            .find(|info| info.status == self)
            .expect("all git file statuses have metadata")
    }

    pub(in crate::tui) fn group_title(self) -> &'static str {
        self.info().group_title
    }

    pub(in crate::tui) fn diff_label(self) -> &'static str {
        self.info().diff_label
    }

    pub(in crate::tui) fn style(self, palette: ThemePalette) -> Style {
        let info = self.info();
        let style = Style::default().fg(info.color.resolve(palette));
        if info.bold {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct GitFileStatusInfo {
    status: GitFileStatus,
    group_title: &'static str,
    diff_label: &'static str,
    color: GitStatusColor,
    bold: bool,
}

const GIT_FILE_STATUS_INFOS: &[GitFileStatusInfo] = &[
    GitFileStatusInfo {
        status: GitFileStatus::Staged,
        group_title: "Staged",
        diff_label: "staged",
        color: GitStatusColor::Success,
        bold: false,
    },
    GitFileStatusInfo {
        status: GitFileStatus::Unstaged,
        group_title: "Unstaged",
        diff_label: "unstaged",
        color: GitStatusColor::Warning,
        bold: false,
    },
    GitFileStatusInfo {
        status: GitFileStatus::Untracked,
        group_title: "Untracked",
        diff_label: "untracked",
        color: GitStatusColor::Accent,
        bold: false,
    },
    GitFileStatusInfo {
        status: GitFileStatus::Renamed,
        group_title: "Renamed",
        diff_label: "renamed",
        color: GitStatusColor::Renamed,
        bold: false,
    },
    GitFileStatusInfo {
        status: GitFileStatus::Deleted,
        group_title: "Deleted",
        diff_label: "deleted",
        color: GitStatusColor::Error,
        bold: false,
    },
    GitFileStatusInfo {
        status: GitFileStatus::Conflict,
        group_title: "Conflicts",
        diff_label: "conflict",
        color: GitStatusColor::Error,
        bold: true,
    },
];

#[derive(Debug, Clone, Copy)]
enum GitStatusColor {
    Success,
    Warning,
    Accent,
    Renamed,
    Error,
}

impl GitStatusColor {
    fn resolve(self, palette: ThemePalette) -> Color {
        match self {
            Self::Success => palette.success,
            Self::Warning => palette.warning,
            Self::Accent => palette.accent,
            Self::Renamed => palette.renamed,
            Self::Error => palette.error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitChangeEntry {
    pub(in crate::tui) path: String,
    pub(in crate::tui) old_path: Option<String>,
    pub(in crate::tui) status: GitFileStatus,
}

impl GitChangeEntry {
    pub(in crate::tui) fn new(status: GitFileStatus, path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            old_path: None,
            status,
        }
    }

    pub(in crate::tui) fn renamed(
        status: GitFileStatus,
        path: impl Into<String>,
        old_path: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            old_path: Some(old_path.into()),
            status,
        }
    }

    pub(in crate::tui) fn display_path(&self) -> String {
        self.old_path.as_ref().map_or_else(
            || git_path_label(&self.path),
            |old_path| {
                format!(
                    "{} -> {}",
                    git_path_label(old_path),
                    git_path_label(&self.path)
                )
            },
        )
    }

    pub(in crate::tui) fn pathspecs(&self) -> Vec<String> {
        let mut paths = vec![self.path.clone()];
        if let Some(old_path) = &self.old_path {
            paths.push(old_path.clone());
        }
        paths
    }
}

pub(in crate::tui) fn git_path_label(path: &str) -> String {
    use std::fmt::Write as _;

    let mut label = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '\t' => label.push_str("\\t"),
            '\n' => label.push_str("\\n"),
            '\r' => label.push_str("\\r"),
            ch if ch.is_control() && (ch as u32) <= 0xff => {
                let _ = write!(label, "\\x{:02x}", ch as u32);
            }
            ch if ch.is_control() => {
                let _ = write!(label, "\\u{{{:x}}}", ch as u32);
            }
            ch => label.push(ch),
        }
    }
    label
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitStashEntry {
    pub(in crate::tui) oid: String,
    pub(in crate::tui) reference: String,
    pub(in crate::tui) index: usize,
    pub(in crate::tui) subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitPanelFocus {
    Status,
    History,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct GitHistorySnapshot {
    pub(in crate::tui) commits: Vec<GitHistoryCommit>,
    pub(in crate::tui) error: Option<String>,
}

impl GitHistorySnapshot {
    pub(in crate::tui) fn unavailable(error: String) -> Self {
        Self {
            commits: Vec::new(),
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitHistoryCommit {
    pub(in crate::tui) sha: String,
    pub(in crate::tui) short_sha: String,
    pub(in crate::tui) subject: String,
    pub(in crate::tui) refs: Vec<GitHistoryRef>,
    pub(in crate::tui) status: GitHistoryCommitStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitHistoryCommitStatus {
    Unmarked,
    LocalOnly,
    UpstreamOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitHistoryRef {
    pub(in crate::tui) name: String,
    pub(in crate::tui) kind: GitHistoryRefKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitHistoryRefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitCommitFile {
    pub(in crate::tui) commit: String,
    pub(in crate::tui) short_commit: String,
    pub(in crate::tui) parent: Option<String>,
    pub(in crate::tui) parent_short: Option<String>,
    pub(in crate::tui) path: String,
    pub(in crate::tui) old_path: Option<String>,
    pub(in crate::tui) status: GitCommitFileStatus,
}

#[cfg(test)]
impl GitCommitFile {
    pub(in crate::tui) fn display_path(&self) -> String {
        self.old_path.as_ref().map_or_else(
            || git_path_label(&self.path),
            |old_path| {
                format!(
                    "{} -> {}",
                    git_path_label(old_path),
                    git_path_label(&self.path)
                )
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitCommitFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl GitCommitFileStatus {
    pub(in crate::tui) fn style(self, palette: ThemePalette) -> Style {
        let color = match self {
            Self::Added => palette.success,
            Self::Modified => palette.warning,
            Self::Deleted => palette.error,
            Self::Renamed => palette.renamed,
        };
        Style::default().fg(color)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GitPanelAction {
    More,
    CommitMenu,
    Retry,
    Diff,
    Fold,
    CommitPath,
    StageToggle,
    Revert,
    DeleteUntracked,
    Stash,
    ApplyStash,
    DropStash,
    GenerateCommit,
    AmendNoEdit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum GitPanelRowKind {
    ChangedGroupHeader {
        status: GitFileStatus,
        entries: Vec<GitChangeEntry>,
    },
    ChangedFile(GitChangeEntry),
    StashesHeader,
    Stash(GitStashEntry),
    Message(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitPanelRow {
    pub(in crate::tui) kind: GitPanelRowKind,
}

const NO_GIT_PANEL_ACTIONS: &[GitPanelAction] = &[];
const CHANGED_GROUP_ACTIONS: &[GitPanelAction] = &[
    GitPanelAction::StageToggle,
    GitPanelAction::Revert,
    GitPanelAction::Stash,
];
const CHANGED_FILE_ACTIONS: &[GitPanelAction] =
    &[GitPanelAction::StageToggle, GitPanelAction::Revert];
const UNTRACKED_GROUP_ACTIONS: &[GitPanelAction] = &[
    GitPanelAction::StageToggle,
    GitPanelAction::DeleteUntracked,
    GitPanelAction::Stash,
];
const UNTRACKED_FILE_ACTIONS: &[GitPanelAction] =
    &[GitPanelAction::StageToggle, GitPanelAction::DeleteUntracked];
const STASH_ACTIONS: &[GitPanelAction] = &[GitPanelAction::ApplyStash, GitPanelAction::DropStash];

impl GitPanelRow {
    pub(in crate::tui) fn plain(text: impl Into<String>) -> Self {
        Self {
            kind: GitPanelRowKind::Message(text.into()),
        }
    }

    fn header(status: GitFileStatus, entries: &[GitChangeEntry]) -> Self {
        Self {
            kind: GitPanelRowKind::ChangedGroupHeader {
                status,
                entries: entries.to_vec(),
            },
        }
    }

    fn change(entry: GitChangeEntry) -> Self {
        Self {
            kind: GitPanelRowKind::ChangedFile(entry),
        }
    }

    fn stashes_header() -> Self {
        Self {
            kind: GitPanelRowKind::StashesHeader,
        }
    }

    fn stash(entry: GitStashEntry) -> Self {
        Self {
            kind: GitPanelRowKind::Stash(entry),
        }
    }

    pub(in crate::tui) fn text(&self) -> String {
        match &self.kind {
            GitPanelRowKind::ChangedGroupHeader { status, .. } => status.group_title().to_owned(),
            GitPanelRowKind::ChangedFile(entry) => format!("  {}", entry.display_path()),
            GitPanelRowKind::StashesHeader => "Stashes".to_owned(),
            GitPanelRowKind::Stash(stash) => format!("  {} {}", stash.reference, stash.subject),
            GitPanelRowKind::Message(text) => text.clone(),
        }
    }

    pub(in crate::tui) fn status(&self) -> Option<GitFileStatus> {
        match &self.kind {
            GitPanelRowKind::ChangedGroupHeader { status, .. } => Some(*status),
            GitPanelRowKind::ChangedFile(entry) => Some(entry.status),
            _ => None,
        }
    }

    pub(in crate::tui) fn entry(&self) -> Option<&GitChangeEntry> {
        match &self.kind {
            GitPanelRowKind::ChangedFile(entry) => Some(entry),
            _ => None,
        }
    }

    pub(in crate::tui) fn actions(&self) -> &'static [GitPanelAction] {
        match &self.kind {
            GitPanelRowKind::ChangedGroupHeader { status, .. }
            | GitPanelRowKind::ChangedFile(GitChangeEntry { status, .. })
                if *status != GitFileStatus::Conflict =>
            {
                match (&self.kind, status) {
                    (GitPanelRowKind::ChangedGroupHeader { .. }, GitFileStatus::Untracked) => {
                        UNTRACKED_GROUP_ACTIONS
                    }
                    (GitPanelRowKind::ChangedFile(_), GitFileStatus::Untracked) => {
                        UNTRACKED_FILE_ACTIONS
                    }
                    (GitPanelRowKind::ChangedGroupHeader { .. }, _) => CHANGED_GROUP_ACTIONS,
                    (GitPanelRowKind::ChangedFile(_), _) => CHANGED_FILE_ACTIONS,
                    _ => NO_GIT_PANEL_ACTIONS,
                }
            }
            GitPanelRowKind::Stash(_) => STASH_ACTIONS,
            _ => NO_GIT_PANEL_ACTIONS,
        }
    }

    pub(super) fn entries(&self) -> &[GitChangeEntry] {
        match &self.kind {
            GitPanelRowKind::ChangedGroupHeader { entries, .. } => entries,
            GitPanelRowKind::ChangedFile(entry) => std::slice::from_ref(entry),
            _ => &[],
        }
    }

    pub(in crate::tui) fn contains_untracked(&self) -> bool {
        self.status() == Some(GitFileStatus::Untracked)
    }

    pub(in crate::tui) fn stash_entry(&self) -> Option<&GitStashEntry> {
        match &self.kind {
            GitPanelRowKind::Stash(stash) => Some(stash),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn is_changed_group_header(&self, status: GitFileStatus) -> bool {
        matches!(
            &self.kind,
            GitPanelRowKind::ChangedGroupHeader {
                status: row_status,
                ..
            } if *row_status == status
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum GeneratedCommitScope {
    Staged,
    AllChanges,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GeneratedGitCommitPrefill {
    pub(in crate::tui) warnings: Vec<String>,
    pub(in crate::tui) scope: GeneratedCommitScope,
    pub(in crate::tui) message: crate::queue::QueueCommitMessage,
    pub(in crate::tui) command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum GitGroup {
    Files(GitFileStatus),
    Stashes,
}

#[derive(Debug, Default)]
pub(in crate::tui) struct GitStatusView {
    saved_line: Option<usize>,
    rows: Arc<[GitPanelRow]>,
    pub(in crate::tui) loaded: bool,
    pub(in crate::tui) stale: bool,
    pub(super) collapsed: BTreeSet<GitGroup>,
    pub(super) scroll: usize,
    pub(in crate::tui) menu: Option<GitMenu>,
}

impl GitPanelRow {
    pub(super) fn header_group(&self) -> Option<GitGroup> {
        match self.kind {
            GitPanelRowKind::ChangedGroupHeader { status, .. } => Some(GitGroup::Files(status)),
            GitPanelRowKind::StashesHeader => Some(GitGroup::Stashes),
            _ => None,
        }
    }

    fn same_item(&self, other: &Self) -> bool {
        match (&self.kind, &other.kind) {
            (GitPanelRowKind::ChangedFile(a), GitPanelRowKind::ChangedFile(b)) => {
                a.status == b.status && a.path == b.path
            }
            (GitPanelRowKind::Stash(a), GitPanelRowKind::Stash(b)) => a.oid == b.oid,
            _ => self.header_group().is_some() && self.header_group() == other.header_group(),
        }
    }
}

impl GitStatusView {
    pub(in crate::tui) fn new(saved_line: Option<usize>) -> Self {
        Self {
            saved_line,
            rows: Arc::from([GitPanelRow::plain("Loading Git status…")]),
            ..Self::default()
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn git_rows(&self) -> Arc<[GitPanelRow]> {
        self.git_view.rows.clone()
    }

    pub(in crate::tui) fn rebuild_git_rows(&mut self) {
        self.git_view.rows = visible_rows(&self.git_status, &self.git_view.collapsed).into();
        self.layout.git_row_hits.clear();
        self.layout.git_action_hits.clear();
    }

    pub(in crate::tui) fn saved_git_line(&self) -> Option<usize> {
        if !self.git_view.loaded {
            return self.git_view.saved_line;
        }
        // Folds are session-only. Persist the equivalent index in the expanded list.
        let row = self.git_view.rows.get(self.git_selected_line)?;
        if matches!(row.kind, GitPanelRowKind::Message(_)) {
            return None;
        }
        let hidden = self.git_view.rows[..self.git_selected_line]
            .iter()
            .map(|row| match &row.kind {
                GitPanelRowKind::ChangedGroupHeader { status, entries }
                    if self.git_view.collapsed.contains(&GitGroup::Files(*status)) =>
                {
                    entries.len()
                }
                _ => 0,
            })
            .sum::<usize>();
        Some(self.git_selected_line + hidden)
    }

    pub(in crate::tui) fn publish_git_status(&mut self, status: GitStatusSnapshot) {
        if self.git_view.loaded && !self.git_view.stale && self.git_status == status {
            return;
        }
        let previous = self
            .selected_git_status_row()
            .filter(|_| self.git_view.loaded);
        self.git_view.menu = None;
        self.git_status = status;
        self.explorer_git_status_index.rebuild(&self.git_status);
        self.git_view.stale = false;
        self.git_view.loaded = true;
        self.rebuild_git_rows();
        let rows = self.git_rows();
        let saved = match previous {
            Some(row) => rows.iter().position(|r| r.same_item(&row)),
            None => self
                .git_view
                .saved_line
                .take()
                .filter(|&line| line < rows.len()),
        };
        self.git_selected_line = saved
            .or_else(|| rows.iter().position(|r| r.entry().is_some()))
            .or_else(|| rows.iter().position(|r| r.header_group().is_some()))
            .unwrap_or(0);
    }

    pub(in crate::tui) fn fail_git_status(&mut self, error: String) {
        if self.git_view.stale || self.git_status.error.as_ref() == Some(&error) {
            return;
        }
        self.git_view.menu = None;
        self.layout.git_action_hits.clear();
        if self.git_view.loaded {
            self.git_view.stale = true;
        } else {
            self.git_status = GitStatusSnapshot::unavailable(error);
            self.explorer_git_status_index.rebuild(&self.git_status);
            self.rebuild_git_rows();
        }
    }

    pub(in crate::tui) fn git_mutations_allowed(&self) -> bool {
        !self.tree.open && self.git_view.loaded && !self.git_view.stale && !self.git_status_dirty
    }
}

pub(in crate::tui) fn git_panel_rows(snapshot: &GitStatusSnapshot) -> Vec<GitPanelRow> {
    visible_rows(snapshot, &BTreeSet::new())
}

fn visible_rows(snapshot: &GitStatusSnapshot, collapsed: &BTreeSet<GitGroup>) -> Vec<GitPanelRow> {
    let mut rows = Vec::new();
    if let Some(error) = &snapshot.error {
        rows.push(GitPanelRow::plain("Git unavailable"));
        rows.push(GitPanelRow::plain(git_path_label(error)));
        return rows;
    }
    if snapshot.is_clean() {
        rows.push(GitPanelRow::plain("Working tree clean"));
    }
    for (status, entries) in snapshot.groups.groups() {
        if !entries.is_empty() {
            rows.push(GitPanelRow::header(status, entries));
            if !collapsed.contains(&GitGroup::Files(status)) {
                rows.extend(entries.iter().cloned().map(GitPanelRow::change));
            }
        }
    }
    if !snapshot.stashes.is_empty() {
        rows.push(GitPanelRow::stashes_header());
        if !collapsed.contains(&GitGroup::Stashes) {
            rows.extend(snapshot.stashes.iter().cloned().map(GitPanelRow::stash));
        }
    }
    rows
}

pub(in crate::tui) fn dedupe_paths(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !path.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Debug)]
pub(in crate::tui) struct CommitGeneration {
    pub(in crate::tui) id: Uuid,
    pub(in crate::tui) token: CancellationToken,
    pub(in crate::tui) result: Option<Result<GeneratedGitCommitPrefill, String>>,
}
