use super::*;

impl TuiApp {
    pub(in crate::tui) fn handle_git_panel_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let line_count = git_panel_row_count(&self.git_status);
        match key.code {
            KeyCode::Down if self.git_panel_focus == GitPanelFocus::History => {
                self.move_git_history_selection(1);
            }
            KeyCode::Down => {
                self.git_selected_line = next_index(self.git_selected_line, line_count)
            }
            KeyCode::Up if self.git_panel_focus == GitPanelFocus::History => {
                self.move_git_history_selection(-1);
            }
            KeyCode::Up => {
                self.git_selected_line = previous_index(self.git_selected_line, line_count);
            }
            KeyCode::Enter if self.git_panel_focus == GitPanelFocus::History => {
                self.activate_selected_git_history_row(true);
            }
            KeyCode::Enter => self.activate_selected_git_row(),
            KeyCode::Char('c') => self.enqueue_selected_git_row_commit(app_tx),
            KeyCode::Char('s') => {
                self.run_selected_git_panel_action(GitPanelAction::StageToggle, app_tx)
            }
            KeyCode::Char('x') => {
                self.run_selected_git_panel_action(GitPanelAction::Revert, app_tx)
            }
            KeyCode::Char('d') => {
                self.run_selected_git_panel_action(GitPanelAction::DeleteUntracked, app_tx)
            }
            KeyCode::Char('z') => self.run_selected_git_panel_action(GitPanelAction::Stash, app_tx),
            KeyCode::Char('a') => {
                self.run_selected_git_panel_action(GitPanelAction::ApplyStash, app_tx)
            }
            KeyCode::Char('-') => {
                self.run_selected_git_panel_action(GitPanelAction::DropStash, app_tx)
            }
            KeyCode::Char('m') => {
                self.start_generated_commit_message(app_tx);
            }
            KeyCode::Char('e') => {
                self.enqueue_amend_no_edit(app_tx);
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn activate_selected_git_row(&mut self) {
        let Some(entry) = self.selected_git_change_entry() else {
            return;
        };
        self.open_git_diff_tab(entry);
    }

    pub(in crate::tui) fn move_git_history_selection(&mut self, delta: isize) {
        let count = git_history_rows(
            &self.git_history,
            self.git_history_expanded_commit.as_deref(),
            &self.git_history_file_cache,
            self.icon_mode,
        )
        .len();
        self.git_history_selected_line = move_index(self.git_history_selected_line, count, delta);
        self.git_panel_focus = GitPanelFocus::History;
    }

    pub(in crate::tui) fn activate_selected_git_history_row(&mut self, open_file: bool) {
        let rows = git_history_rows(
            &self.git_history,
            self.git_history_expanded_commit.as_deref(),
            &self.git_history_file_cache,
            self.icon_mode,
        );
        let Some(row) = rows.get(self.git_history_selected_line).cloned() else {
            return;
        };
        match row.kind {
            GitHistoryRowKind::Commit(commit) => {
                self.git_history_expanded_commit =
                    if self.git_history_expanded_commit.as_deref() == Some(commit.sha.as_str()) {
                        None
                    } else {
                        Some(commit.sha.clone())
                    };
                if self.git_history_expanded_commit.as_deref() == Some(commit.sha.as_str())
                    && !self.git_history_file_cache.contains_key(&commit.sha)
                {
                    let files = match load_git_commit_files(
                        self.git_base_dir(),
                        &commit.sha,
                        &commit.short_sha,
                    ) {
                        Ok(files) => files,
                        Err(error) => {
                            self.error_message = Some(format!("{error:#}"));
                            Vec::new()
                        }
                    };
                    self.git_history_file_cache.insert(commit.sha, files);
                }
            }
            GitHistoryRowKind::File(file) if open_file => {
                self.open_git_commit_diff_tab(file);
            }
            GitHistoryRowKind::File(_) | GitHistoryRowKind::Message => {}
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
        if !self.ensure_workspace_owner("queue git commits") {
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
        let paths = dedupe_paths(entry.pathspecs());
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
        let line_count = git_panel_row_count(&self.git_status);
        self.git_selected_line = hit.row_index.min(line_count.saturating_sub(1));
        self.run_selected_git_panel_action(hit.action, app_tx);
    }

    fn run_selected_git_panel_action(
        &mut self,
        action: GitPanelAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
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
                    self.refresh_project_state();
                }
            }
            return;
        }

        let git_base = self.git_base_dir().to_path_buf();
        match run_git_panel_action(&git_base, action, &row) {
            Ok(message) => {
                self.status_message = Some(message);
                self.refresh_project_state();
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                self.refresh_project_state();
            }
        }
    }

    fn enqueue_amend_no_edit(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if !self.ensure_workspace_owner("queue git commits") {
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

    fn selected_git_status_row(&self) -> Option<GitPanelRow> {
        git_panel_rows(&self.git_status)
            .get(self.git_selected_line)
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
        GitPanelAction::GenerateCommit => "select git changes to generate a commit message",
        GitPanelAction::AmendNoEdit => "stage changes before amending the previous commit",
    }
}

fn run_git_panel_action(
    base: &Utf8Path,
    action: GitPanelAction,
    row: &GitPanelRow,
) -> Result<String> {
    match action {
        GitPanelAction::StageToggle => {
            let paths = changed_row_paths(row)?;
            if row.status() == Some(GitFileStatus::Staged) {
                run_git_with_paths(base, ["restore", "--staged", "--"], &paths)?;
                Ok(format!("unstaged {} path(s)", paths.len()))
            } else {
                run_git_with_paths(base, ["add", "-A", "--"], &paths)?;
                Ok(format!("staged {} path(s)", paths.len()))
            }
        }
        GitPanelAction::Revert => {
            let paths = changed_row_paths(row)?;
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
            let paths = changed_row_paths(row)?;
            let mut args = vec!["stash", "push"];
            if row.contains_untracked() {
                args.push("--include-untracked");
            }
            args.extend(["-m", "Forgra stash", "--"]);
            args.extend(paths.iter().map(String::as_str));
            crate::git::run_git_checked_at(base, &args)?;
            Ok(format!("stashed {} path(s)", paths.len()))
        }
        GitPanelAction::ApplyStash => {
            let stash = stash_for_row(row)?;
            crate::git::run_git_checked_at(
                base,
                ["stash", "apply", "--index", stash.reference.as_str()],
            )?;
            Ok(format!("applied {}", stash.reference))
        }
        GitPanelAction::DropStash => {
            let stash = stash_for_row(row)?;
            crate::git::run_git_checked_at(base, ["stash", "drop", stash.reference.as_str()])?;
            Ok(format!("dropped {}", stash.reference))
        }
        GitPanelAction::GenerateCommit => bail!("generate commit is handled asynchronously"),
        GitPanelAction::AmendNoEdit => bail!("amend is handled through the queue"),
    }
}

fn changed_row_paths(row: &GitPanelRow) -> Result<Vec<String>> {
    let paths = dedupe_paths(row.pathspecs());
    if paths.is_empty() {
        bail!("no changed paths selected");
    }
    Ok(paths)
}

fn delete_untracked_confirmation(row: &GitPanelRow) -> Result<(String, Vec<String>)> {
    let paths = changed_row_paths(row)?;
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
    let mut args = prefix.to_vec();
    args.extend(paths.iter().map(String::as_str));
    crate::git::run_git_checked_at(base, &args).map(|_| ())
}
