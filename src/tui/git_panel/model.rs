use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct GitStatusSnapshot {
    pub(in crate::tui) branch: Option<String>,
    pub(in crate::tui) groups: GitStatusGroups,
    pub(in crate::tui) stashes: Vec<GitStashEntry>,
    pub(in crate::tui) error: Option<String>,
}

impl GitStatusSnapshot {
    pub(in crate::tui) fn unavailable(error: String) -> Self {
        Self {
            branch: None,
            groups: GitStatusGroups::default(),
            stashes: Vec::new(),
            error: Some(error),
        }
    }

    pub(in crate::tui) fn is_clean(&self) -> bool {
        self.error.is_none() && self.groups.changed_count() == 0 && self.stashes.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::tui) struct GitStatusGroups {
    pub(in crate::tui) staged: Vec<GitChangeEntry>,
    pub(in crate::tui) unstaged: Vec<GitChangeEntry>,
    pub(in crate::tui) untracked: Vec<GitChangeEntry>,
    pub(in crate::tui) renamed: Vec<GitChangeEntry>,
    pub(in crate::tui) deleted: Vec<GitChangeEntry>,
    pub(in crate::tui) conflicts: Vec<GitChangeEntry>,
}

impl GitStatusGroups {
    pub(in crate::tui) fn changed_count(&self) -> usize {
        self.groups().map(|(_, files, _)| files.len()).sum()
    }

    pub(in crate::tui) fn groups(
        &self,
    ) -> impl Iterator<Item = (&'static str, &[GitChangeEntry], GitFileStatus)> {
        GIT_FILE_STATUS_INFOS.iter().map(|info| {
            (
                info.status.group_title(),
                self.files_for(info.status),
                info.status,
            )
        })
    }

    fn files_for(&self, status: GitFileStatus) -> &[GitChangeEntry] {
        match status {
            GitFileStatus::Staged => &self.staged,
            GitFileStatus::Unstaged => &self.unstaged,
            GitFileStatus::Untracked => &self.untracked,
            GitFileStatus::Renamed => &self.renamed,
            GitFileStatus::Deleted => &self.deleted,
            GitFileStatus::Conflict => &self.conflicts,
        }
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
    pub(in crate::tui) shared_with_remote: bool,
    pub(in crate::tui) lane: usize,
}

impl GitHistoryCommit {
    pub(in crate::tui) fn has_remote_ref(&self) -> bool {
        self.refs
            .iter()
            .any(|reference| reference.kind == GitHistoryRefKind::Remote)
    }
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
    BranchToolbar {
        branch: Option<String>,
        changed_count: usize,
        has_staged: bool,
    },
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum GitHistoryRowKind {
    Commit(GitHistoryCommit),
    File(GitCommitFile),
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct GitHistoryLine {
    pub(in crate::tui) text: String,
    pub(in crate::tui) kind: GitHistoryRowKind,
    pub(in crate::tui) lane: Option<usize>,
    pub(in crate::tui) shared_with_remote: bool,
}

impl GitHistoryLine {
    pub(in crate::tui) fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: GitHistoryRowKind::Message,
            lane: None,
            shared_with_remote: false,
        }
    }

    pub(in crate::tui) fn commit(
        commit: GitHistoryCommit,
        expanded: bool,
        icon_mode: IconMode,
    ) -> Self {
        let marker = tree_expansion_marker(true, expanded, icon_mode);
        let shared_with_remote = commit.shared_with_remote;
        let refs = git_history_ref_display(&commit.refs);
        let refs = if refs.is_empty() {
            String::new()
        } else {
            format!(" {refs}")
        };
        Self {
            text: format!("{marker}{}{}", commit.subject, refs),
            lane: Some(commit.lane),
            shared_with_remote,
            kind: GitHistoryRowKind::Commit(commit),
        }
    }

    pub(in crate::tui) fn file(file: GitCommitFile) -> Self {
        Self {
            text: format!("  {}", file.display_path()),
            kind: GitHistoryRowKind::File(file),
            lane: None,
            shared_with_remote: false,
        }
    }
}

const NO_GIT_PANEL_ACTIONS: &[GitPanelAction] = &[];
const BRANCH_GENERATE_ACTIONS: &[GitPanelAction] = &[GitPanelAction::GenerateCommit];
const BRANCH_GENERATE_AMEND_ACTIONS: &[GitPanelAction] =
    &[GitPanelAction::GenerateCommit, GitPanelAction::AmendNoEdit];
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

    fn branch(snapshot: &GitStatusSnapshot) -> Self {
        Self {
            kind: GitPanelRowKind::BranchToolbar {
                branch: snapshot.branch.clone(),
                changed_count: snapshot.groups.changed_count(),
                has_staged: !snapshot.groups.staged.is_empty(),
            },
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
            GitPanelRowKind::BranchToolbar { branch, .. } => {
                format!("branch: {}", branch.as_deref().unwrap_or("-"))
            }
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
            GitPanelRowKind::BranchToolbar {
                changed_count,
                has_staged,
                ..
            } if *changed_count > 0 && *has_staged => BRANCH_GENERATE_AMEND_ACTIONS,
            GitPanelRowKind::BranchToolbar { changed_count, .. } if *changed_count > 0 => {
                BRANCH_GENERATE_ACTIONS
            }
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

    pub(in crate::tui) fn pathspecs(&self) -> Vec<String> {
        match &self.kind {
            GitPanelRowKind::ChangedGroupHeader { entries, .. } => pathspecs_for_entries(entries),
            GitPanelRowKind::ChangedFile(entry) => entry.pathspecs(),
            _ => Vec::new(),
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

    #[cfg(all(test, feature = "tui-harness-tests"))]
    pub(in crate::tui) fn is_branch_toolbar(&self) -> bool {
        matches!(&self.kind, GitPanelRowKind::BranchToolbar { .. })
    }

    #[cfg(all(test, feature = "tui-harness-tests"))]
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

pub(in crate::tui) fn git_panel_lines(snapshot: &GitStatusSnapshot) -> Vec<String> {
    git_panel_rows(snapshot)
        .into_iter()
        .map(|row| row.text())
        .collect()
}

pub(in crate::tui) fn git_panel_row_count(snapshot: &GitStatusSnapshot) -> usize {
    git_panel_rows(snapshot).len()
}

pub(in crate::tui) fn git_panel_rows(snapshot: &GitStatusSnapshot) -> Vec<GitPanelRow> {
    let mut lines = Vec::new();
    if let Some(error) = &snapshot.error {
        lines.push(branch_line(snapshot));
        lines.push(GitPanelRow::plain("state: unavailable"));
        lines.push(GitPanelRow::plain(error.clone()));
        return lines;
    }
    if snapshot.is_clean() {
        return lines;
    }
    lines.push(branch_line(snapshot));
    for (title, files, status) in snapshot.groups.groups() {
        push_git_group(&mut lines, title, files, status);
    }
    push_stash_group(&mut lines, &snapshot.stashes);
    lines
}

fn git_history_ref_display(refs: &[GitHistoryRef]) -> String {
    refs.iter()
        .map(|reference| match reference.kind {
            GitHistoryRefKind::Local => reference.name.clone(),
            GitHistoryRefKind::Remote => format!("remote:{}", reference.name),
            GitHistoryRefKind::Tag => format!("tag:{}", reference.name),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(in crate::tui) fn push_git_group(
    lines: &mut Vec<GitPanelRow>,
    title: &str,
    entries: &[GitChangeEntry],
    status: GitFileStatus,
) {
    if entries.is_empty() {
        return;
    }
    let _ = title;
    lines.push(GitPanelRow::plain(String::new()));
    lines.push(GitPanelRow::header(status, entries));
    lines.extend(entries.iter().cloned().map(GitPanelRow::change));
}

fn push_stash_group(lines: &mut Vec<GitPanelRow>, stashes: &[GitStashEntry]) {
    if stashes.is_empty() {
        return;
    }
    lines.push(GitPanelRow::plain(String::new()));
    lines.push(GitPanelRow::stashes_header());
    lines.extend(stashes.iter().cloned().map(GitPanelRow::stash));
}

fn branch_line(snapshot: &GitStatusSnapshot) -> GitPanelRow {
    GitPanelRow::branch(snapshot)
}

fn pathspecs_for_entries(entries: &[GitChangeEntry]) -> Vec<String> {
    dedupe_paths(entries.iter().flat_map(GitChangeEntry::pathspecs).collect())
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
