use super::*;

// Older workspaces only stored the logical index. Defer resolving it until
// the restored expansion's files have arrived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::tui) enum HistorySelection {
    Item { sha: String, path: Option<String> },
    Legacy(usize),
}

#[derive(Clone, Copy)]
pub(in crate::tui) enum HistoryItem<'a> {
    Commit(&'a GitHistoryCommit),
    File(&'a GitCommitFile),
}

impl HistoryItem<'_> {
    pub(in crate::tui) fn identity(self) -> HistorySelection {
        let (sha, path) = match self {
            Self::Commit(commit) => (&commit.sha, None),
            Self::File(file) => (&file.commit, Some(file.path.clone())),
        };
        HistorySelection::Item {
            sha: sha.clone(),
            path,
        }
    }
}

// There is at most one contiguous group of files. Indexing it directly
// keeps navigation independent of both file count and text wrapping.
#[derive(Clone, Copy)]
pub(in crate::tui) struct HistoryItems<'a> {
    commits: &'a [GitHistoryCommit],
    pub(super) expanded: Option<usize>,
    pub(super) files: &'a [GitCommitFile],
}

impl<'a> HistoryItems<'a> {
    pub(super) fn len(self) -> usize {
        self.commits.len() + self.files.len()
    }

    pub(super) fn parent(self, index: usize) -> usize {
        match self.expanded {
            Some(parent) if index > parent => index.saturating_sub(self.files.len()).max(parent),
            _ => index,
        }
    }

    pub(in crate::tui) fn get(self, index: usize) -> Option<HistoryItem<'a>> {
        let parent = self.parent(index);
        if self.expanded == Some(parent) && index > parent {
            return self.files.get(index - parent - 1).map(HistoryItem::File);
        }
        self.commits.get(parent).map(HistoryItem::Commit)
    }

    fn commit_index(self, position: usize) -> usize {
        if self.expanded.is_some_and(|parent| position > parent) {
            position + self.files.len()
        } else {
            position
        }
    }

    pub(in crate::tui) fn locate(self, key: &HistorySelection) -> Option<usize> {
        let HistorySelection::Item { sha, path } = key else {
            return None;
        };
        let position = self.commits.iter().position(|c| &c.sha == sha)?;
        if let Some(path) = path {
            if self.expanded != Some(position) {
                return None;
            }
            return self
                .files
                .iter()
                .position(|f| &f.path == path)
                .map(|i| position + 1 + i);
        }
        Some(self.commit_index(position))
    }
}

impl TuiApp {
    pub(in crate::tui) fn history_items(&self) -> HistoryItems<'_> {
        let commits = &self.git_history.commits;
        let expanded = self
            .git_history_expanded_commit
            .as_ref()
            .and_then(|sha| commits.iter().position(|c| &c.sha == sha));
        let files = expanded
            .and_then(|i| self.git_history_file_cache.get(&commits[i].sha))
            .map_or(&[][..], Vec::as_slice);
        HistoryItems {
            commits,
            expanded,
            files,
        }
    }

    pub(in crate::tui) fn history_selection(&self) -> Option<HistorySelection> {
        self.history_items()
            .get(self.git_history_selected_line)
            .map(HistoryItem::identity)
    }

    pub(in crate::tui) fn select_history(&mut self, index: usize) {
        self.history_restore = None;
        self.git_history_selected_line = index;
        self.history_line_offset = 0;
    }

    pub(super) fn collapse_history(&mut self) {
        self.pending_history = None;
        self.history_file_error = None;
        self.git_history_expanded_commit = None;
    }

    pub(in crate::tui) fn apply_git_history_refresh(&mut self, history: GitHistorySnapshot) {
        // Changed commits can shift rows. Keep matching by identity across the refresh.
        if let Some((_, ClickTarget::History(_, row))) = &mut self.mouse.last_click
            && self.git_history.commits != history.commits
        {
            *row = None;
        }
        let selection = self
            .history_restore
            .take()
            .or_else(|| self.history_selection());
        let old = self.history_items();
        let position = old.parent(self.git_history_selected_line);
        // Prefer the closest surviving neighbor even if new commits also arrived.
        let nearest = old
            .commits
            .iter()
            .enumerate()
            .filter(|(_, c)| history.commits.iter().any(|new| new.sha == c.sha))
            .min_by_key(|(i, _)| i.abs_diff(position))
            .and_then(|(_, c)| history.commits.iter().position(|new| new.sha == c.sha))
            .unwrap_or(position);
        self.history_loaded = true;
        self.git_history = history;
        self.git_history_file_cache
            .retain(|sha, _| self.git_history.commits.iter().any(|c| &c.sha == sha));
        if let Some(sha) = &self.git_history_expanded_commit {
            if let Some(commit) = self.git_history.commits.iter().find(|c| &c.sha == sha) {
                if !self.git_history_file_cache.contains_key(sha)
                    && self.history_file_error.is_none()
                    && self
                        .pending_history
                        .as_ref()
                        .is_none_or(|(pending, _)| pending != sha)
                {
                    self.request_history_files(sha.clone(), commit.short_sha.clone());
                }
            } else {
                self.collapse_history();
            }
        }
        self.restore_history_selection(selection, nearest);
    }

    fn restore_history_selection(&mut self, selection: Option<HistorySelection>, fallback: usize) {
        let items = self.history_items();
        let index = match &selection {
            Some(HistorySelection::Legacy(index)) => {
                if let Some(parent) = items.expanded
                    && self.pending_history.is_some()
                    && *index > parent
                {
                    self.history_restore = selection;
                    self.git_history_selected_line = parent;
                    return;
                }
                (*index).min(items.len().saturating_sub(1))
            }
            Some(key @ HistorySelection::Item { sha, .. }) => {
                if let Some(index) = items.locate(key) {
                    index
                } else if let Some(parent) = items.commits.iter().position(|c| &c.sha == sha) {
                    let index = items.commit_index(parent);
                    if items.expanded == Some(parent) && self.pending_history.is_some() {
                        self.history_restore = selection;
                    }
                    index
                } else {
                    let index =
                        items.commit_index(fallback.min(items.commits.len().saturating_sub(1)));
                    self.history_line_offset = 0;
                    index
                }
            }
            None => fallback.min(items.len().saturating_sub(1)),
        };
        self.git_history_selected_line = index;
    }

    pub(in crate::tui) fn publish_history_files(
        &mut self,
        sha: String,
        result: Result<Vec<GitCommitFile>, String>,
    ) {
        if self.git_history_expanded_commit.as_ref() != Some(&sha) {
            return;
        }
        let selection = self
            .history_restore
            .take()
            .or_else(|| self.history_selection());
        match result {
            Ok(files) => {
                self.history_file_error = None;
                self.git_history_file_cache.insert(sha, files);
            }
            Err(error) => {
                self.error_message = Some(error.clone());
                self.history_file_error = Some(error);
            }
        }
        self.restore_history_selection(selection, self.git_history_selected_line);
    }
}
