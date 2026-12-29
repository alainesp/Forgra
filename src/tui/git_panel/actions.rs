use super::*;

impl TuiApp {
    pub(in crate::tui) fn handle_git_panel_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if key.kind != KeyEventKind::Press
            || (!key.modifiers.is_empty() && matches!(key.code, KeyCode::Char(_) | KeyCode::Enter))
        {
            return;
        }
        if self.git_view.menu.is_some() {
            self.git_menu_key(key, app_tx);
            return;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
        {
            self.git_panel_focus = if self.git_panel_focus == GitPanelFocus::Status
                && self.layout.side_panel.is_none_or(|area| {
                    git_panel_split_areas(area, self.git_history_height_percent)
                        .2
                        .height
                        > 0
                }) {
                GitPanelFocus::History
            } else {
                GitPanelFocus::Status
            };
            if self.git_panel_focus == GitPanelFocus::History {
                self.request_history_open_refresh(app_tx);
            }
            return;
        }
        if self.git_panel_focus == GitPanelFocus::History
            && !matches!(key.code, KeyCode::Char('m' | 'e'))
        {
            match key.code {
                KeyCode::Up => self.move_git_history_selection(-1),
                KeyCode::Down => self.move_git_history_selection(1),
                KeyCode::Enter => self.activate_selected_git_history_row(true),
                KeyCode::Left => self.history_left(),
                KeyCode::Right => self.history_right(),
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Down => self.move_git_selection(1),
            KeyCode::Up => self.move_git_selection(-1),
            KeyCode::Home => self.move_git_selection(isize::MIN),
            KeyCode::End => self.move_git_selection(isize::MAX),
            KeyCode::PageUp => self.move_git_selection(-(self.layout.git_row_hits.len() as isize)),
            KeyCode::PageDown => self.move_git_selection(self.layout.git_row_hits.len() as isize),
            KeyCode::Enter => self.activate_selected_git_row(),
            KeyCode::Char('.') => self.open_git_menu(false),
            KeyCode::Char(ch) => {
                if let Some(action) = GitPanelAction::shortcut(ch) {
                    self.run_selected_git_panel_action(action, app_tx);
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn move_git_selection(&mut self, delta: isize) {
        if self.git_view.loaded {
            self.git_selected_line =
                move_index(self.git_selected_line, self.git_rows().len(), delta);
        }
    }

    pub(in crate::tui) fn activate_selected_git_row(&mut self) {
        let Some(row) = self.selected_git_status_row() else {
            return;
        };
        if let Some(group) = row.header_group() {
            if !self.git_view.collapsed.remove(&group) {
                self.git_view.collapsed.insert(group);
            }
            self.rebuild_git_rows();
        } else if let Some(entry) = row.entry()
            && entry.status != GitFileStatus::Conflict
        {
            self.open_git_diff_tab(entry.clone());
        } else {
            self.open_git_menu(false);
        }
    }

    pub(in crate::tui) fn move_git_history_selection(&mut self, delta: isize) {
        // Navigation can put a different item under the previous click.
        if matches!(self.mouse.last_click, Some((_, ClickTarget::History(..)))) {
            self.mouse.last_click = None;
        }
        let max_offset = self.history_max_offset();
        let offset = self.history_line_offset.min(max_offset);
        if (delta > 0 && offset < max_offset) || (delta < 0 && offset > 0) {
            self.history_line_offset = offset.saturating_add_signed(delta).min(max_offset);
            return;
        }
        let next = move_index(
            self.git_history_selected_line,
            self.history_items().len(),
            delta,
        );
        if next != self.git_history_selected_line {
            self.select_history(next);
            if delta < 0 {
                self.history_line_offset = self.history_max_offset();
            }
        }
    }

    fn history_left(&mut self) {
        let Some(parent) = self.history_items().expanded else {
            return;
        };
        if parent == self.git_history_selected_line {
            self.collapse_history();
            self.select_history(parent);
        } else if matches!(
            self.history_items().get(self.git_history_selected_line),
            Some(HistoryItem::File(_))
        ) {
            self.select_history(parent);
        }
    }

    fn history_right(&mut self) {
        let items = self.history_items();
        if items.expanded == Some(self.git_history_selected_line) {
            if !items.files.is_empty() {
                self.select_history(self.git_history_selected_line + 1);
            }
        } else {
            self.activate_selected_git_history_row(false);
        }
    }

    pub(in crate::tui) fn activate_selected_git_history_row(&mut self, open_file: bool) {
        let items = self.history_items();
        let index = self.git_history_selected_line;
        match items.get(index) {
            Some(HistoryItem::Commit(commit)) => {
                let position = items.parent(index);
                let expand = items.expanded != Some(index)
                    || (open_file && self.history_file_error.is_some());
                let (sha, short) = (commit.sha.clone(), commit.short_sha.clone());
                self.collapse_history();
                self.select_history(position);
                if expand {
                    self.git_history_expanded_commit = Some(sha.clone());
                    if !self.git_history_file_cache.contains_key(&sha) {
                        self.request_history_files(sha, short);
                    }
                }
            }
            Some(HistoryItem::File(file)) if open_file => {
                self.open_git_commit_diff_tab(file.clone())
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn resize_git_history_splitter(&mut self, row: u16) {
        let Some(area) = self.layout.side_panel else {
            return;
        };
        if area.height <= 5 {
            return;
        }
        let inner_start = area.y.saturating_add(1);
        let inner_end = area.y.saturating_add(area.height.saturating_sub(2));
        let splitter = row.clamp(inner_start.saturating_add(1), inner_end.saturating_sub(1));
        let status_height = splitter.saturating_sub(area.y);
        let history_height = area
            .y
            .saturating_add(area.height)
            .saturating_sub(splitter)
            .saturating_sub(1);
        let total = status_height.saturating_add(history_height).max(1);
        let percent = history_height.saturating_mul(100) / total;
        self.git_history_height_percent = sanitize_git_history_height_percent(Some(percent));
    }

    pub(in crate::tui) fn enqueue_selected_git_row_commit(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.git_mutations_allowed() || !self.ensure_workspace_owner("queue git commits") {
            return;
        }
        let Some(entry) = self.selected_git_change_entry() else {
            self.error_message = Some("select a changed file to commit".to_owned());
            return;
        };
        if entry.status == GitFileStatus::Conflict {
            self.error_message =
                Some("conflicted files must be resolved before selected-path commit".to_owned());
            return;
        }
        // Whole-file commits include both sides of a rename, but never a copy's source.
        let paths = if self.git_status.groups.changes[&entry.path].contains(&'R') {
            dedupe_paths(entry.pathspecs())
        } else {
            vec![entry.path]
        };
        let git_base = self.git_base_dir().to_path_buf();
        match enqueue_selected_paths_commit(&git_base, paths) {
            Ok(item_id) => {
                self.status_message = Some(format!("queued selected-path commit {item_id}"));
                self.refresh_queue();
                self.start_queue_worker_if_needed(app_tx);
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
    }

    pub(in crate::tui) fn run_git_action_hit(
        &mut self,
        hit: GitActionHit,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.git_panel_focus = GitPanelFocus::Status;
        if hit.action == GitPanelAction::Fold {
            self.git_selected_line = hit.row_index;
        } else if hit.row_index != self.git_selected_line {
            return;
        }
        self.run_selected_git_panel_action(hit.action, app_tx);
    }

    pub(super) fn run_selected_git_panel_action(
        &mut self,
        action: GitPanelAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match action {
            GitPanelAction::Retry => {
                self.request_project_refresh(app_tx);
                return;
            }
            GitPanelAction::Fold | GitPanelAction::Diff => return self.activate_selected_git_row(),
            GitPanelAction::More => return self.open_git_menu(false),
            GitPanelAction::CommitMenu => return self.open_git_menu(true),
            _ if !self.git_mutations_allowed() => {
                self.error_message = Some(if self.git_status_dirty {
                    "Git status refresh pending".into()
                } else {
                    "Refresh Git status before making changes".into()
                });
                return;
            }
            GitPanelAction::CommitPath => return self.enqueue_selected_git_row_commit(app_tx),
            _ => {}
        }
        if action == GitPanelAction::GenerateCommit {
            self.start_generated_commit_message(app_tx);
            return;
        }
        if action == GitPanelAction::AmendNoEdit {
            self.enqueue_amend_no_edit(app_tx);
            return;
        }

        let Some(row) = self.selected_git_status_row() else {
            self.error_message = Some(git_action_missing_selection_message(action).to_owned());
            return;
        };
        if row.status() == Some(GitFileStatus::Conflict) {
            self.error_message = Some("conflicted files are not actionable".to_owned());
            return;
        }
        if !row.actions().contains(&action) {
            self.error_message = Some(git_action_unavailable_message(action, &row).to_owned());
            return;
        }
        if action == GitPanelAction::DeleteUntracked {
            match delete_untracked_confirmation(&row) {
                Ok((message, paths)) => {
                    self.confirmation =
                        Some((message, ConfirmAction::DeleteUntrackedPaths { paths }));
                }
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                    self.request_git_event_refresh(app_tx);
                }
            }
            return;
        }

        let git_base = self.git_base_dir().to_path_buf();
        let moving = action == GitPanelAction::StageToggle
            || (action == GitPanelAction::Revert && row.status() == Some(GitFileStatus::Staged));
        let neighbors = moving.then(|| {
            let rows = self.git_rows();
            let index = self.git_selected_line;
            [
                rows.get(index + 1),
                index.checked_sub(1).and_then(|i| rows.get(i)),
            ]
            .map(|r| {
                r.and_then(GitPanelRow::entry)
                    .filter(|e| Some(e.status) == row.status())
                    .cloned()
            })
        });
        match run_git_panel_action(&git_base, action, &row, &self.git_status.groups) {
            Ok(message) => {
                self.status_message = Some(message);
                let mutations_allowed_after_refresh = self.git_mutations_allowed();
                self.request_git_event_refresh(app_tx);
                if mutations_allowed_after_refresh
                    && let (Some(entry), Some(neighbors)) = (row.entry(), neighbors)
                {
                    let rows = self.git_rows();
                    if let Some(index) = neighbors
                        .iter()
                        .flatten()
                        .find_map(|neighbor| rows.iter().position(|r| r.entry() == Some(neighbor)))
                    {
                        self.git_selected_line = index;
                    } else if let Some(status) = self.git_status.groups.group_for_path(&entry.path)
                    {
                        if self.git_view.collapsed.remove(&GitGroup::Files(status)) {
                            self.rebuild_git_rows();
                        }
                        if let Some(index) = self
                            .git_rows()
                            .iter()
                            .position(|r| r.entry().is_some_and(|e| e.path == entry.path))
                        {
                            self.git_selected_line = index;
                        }
                    }
                }
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                self.request_git_event_refresh(app_tx);
            }
        }
    }

    fn enqueue_amend_no_edit(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.git_mutations_allowed() || !self.ensure_workspace_owner("queue git commits") {
            return;
        }
        if self.git_status.groups.staged.is_empty() {
            self.error_message =
                Some("stage changes before amending the previous commit".to_owned());
            return;
        }
        let args = vec![
            "commit".to_owned(),
            "--amend".to_owned(),
            "--no-edit".to_owned(),
        ];
        let git_base = self.git_base_dir().to_path_buf();
        match enqueue_git_command_with_stage_all(&git_base, args, false, false) {
            Ok(item_id) => {
                self.status_message = Some(format!("queued amend item {item_id}"));
                self.refresh_queue();
                self.start_queue_worker_if_needed(app_tx);
            }
            Err(error) => self.error_message = Some(format!("{error:#}")),
        }
    }

    pub(super) fn selected_git_status_row(&self) -> Option<GitPanelRow> {
        self.git_rows()
            .get(if self.git_view.loaded {
                self.git_selected_line
            } else {
                0
            })
            .cloned()
    }

    fn selected_git_change_entry(&self) -> Option<GitChangeEntry> {
        self.selected_git_status_row()
            .and_then(|row| row.entry().cloned())
    }
}

fn git_action_unavailable_message(action: GitPanelAction, row: &GitPanelRow) -> &'static str {
    if action == GitPanelAction::Revert && row.contains_untracked() {
        return "use d to delete untracked paths";
    }
    if action == GitPanelAction::Stash && row.entry().is_some() {
        return "select a changed group to stash";
    }
    git_action_missing_selection_message(action)
}

fn git_action_missing_selection_message(action: GitPanelAction) -> &'static str {
    match action {
        GitPanelAction::StageToggle => "select a changed file or group to stage",
        GitPanelAction::Revert => "select a changed file or group to revert",
        GitPanelAction::DeleteUntracked => "select an untracked file or group to delete",
        GitPanelAction::Stash => "select a changed group to stash",
        GitPanelAction::ApplyStash => "select a stash to apply",
        GitPanelAction::DropStash => "select a stash to drop",
        _ => "action unavailable",
    }
}

fn run_git_panel_action(
    base: &Utf8Path,
    action: GitPanelAction,
    row: &GitPanelRow,
    groups: &GitStatusGroups,
) -> Result<String> {
    // A staged rename's original path no longer exists in the index. Working
    // tree edits on the destination must only target the new name.
    let side_paths = || changed_row_paths(row, |entry| groups.change(entry).0 == 'R');
    match action {
        GitPanelAction::StageToggle => {
            let paths = side_paths()?;
            if row.status() == Some(GitFileStatus::Staged) {
                run_git_with_paths(base, ["restore", "--staged", "--"], &paths)?;
                Ok(format!("unstaged {} path(s)", paths.len()))
            } else {
                run_git_with_paths(base, ["add", "-A", "--"], &paths)?;
                Ok(format!("staged {} path(s)", paths.len()))
            }
        }
        GitPanelAction::Revert => {
            let paths = side_paths()?;
            if row.status() == Some(GitFileStatus::Staged) {
                run_git_with_paths(base, ["restore", "--staged", "--"], &paths)?;
                Ok(format!("unstaged {} path(s)", paths.len()))
            } else {
                run_git_with_paths(base, ["restore", "--worktree", "--"], &paths)?;
                Ok(format!("reverted {} path(s)", paths.len()))
            }
        }
        GitPanelAction::DeleteUntracked => {
            bail!("delete untracked is handled through confirmation")
        }
        GitPanelAction::Stash => {
            let paths = side_paths()?;
            if row.status() == Some(GitFileStatus::Staged)
                && row
                    .entries()
                    .iter()
                    .any(|entry| matches!(groups.change(entry).0, 'D' | 'R'))
            {
                stash_staged_with_removals(base, groups)?;
            } else {
                let mut args = vec!["--literal-pathspecs", "stash", "push"];
                if row.contains_untracked() {
                    args.push("--include-untracked");
                }
                args.extend(["-m", "Forgra stash", "--"]);
                args.extend(paths.iter().map(String::as_str));
                crate::git::run_git_checked_at(base, &args)?;
            }
            Ok(format!("stashed {} path(s)", paths.len()))
        }
        GitPanelAction::ApplyStash => {
            let stash = stash_for_row(row)?;
            crate::git::run_git_checked_at(base, ["stash", "apply", "--index", &stash.oid])?;
            Ok(format!("applied {}", stash.reference))
        }
        GitPanelAction::DropStash => {
            let stash = stash_for_row(row)?;
            // Drop requires a reflog position, which can move between refreshes.
            let current =
                crate::git::run_git_at(base, ["rev-parse", "--verify", &stash.reference])?;
            if current.trim() != stash.oid {
                bail!("Stash list changed. Check the selection before dropping.");
            }
            crate::git::run_git_checked_at(base, ["stash", "drop", stash.reference.as_str()])?;
            Ok(format!("dropped {}", stash.reference))
        }
        _ => bail!("not a direct Git action"),
    }
}

fn stash_staged_with_removals(base: &Utf8Path, groups: &GitStatusGroups) -> Result<()> {
    // Stash validates positive pathspecs against the index, where removed names
    // no longer exist. Recheck the group before excluding all other tracked edits.
    if try_load_git_status(base)?.groups != *groups {
        bail!("Git status changed. Review the staged group before stashing.");
    }
    for entry in &groups.staged {
        let removed = match groups.change(entry).0 {
            'D' => &entry.path,
            'R' => entry.old_path.as_ref().context("missing rename source")?,
            _ => continue,
        };
        if !fs::symlink_metadata(base.join(removed))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            bail!(
                "Cannot restore removed path {} safely",
                git_path_label(removed)
            );
        }
    }
    let exclusions = groups
        .unstaged
        .iter()
        .filter(|entry| !groups.change(entry).1)
        .map(|entry| format!(":(top,literal,exclude){}", entry.path));
    let args = ["stash", "push", "-m", "Forgra stash", "--"]
        .into_iter()
        .map(str::to_owned)
        .chain(exclusions);
    crate::git::run_git_checked_at(base, args).map(|_| ())
}

fn changed_row_paths(
    row: &GitPanelRow,
    include_original: impl Fn(&GitChangeEntry) -> bool,
) -> Result<Vec<String>> {
    let paths = dedupe_paths(
        row.entries()
            .iter()
            .flat_map(|entry| {
                if include_original(entry) {
                    entry.pathspecs()
                } else {
                    vec![entry.path.clone()]
                }
            })
            .collect(),
    );
    if paths.is_empty() {
        bail!("no changed paths selected");
    }
    Ok(paths)
}

fn delete_untracked_confirmation(row: &GitPanelRow) -> Result<(String, Vec<String>)> {
    let paths = changed_row_paths(row, |_| true)?;
    let path_lines = paths
        .iter()
        .map(|path| format!("- {}", git_path_label(path)))
        .collect::<Vec<_>>()
        .join("\n");
    Ok((
        format!(
            "Delete {} untracked path(s) with git clean -f -d?\n{}",
            paths.len(),
            path_lines
        ),
        paths,
    ))
}

fn stash_for_row(row: &GitPanelRow) -> Result<&GitStashEntry> {
    row.stash_entry()
        .ok_or_else(|| anyhow!("select a stash row"))
}

fn run_git_with_paths<const N: usize>(
    base: &Utf8Path,
    prefix: [&str; N],
    paths: &[String],
) -> Result<()> {
    let mut args = vec!["--literal-pathspecs"];
    args.extend(prefix);
    args.extend(paths.iter().map(String::as_str));
    crate::git::run_git_checked_at(base, &args).map(|_| ())
}
