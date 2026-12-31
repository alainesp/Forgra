use super::*;

#[derive(Debug, Default)]
pub(in crate::tui) struct GitMenu {
    target: Option<GitPanelRow>,
    commands: Vec<(GitPanelAction, String)>,
    details: Vec<String>,
    selected: usize,
    scroll: usize,
    max_scroll: usize,
    reveal: bool,
    area: Rect,
    pub(in crate::tui) hits: Vec<(Rect, GitPanelAction)>,
}

impl GitPanelAction {
    pub(super) fn shortcut(key: char) -> Option<Self> {
        Some(match key {
            's' => Self::StageToggle,
            'x' => Self::Revert,
            'd' => Self::DeleteUntracked,
            'z' => Self::Stash,
            'a' => Self::ApplyStash,
            '-' => Self::DropStash,
            'c' => Self::CommitPath,
            'm' => Self::GenerateCommit,
            'e' => Self::AmendNoEdit,
            'r' => Self::Retry,
            _ => return None,
        })
    }
}

impl GitMenu {
    fn add(&mut self, action: GitPanelAction, label: impl Into<String>) {
        self.commands.push((action, label.into()));
    }

    fn describe_row(&mut self, app: &TuiApp, row: &GitPanelRow) {
        use GitPanelAction::*;
        let groups = &app.git_status.groups;
        if let Some(key) = row.header_group() {
            self.add(
                Fold,
                if app.git_view.collapsed.contains(&key) {
                    "Enter  Expand"
                } else {
                    "Enter  Collapse"
                },
            );
        }
        match &row.kind {
            GitPanelRowKind::ChangedFile(entry) => {
                let (kind, partial) = groups.change(entry);
                let description = match kind {
                    'M' => "Modified",
                    'A' => "Added",
                    'D' => "Deleted",
                    'C' => "Copied",
                    'R' => "Renamed",
                    'T' => "Type changed",
                    '?' => "Untracked",
                    '!' => "Conflict",
                    _ => "Changed",
                };
                self.details.push(git_path_label(&entry.path));
                self.details
                    .push(format!("{description} ({})", entry.status.diff_label()));
                if let Some(old) = &entry.old_path {
                    self.details
                        .push(format!("Original path: {}", git_path_label(old)));
                }
                if partial {
                    self.details
                        .push("* Partially staged. The c command includes unstaged edits.".into());
                }
                if entry.status != GitFileStatus::Conflict {
                    self.add(Diff, "Enter  Diff");
                }
            }
            GitPanelRowKind::ChangedGroupHeader { status, entries } => {
                self.details
                    .push(format!("{} ({})", status.group_title(), entries.len()));
                self.details
                    .extend(entries.iter().map(GitChangeEntry::display_path));
            }
            GitPanelRowKind::Stash(stash) => self.details.push(format!(
                "{} {}",
                stash.reference,
                git_path_label(&stash.subject)
            )),
            GitPanelRowKind::StashesHeader => self.details.extend(
                app.git_status
                    .stashes
                    .iter()
                    .map(|s| format!("{} {}", s.reference, git_path_label(&s.subject))),
            ),
            GitPanelRowKind::Message(msg) => self.details.push(msg.clone()),
        }
        if row.status() == Some(GitFileStatus::Conflict) {
            self.details
                .push("Resolve conflicts outside the Git panel before staging.".into());
            if let Some(entry) = row.entry() {
                let [x, y] = groups.changes[&entry.path];
                let reason = match (x, y) {
                    ('D', 'D') => "both deleted",
                    ('A', 'U') => "added by us",
                    ('U', 'D') => "deleted by them",
                    ('U', 'A') => "added by them",
                    ('D', 'U') => "deleted by us",
                    ('A', 'A') => "both added",
                    _ => "both modified",
                };
                self.details.push(format!("{x}{y} · {reason}"));
            }
        }
        if !app.git_mutations_allowed() {
            return;
        }
        let staged = row.status() == Some(GitFileStatus::Staged);
        let suffix = match &row.kind {
            GitPanelRowKind::ChangedGroupHeader { entries, .. } => {
                format!(" all ({})", entries.len())
            }
            _ => String::new(),
        };
        for &action in row.actions() {
            let label = match action {
                StageToggle if staged => "s / x  Unstage",
                StageToggle => "s  Stage",
                Revert if staged => continue,
                Revert if !suffix.is_empty() => "x  Immediately discard unstaged edits for",
                Revert => "x  Discard unstaged edits immediately",
                DeleteUntracked if !suffix.is_empty() => "d  Delete untracked paths for",
                DeleteUntracked => "d  Delete untracked paths…",
                Stash => "z  Stash",
                ApplyStash => "a  Apply stash with index",
                DropStash => "-  Drop stash immediately",
                _ => continue,
            };
            self.add(action, format!("{label}{suffix}"));
        }
        if row.entry().is_some() && row.status() != Some(GitFileStatus::Conflict) {
            self.add(CommitPath, "c  Queue whole-file commit");
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        self.reveal = false;
        self.scroll = self
            .scroll
            .saturating_add_signed(delta)
            .min(self.max_scroll);
    }
}

impl TuiApp {
    pub(super) fn open_git_menu(&mut self, commit: bool) {
        use GitPanelAction::*;
        let mut menu = GitMenu::default();
        if commit {
            if self.git_mutations_allowed() {
                if self.git_status.is_clean() {
                    menu.details.push("No changes to commit.".into());
                } else {
                    menu.add(GenerateCommit, "m  Generate Commit");
                    let groups = &self.git_status.groups;
                    if !groups.staged.is_empty() {
                        menu.add(AmendNoEdit, "e  Amend without editing the message");
                    }
                    if !groups.conflicts.is_empty() {
                        menu.details.push("Generate uses the index, including unmerged paths. It excludes unstaged edits and untracked files. Resolve conflicts before committing.".into());
                    } else if groups.staged.is_empty() {
                        menu.details.push("Generate an editable command for all changes, including untracked files. Stage changes first to amend.".into());
                    } else {
                        menu.details.push("Both use staged changes only. Generate prepares an editable command. Amend queues an update to the last commit.".into());
                    }
                }
            }
        } else if let Some(row) = self.selected_git_status_row() {
            menu.describe_row(self, &row);
            menu.target = Some(row);
            if self.git_mutations_allowed()
                && !self
                    .layout
                    .git_action_hits
                    .iter()
                    .any(|hit| hit.action == CommitMenu)
            {
                menu.add(CommitMenu, "Commit…");
            }
        }
        if !self.git_mutations_allowed() {
            menu.add(Retry, "r  Retry refresh");
            if self.git_status_dirty && !self.git_view.stale {
                menu.details.insert(0, "Refreshing Git status.".into());
            }
            if self.git_view.stale {
                menu.details.insert(
                    0,
                    "Refresh failed. Showing the last successful status.".into(),
                );
            }
            if let Some(error) = &self.git_status.error {
                menu.details.push(git_path_label(error));
            }
        }
        self.git_view.menu = Some(menu);
    }

    fn execute_git_menu(&mut self, action: GitPanelAction, tx: &mpsc::UnboundedSender<TuiMessage>) {
        let Some(menu) = self.git_view.menu.take() else {
            return;
        };
        // Publication closes the menu on any snapshot change. Also verify the selection
        // and advertised command before dispatching through the regular action checks.
        if menu.target.is_some() && menu.target != self.selected_git_status_row()
            || !menu.commands.iter().any(|(a, _)| *a == action)
        {
            self.error_message = Some("Git selection changed. Reopen the menu.".into());
            return;
        }
        self.run_selected_git_panel_action(action, tx);
    }

    pub(super) fn git_menu_key(&mut self, key: KeyEvent, tx: &mpsc::UnboundedSender<TuiMessage>) {
        let Some(menu) = &mut self.git_view.menu else {
            return;
        };
        let page = menu.area.height.saturating_sub(3).max(1) as isize;
        match key.code {
            KeyCode::Esc => self.git_view.menu = None,
            KeyCode::PageUp => menu.scroll_by(-page),
            KeyCode::PageDown => menu.scroll_by(page),
            KeyCode::Home => {
                menu.selected = 0;
                menu.scroll_by(isize::MIN);
            }
            KeyCode::End => menu.scroll_by(isize::MAX),
            KeyCode::Up | KeyCode::Down => {
                let delta = if key.code == KeyCode::Down { 1 } else { -1 };
                let next = move_index(menu.selected, menu.commands.len(), delta);
                if next == menu.selected {
                    menu.scroll_by(delta);
                } else {
                    menu.selected = next;
                    menu.reveal = true;
                }
            }
            KeyCode::Enter => {
                if let Some(&(action, _)) = menu.commands.get(menu.selected) {
                    if menu.scroll > 0 && !menu.hits.iter().any(|(_, a)| *a == action) {
                        menu.reveal = true;
                        return;
                    }
                    self.execute_git_menu(action, tx);
                }
            }
            KeyCode::Char(ch) => {
                if let Some(mut action) = GitPanelAction::shortcut(ch) {
                    if ch == 'x'
                        && menu.target.as_ref().and_then(GitPanelRow::status)
                            == Some(GitFileStatus::Staged)
                    {
                        action = GitPanelAction::StageToggle;
                    }
                    if menu.commands.iter().any(|(a, _)| *a == action) {
                        self.execute_git_menu(action, tx);
                    }
                }
            }
            _ => {}
        }
    }

    pub(in crate::tui) fn git_menu_mouse(
        &mut self,
        mouse: MouseEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let Some(menu) = &mut self.git_view.menu else {
            return;
        };
        match mouse.kind {
            MouseEventKind::Down(_) if !point_in_rect(mouse.column, mouse.row, menu.area) => {
                self.git_view.menu = None
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(&(_, action)) = menu
                    .hits
                    .iter()
                    .find(|(rect, _)| point_in_rect(mouse.column, mouse.row, *rect))
                {
                    self.execute_git_menu(action, tx);
                }
            }
            MouseEventKind::ScrollUp => menu.scroll_by(-3),
            MouseEventKind::ScrollDown => menu.scroll_by(3),
            _ => {}
        }
    }

    pub(in crate::tui) fn render_git_menu(&mut self, frame: &mut Frame<'_>, root: Rect) {
        let Some(menu) = &mut self.git_view.menu else {
            return;
        };
        let width = root.width.min(64);
        let mut lines = Vec::new();
        let mut selected = 0;
        for (i, (action, label)) in menu.commands.iter().enumerate() {
            if i == menu.selected {
                selected = lines.len();
            }
            let wrapped =
                soft_wrap_line(&Line::from(label.clone()), width.saturating_sub(2).max(1));
            lines.extend(wrapped.into_iter().map(|line| (line, Some((i, *action)))));
        }
        for detail in &menu.details {
            let wrapped =
                soft_wrap_line(&Line::from(detail.clone()), width.saturating_sub(2).max(1));
            lines.extend(wrapped.into_iter().map(|line| (line, None)));
        }
        let height = (lines.len() + 2).min(root.height as usize) as u16;
        let area = centered_rect(width, height, root);
        let title = if menu.target.is_some() {
            "More"
        } else {
            "Commit"
        };
        let block = focused_panel_block(title, true, self.palette);
        let inner = block.inner(area);
        menu.area = area;
        menu.hits.clear();
        menu.max_scroll = lines.len().saturating_sub(inner.height as usize);
        menu.scroll = menu.scroll.min(menu.max_scroll);
        if menu.reveal {
            menu.scroll =
                clamp_selection_scroll(selected, menu.scroll, inner.height as usize, lines.len());
            menu.reveal = false;
        }
        clear_surface(frame, area, self.palette);
        frame.render_widget(block, area);
        for (i, (line, command)) in lines
            .into_iter()
            .skip(menu.scroll)
            .take(inner.height as usize)
            .enumerate()
        {
            let rect = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
            let style = if let Some((index, action)) = command {
                menu.hits.push((rect, action));
                if index == menu.selected {
                    self.palette.selection_style()
                } else {
                    Style::default().fg(self.palette.accent)
                }
            } else {
                self.palette.text_style()
            };
            frame.render_widget(Paragraph::new(line).style(style), rect);
        }
    }
}
