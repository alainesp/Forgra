use super::*;

const MAX_BRANCH_PICKER_ROWS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchPickerState {
    pub(super) anchor: Rect,
    pub(super) query: String,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) candidates: Vec<BranchCandidate>,
    pub(super) block_reason: Option<String>,
    pub(super) discovery_error: Option<String>,
}

impl BranchPickerState {
    fn new(
        anchor: Rect,
        candidates: Vec<BranchCandidate>,
        block_reason: Option<String>,
        discovery_error: Option<String>,
    ) -> Self {
        Self {
            anchor,
            query: String::new(),
            selected: 0,
            scroll: 0,
            candidates,
            block_reason,
            discovery_error,
        }
    }

    fn matching_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_ascii_lowercase();
        self.candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                (query.is_empty()
                    || candidate
                        .label
                        .to_ascii_lowercase()
                        .contains(query.as_str()))
                .then_some(index)
            })
            .collect()
    }

    fn selected_candidate(&self) -> Option<&BranchCandidate> {
        let indices = self.matching_indices();
        let index = indices.get(self.selected)?;
        self.candidates.get(*index)
    }

    pub(super) fn clamp_for_filter(&mut self) {
        let len = self.matching_indices().len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(len - 1);
            self.scroll = self.scroll.min(len - 1);
        }
    }

    fn clamp_scroll(&mut self, visible_rows: usize) {
        let len = self.matching_indices().len();
        if len == 0 || visible_rows == 0 {
            self.scroll = 0;
            return;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(visible_rows) {
            self.scroll = self.selected.saturating_sub(visible_rows - 1);
        }
        self.scroll = self.scroll.min(len.saturating_sub(visible_rows.min(len)));
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.matching_indices().len();
        self.selected = move_index(self.selected, len, delta);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchCandidate {
    pub(super) label: String,
    remote_target_branch: Option<String>,
}

impl BranchCandidate {
    fn local(name: impl Into<String>) -> Self {
        Self {
            label: name.into(),
            remote_target_branch: None,
        }
    }

    fn remote(remote: impl Into<String>, branch: impl Into<String>) -> Self {
        let remote = remote.into();
        let branch = branch.into();
        Self {
            label: format!("{remote}/{branch}"),
            remote_target_branch: Some(branch),
        }
    }

    fn target_branch(&self) -> &str {
        self.remote_target_branch
            .as_deref()
            .unwrap_or(self.label.as_str())
    }

    fn remote_ref(&self) -> Option<&str> {
        self.remote_target_branch
            .as_ref()
            .map(|_| self.label.as_str())
    }

    fn is_remote(&self) -> bool {
        self.remote_target_branch.is_some()
    }
}

pub(super) fn load_branch_candidates(
    base: &Utf8Path,
    current_branch: Option<&str>,
) -> Result<Vec<BranchCandidate>> {
    let output = crate::git::run_git_at(
        base,
        [
            "for-each-ref",
            "--format=%(refname)\t%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    Ok(parse_branch_candidate_refs(&output, current_branch))
}

pub(super) fn parse_branch_candidate_refs(
    output: &str,
    current_branch: Option<&str>,
) -> Vec<BranchCandidate> {
    let current_branch = current_branch
        .map(str::trim)
        .filter(|branch| !branch.is_empty());
    let mut local_names = BTreeSet::new();
    let mut remote_refs = Vec::new();

    for line in output.lines() {
        let Some((full, short)) = line.split_once('\t') else {
            continue;
        };
        if let Some(name) = full.strip_prefix("refs/heads/") {
            let name = if name.is_empty() { short.trim() } else { name }.trim();
            if !name.is_empty() {
                local_names.insert(name.to_owned());
            }
        } else if let Some(rest) = full.strip_prefix("refs/remotes/")
            && let Some((remote, branch)) = split_remote_tracking_ref(rest)
        {
            remote_refs.push((remote.to_owned(), branch.to_owned()));
        }
    }

    let mut candidates = local_names
        .iter()
        .filter(|name| current_branch != Some(name.as_str()))
        .map(|name| BranchCandidate::local(name.clone()))
        .collect::<Vec<_>>();

    for (remote, branch) in remote_refs {
        if local_names.contains(&branch) || current_branch == Some(branch.as_str()) {
            continue;
        }
        candidates.push(BranchCandidate::remote(remote, branch));
    }

    candidates.sort_by(|left, right| {
        left.is_remote()
            .cmp(&right.is_remote())
            .then_with(|| left.label.cmp(&right.label))
    });
    candidates.dedup_by(|left, right| left.label == right.label);
    candidates
}

fn split_remote_tracking_ref(rest: &str) -> Option<(&str, &str)> {
    let (remote, branch) = rest.split_once('/')?;
    if remote.is_empty() || branch.is_empty() || branch == "HEAD" {
        None
    } else {
        Some((remote, branch))
    }
}

impl TuiApp {
    pub(super) fn open_branch_picker(&mut self, anchor: Rect) {
        self.clear_transient_overlays();
        // Demand-driven: render cached candidates now, refresh branches in
        // the background without rescanning files.
        if let Some(tx) = self.runtime_tx.clone() {
            self.invalidate_repository_branch_candidates(Some(&tx));
        }
        let block_reason = self.branch_switch_block_reason();
        let candidates = self.repository_index_projection.snapshot().branches.clone();
        let repository = self.repository_index_projection.snapshot();
        let discovery_error = repository
            .branch_error
            .clone()
            .or_else(|| {
                self.repository_index_projection
                    .warning()
                    .map(str::to_owned)
            })
            .map(|error| format!("branch list unavailable: {error}"));
        if let Some(error) = &discovery_error {
            self.error_message = Some(error.clone());
        }
        if candidates.is_empty() && self.repository_index_projection.is_loaded() {
            self.status_message =
                Some("no other local or remote-tracking branches found".to_owned());
        }
        self.branch_picker = Some(BranchPickerState::new(
            anchor,
            candidates,
            block_reason,
            discovery_error,
        ));
    }

    pub(super) fn handle_branch_picker_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match key.code {
            KeyCode::Esc => {
                self.branch_picker = None;
            }
            KeyCode::Up => {
                if let Some(picker) = self.branch_picker.as_mut() {
                    picker.move_selection(-1);
                }
            }
            KeyCode::Down => {
                if let Some(picker) = self.branch_picker.as_mut() {
                    picker.move_selection(1);
                }
            }
            KeyCode::Backspace => {
                if let Some(picker) = self.branch_picker.as_mut() {
                    picker.query.pop();
                    picker.clamp_for_filter();
                }
            }
            KeyCode::Enter => self.switch_selected_branch(app_tx),
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                if let Some(picker) = self.branch_picker.as_mut() {
                    picker.query.push(ch);
                    picker.clamp_for_filter();
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_branch_picker_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(_) = self.branch_picker else {
            return false;
        };
        if let Some(hit) = self
            .layout
            .branch_picker_row_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
        {
            if let Some(picker) = self.branch_picker.as_mut() {
                picker.selected = hit.index;
                picker.clamp_for_filter();
            }
            self.switch_selected_branch(app_tx);
            return true;
        }
        self.branch_picker = None;
        true
    }

    pub(super) fn handle_branch_picker_scroll(&mut self, delta: isize) -> bool {
        let Some(picker) = self.branch_picker.as_mut() else {
            return false;
        };
        picker.move_selection(delta);
        true
    }

    pub(super) fn render_branch_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.branch_picker_row_hits.clear();
        let Some(picker) = self.branch_picker.as_mut() else {
            return;
        };
        picker.clamp_for_filter();
        let matches = picker.matching_indices();
        let visible_rows = matches.len().clamp(1, MAX_BRANCH_PICKER_ROWS);
        let width = branch_picker_width(picker, area.width);
        let height = branch_picker_height(visible_rows, area.height);
        let popup = branch_picker_rect(picker.anchor, width, height, area);
        self.layout.branch_picker_area = Some(popup);
        let inner = inner_panel_rect(popup);
        let row_capacity = inner.height.saturating_sub(2) as usize;
        picker.clamp_scroll(row_capacity);
        let scroll = picker.scroll;
        let selected = picker.selected;
        let disabled = picker.block_reason.is_some() || picker.discovery_error.is_some();
        let block_reason = picker.block_reason.clone();
        let discovery_error = picker.discovery_error.clone();
        let query = picker.query.clone();
        let visible = matches
            .iter()
            .skip(scroll)
            .take(row_capacity)
            .copied()
            .collect::<Vec<_>>();
        let items = visible
            .iter()
            .map(|index| {
                let candidate = &picker.candidates[*index];
                let style = if disabled {
                    Style::default().fg(self.palette.muted)
                } else if candidate.is_remote() {
                    Style::default().fg(self.palette.accent)
                } else {
                    Style::default().fg(self.palette.text)
                };
                ListItem::new(Line::from(Span::styled(candidate.label.clone(), style)))
            })
            .collect::<Vec<_>>();

        clear_surface(frame, popup, self.palette);
        frame.render_widget(panel_block("Switch Branch", self.palette), popup);
        if inner.height == 0 || inner.width == 0 {
            return;
        }

        let query_line = Line::from(vec![
            Span::styled("Filter: ", Style::default().fg(self.palette.muted)),
            Span::styled(query, Style::default().fg(self.palette.text)),
        ]);
        frame.render_widget(
            Paragraph::new(query_line),
            Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: 1,
            },
        );

        let status = branch_picker_status_line(
            discovery_error.as_deref(),
            block_reason.as_deref(),
            matches.is_empty(),
            self.palette,
        );
        frame.render_widget(
            Paragraph::new(status),
            Rect {
                x: inner.x,
                y: inner.y.saturating_add(1),
                width: inner.width,
                height: 1,
            },
        );

        let rows_area = Rect {
            x: inner.x,
            y: inner.y.saturating_add(2),
            width: inner.width,
            height: inner.height.saturating_sub(2),
        };
        for (screen_index, _) in visible.iter().enumerate() {
            self.layout.branch_picker_row_hits.push(BranchPickerRowHit {
                index: scroll.saturating_add(screen_index),
                area: Rect {
                    x: rows_area.x,
                    y: rows_area.y.saturating_add(screen_index as u16),
                    width: rows_area.width,
                    height: 1,
                },
            });
        }
        let mut state = ListState::default();
        if !items.is_empty() && selected >= scroll {
            state.select(Some(selected.saturating_sub(scroll).min(items.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(if items.is_empty() {
                vec![ListItem::new(Line::from(Span::styled(
                    "No branches found",
                    Style::default().fg(self.palette.muted),
                )))]
            } else {
                items
            })
            .highlight_style(if disabled {
                Style::default().fg(self.palette.muted)
            } else {
                self.palette.selection_style()
            }),
            rows_area,
            &mut state,
        );
    }

    fn switch_selected_branch(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        let candidate = self
            .branch_picker
            .as_ref()
            .and_then(BranchPickerState::selected_candidate)
            .cloned();
        let Some(candidate) = candidate else {
            self.error_message = Some("select a branch to switch".to_owned());
            return;
        };

        let block_reason = self.branch_switch_block_reason();
        if let Some(picker) = self.branch_picker.as_mut() {
            picker.block_reason = block_reason.clone();
        }
        if let Some(reason) = block_reason {
            self.error_message = Some(format!("branch switching blocked: {reason}"));
            return;
        }

        let git_base = self.git_base_dir().to_path_buf();
        let result = match candidate.remote_ref() {
            Some(remote_ref) => {
                crate::git::run_git_checked_at(&git_base, ["switch", "--track", remote_ref])
            }
            None => crate::git::run_git_checked_at(&git_base, ["switch", candidate.label.as_str()]),
        };
        if let Err(error) = result {
            self.error_message = Some(format!("git switch failed: {error:#}"));
            self.git_history_dirty = true;
            self.request_git_event_refresh(app_tx);
            return;
        }

        let target = candidate.target_branch().to_owned();
        self.branch_picker = None;
        self.status_message = Some(format!("switched to {target}"));
        self.refresh_after_branch_switch(app_tx);
    }

    fn branch_switch_block_reason(&self) -> Option<String> {
        if let Some(error) = &self.git_status.error {
            return Some(format!("git status unavailable: {error}"));
        }
        if self.git_status.groups.changed_count() > 0 {
            return Some("repository has uncommitted changes".to_owned());
        }
        if !self.active_tasks.is_empty() {
            return Some("workflow task is active".to_owned());
        }
        if self.queue_worker_active {
            return Some("queue worker is running".to_owned());
        }
        if self.live_codex_session_count() > 0 {
            return Some("live Codex session is running".to_owned());
        }
        if self.live_process_count() > 0 {
            return Some("live process tab is running".to_owned());
        }
        if self.commit_generation.is_some() {
            return Some("generated commit message work is running".to_owned());
        }
        None
    }

    pub(in crate::tui) fn reload_branch_tabs(
        &mut self,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        // Index and completion refreshes don't supersede a branch reload.
        self.branch_reload_generation += 1;
        for tab in &mut self.tabs {
            if let MainTabKind::GitDiff(diff) = &mut tab.kind
                && matches!(diff.target, GitDiffTarget::Worktree(_))
            {
                let mut fresh = build_git_diff_tab(diff.target.clone());
                fresh.title = diff.title.clone();
                restore_git_diff_tab_position(
                    &mut fresh,
                    diff.layout_mode,
                    diff.collapse_unchanged,
                    diff.cursor_anchor.clone(),
                    diff.viewport_anchor.clone(),
                );
                diff.replace_for_branch(fresh);
            }
            if let MainTabKind::File(file) = &mut tab.kind
                && file.link_origin.is_none()
            {
                file.begin_branch_reload();
                if app_tx.is_none() {
                    file.replace_content(load_file_content(&file.path));
                    file.layout.reloading = false;
                }
            }
        }
        if let Some(tx) = app_tx {
            self.start_branch_tab_reload(tx);
        }
    }

    fn refresh_after_branch_switch(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        #[cfg(test)]
        if tokio::runtime::Handle::try_current().is_err() {
            self.refresh_project_state();
            let repository = load_repository_index_projection(
                &self.base_dir,
                self.git_base_dir(),
                &self.git_status,
                Default::default(),
            );
            self.file_mention_candidates = repository.candidates.clone();
            self.explorer
                .replace_repository_index(repository.files.clone());
            self.repository_index_projection.publish_now(repository);
            return;
        }
        self.reload_branch_tabs(Some(app_tx));
        self.git_history_dirty = true;
        self.request_git_event_refresh(app_tx);
        self.refresh_git_diff_tab_titles();
        self.file_mention_candidate_refresh_pending = None;
        self.file_mention_candidate_refresh_session = None;
        if file_mention_token_at(&self.composer.prompt, self.composer.cursor).is_some() {
            self.invalidate_repository_mention_candidates(Some(app_tx));
        } else if self.branch_picker.is_some() {
            self.invalidate_repository_branch_candidates(Some(app_tx));
        }
    }

    fn start_branch_tab_reload(&self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        let generation = self.branch_reload_generation;
        let files = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                // Temporary snapshots must never bypass link authorization on reload.
                MainTabKind::File(file) if file.link_origin.is_none() => {
                    Some((tab.id, file.path.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let tx = app_tx.clone();
        std::thread::spawn(move || {
            let files = files
                .into_iter()
                .map(|(tab_id, path)| (tab_id, load_file_content(&path)))
                .collect();
            let _ = tx.send(TuiMessage::Projection(
                TuiProjectionMessage::RepositoryTabs { generation, files },
            ));
        });
    }
}

fn branch_picker_width(picker: &BranchPickerState, terminal_width: u16) -> u16 {
    if terminal_width == 0 {
        return 0;
    }
    let content_width = picker
        .candidates
        .iter()
        .map(|candidate| display_width(&candidate.label))
        .chain(std::iter::once(
            display_width(&picker.query).saturating_add(8),
        ))
        .max()
        .unwrap_or(32)
        .min(usize::from(u16::MAX)) as u16;
    content_width
        .saturating_add(4)
        .clamp(36.min(terminal_width), 72.min(terminal_width))
}

fn branch_picker_height(visible_rows: usize, terminal_height: u16) -> u16 {
    if terminal_height == 0 {
        return 0;
    }
    let desired = visible_rows.saturating_add(4).min(usize::from(u16::MAX)) as u16;
    desired.clamp(4.min(terminal_height), terminal_height)
}

fn branch_picker_rect(anchor: Rect, width: u16, height: u16, area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect {
            x: area.x,
            y: area.y,
            width: 0,
            height: 0,
        };
    }
    let width = width.min(area.width);
    let height = height.min(area.height);
    if width == 0 || height == 0 {
        return Rect {
            x: area.x,
            y: area.y,
            width,
            height,
        };
    }
    let max_x = area.x.saturating_add(area.width.saturating_sub(width));
    let max_y = area.y.saturating_add(area.height.saturating_sub(height));
    let x = anchor.x.clamp(area.x, max_x);
    let y = anchor.y.saturating_sub(height).max(area.y).min(max_y);
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn branch_picker_status_line(
    discovery_error: Option<&str>,
    block_reason: Option<&str>,
    no_matches: bool,
    palette: ThemePalette,
) -> Line<'static> {
    if let Some(error) = discovery_error {
        Line::from(Span::styled(
            error.to_owned(),
            Style::default().fg(palette.error),
        ))
    } else if let Some(reason) = block_reason {
        Line::from(Span::styled(
            format!("blocked: {reason}"),
            Style::default().fg(palette.warning),
        ))
    } else if no_matches {
        Line::from(Span::styled(
            "No branches found",
            Style::default().fg(palette.muted),
        ))
    } else {
        Line::from(Span::styled(
            "local and remote-tracking refs",
            Style::default().fg(palette.muted),
        ))
    }
}
