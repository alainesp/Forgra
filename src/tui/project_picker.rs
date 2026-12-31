use super::*;

pub(super) const MAX_PROJECT_PICKER_ROWS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProjectRow {
    pub(super) path: Utf8PathBuf,
    pub(super) name: String,
    pub(super) identity: Utf8PathBuf,
    pub(super) exists: bool,
    pub(super) is_directory: bool,
    pub(super) workspace_owner: Option<Utf8PathBuf>,
    pub(super) omitted: bool,
    pub(super) disabled_reason: Option<String>,
}

impl ProjectRow {
    pub(super) fn enabled(&self) -> bool {
        !self.omitted && self.disabled_reason.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProjectLaunchTarget {
    pub(super) path: Utf8PathBuf,
    pub(super) name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProjectLaunchOutcome {
    Opened(ProjectLaunchTarget),
    Failed {
        target: ProjectLaunchTarget,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProjectPickerState {
    pub(super) anchor: Rect,
    pub(super) query: String,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) feedback: Option<String>,
}

impl ProjectPickerState {
    fn new(anchor: Rect) -> Self {
        Self {
            anchor,
            query: String::new(),
            selected: 0,
            scroll: 0,
            feedback: None,
        }
    }

    pub(super) fn matching_indices(&self, rows: &[ProjectRow]) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        rows.iter()
            .enumerate()
            .filter_map(|(index, row)| {
                if !row.enabled() {
                    return None;
                }
                (query.is_empty()
                    || row.name.to_lowercase().contains(query.as_str())
                    || row.path.as_str().to_lowercase().contains(query.as_str()))
                .then_some(index)
            })
            .collect()
    }

    pub(super) fn clamp_for_filter(&mut self, rows: &[ProjectRow]) {
        self.clamp_selection(self.matching_indices(rows).len());
    }

    fn clamp_selection(&mut self, len: usize) {
        let last = len.saturating_sub(1);
        self.selected = self.selected.min(last);
        self.scroll = self.scroll.min(last);
    }

    fn clamp_scroll(&mut self, len: usize, visible_rows: usize) {
        if len == 0 || visible_rows == 0 {
            self.scroll = 0;
            return;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(visible_rows) {
            self.scroll = self.selected.saturating_sub(visible_rows - 1);
        }
        self.scroll = self.scroll.min(len.saturating_sub(visible_rows));
    }

    fn move_selection(&mut self, rows: &[ProjectRow], delta: isize) {
        let len = self.matching_indices(rows).len();
        self.selected = move_index(self.selected, len, delta);
    }

    fn restore_selection(&mut self, rows: &[ProjectRow], selected_path: Option<&Utf8Path>) {
        let matches = self.matching_indices(rows);
        if let Some(path) = selected_path
            && let Some(position) = matches
                .iter()
                .position(|index| rows.get(*index).is_some_and(|row| row.path == path))
        {
            self.selected = position;
            return;
        }
        self.clamp_for_filter(rows);
    }
}

pub(super) fn project_folder_name(path: &Utf8Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .map_or_else(|| path.as_str().to_owned(), str::to_owned)
}

fn project_path_identity(path: &Utf8Path) -> Result<Utf8PathBuf> {
    let canonical =
        fs::canonicalize(path.as_std_path()).with_context(|| format!("resolving {}", path))?;
    let canonical = Utf8PathBuf::from_path_buf(canonical)
        .map_err(|path| anyhow!("canonical path is not valid UTF-8: {}", path.display()))?;
    crate::runtime_config::projects::normalize_absolute_path(&canonical)
}

fn project_path_identity_or_normalized(path: &Utf8Path) -> Utf8PathBuf {
    project_path_identity(path).unwrap_or_else(|_| path.to_path_buf())
}

fn short_worker_error(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > 120 {
        format!("{}...", text.chars().take(117).collect::<String>())
    } else {
        text
    }
}

/// Annotate stored project paths in a blocking worker. Each row records its
/// normalized identity, resolved Forgra workspace owner and disabled reason.
pub(super) fn annotate_projects(
    paths: Vec<Utf8PathBuf>,
    current_state_dir: &Utf8Path,
    current_startup: &Utf8Path,
) -> Vec<ProjectRow> {
    let current_identity = project_path_identity_or_normalized(current_state_dir);
    let current_startup_identity = project_path_identity_or_normalized(current_startup);
    paths
        .into_iter()
        .map(|path| {
            let name = project_folder_name(&path);
            let metadata = fs::metadata(path.as_std_path());
            let (exists, is_directory, metadata_error) = match metadata {
                Ok(metadata) => (true, metadata.is_dir(), None),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (false, false, None),
                Err(error) => (false, false, Some(error.to_string())),
            };
            let identity = if exists {
                project_path_identity(&path).unwrap_or_else(|_| path.clone())
            } else {
                path.clone()
            };
            if let Some(error) = metadata_error {
                return ProjectRow {
                    path,
                    name,
                    identity,
                    exists: false,
                    is_directory: false,
                    workspace_owner: None,
                    omitted: false,
                    disabled_reason: Some(format!("cannot inspect folder: {error}")),
                };
            }
            if !exists {
                return ProjectRow {
                    path,
                    name,
                    identity,
                    exists: false,
                    is_directory: false,
                    workspace_owner: None,
                    omitted: false,
                    disabled_reason: Some("missing".to_owned()),
                };
            }
            if !is_directory {
                return ProjectRow {
                    path,
                    name,
                    identity,
                    exists: true,
                    is_directory: false,
                    workspace_owner: None,
                    omitted: false,
                    disabled_reason: Some("not a folder".to_owned()),
                };
            }
            let exact_current =
                identity == current_identity || identity == current_startup_identity;
            match crate::git::discover_forgra_state_root(&path) {
                Ok(Some(owner)) => {
                    let owner_identity = project_path_identity(&owner).unwrap_or(owner);
                    let omitted = exact_current || owner_identity == current_identity;
                    ProjectRow {
                        path,
                        name,
                        identity,
                        exists: true,
                        is_directory: true,
                        workspace_owner: Some(owner_identity),
                        omitted,
                        disabled_reason: None,
                    }
                }
                Ok(None) => {
                    let omitted = exact_current || identity == current_identity;
                    ProjectRow {
                        path,
                        name,
                        identity: identity.clone(),
                        exists: true,
                        is_directory: true,
                        workspace_owner: Some(identity),
                        omitted,
                        disabled_reason: None,
                    }
                }
                Err(error) => {
                    if exact_current {
                        ProjectRow {
                            path,
                            name,
                            identity,
                            exists: true,
                            is_directory: true,
                            workspace_owner: None,
                            omitted: true,
                            disabled_reason: None,
                        }
                    } else {
                        ProjectRow {
                            path,
                            name,
                            identity,
                            exists: true,
                            is_directory: true,
                            workspace_owner: None,
                            omitted: false,
                            disabled_reason: Some(format!(
                                "workspace discovery failed: {}",
                                short_worker_error(&error)
                            )),
                        }
                    }
                }
            }
        })
        .collect()
}

/// Revalidate a launch target in the launch worker before spawning.
pub(super) fn validate_project_launch_target(
    target: &Utf8Path,
    current_state_dir: &Utf8Path,
    current_startup: &Utf8Path,
) -> Result<()> {
    let metadata = fs::metadata(target.as_std_path())
        .with_context(|| format!("project folder '{}' is unavailable", target))?;
    anyhow::ensure!(
        metadata.is_dir(),
        "project path '{}' is not a folder",
        target
    );
    let identity = project_path_identity(target)?;
    let current_identity = project_path_identity_or_normalized(current_state_dir);
    let current_startup_identity = project_path_identity_or_normalized(current_startup);
    anyhow::ensure!(
        identity != current_identity && identity != current_startup_identity,
        "project '{}' belongs to the current workspace",
        target
    );
    match crate::git::discover_forgra_state_root(target) {
        Ok(Some(owner)) => {
            let owner_identity = project_path_identity(&owner).unwrap_or(owner);
            anyhow::ensure!(
                owner_identity != current_identity && owner_identity != current_startup_identity,
                "project '{}' belongs to the current workspace",
                target
            );
        }
        Ok(None) => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("verifying workspace ownership for '{}'", target));
        }
    }
    Ok(())
}

pub(super) fn spawn_project_work<T, F, M>(
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    work: F,
    message: M,
) where
    T: Send + 'static,
    F: FnOnce() -> std::result::Result<T, String> + Send + 'static,
    M: FnOnce(std::result::Result<T, String>) -> TuiMessage + Send + 'static,
{
    let tx = app_tx.clone();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let result = match tokio::task::spawn_blocking(work).await {
                Ok(result) => result,
                Err(error) => Err(format!("background project task failed: {error}")),
            };
            let _ = tx.send(message(result));
        });
    } else {
        thread::spawn(move || {
            let result = work();
            let _ = tx.send(message(result));
        });
    }
}

impl TuiApp {
    pub(super) fn start_project_registration(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if self.project_registration_started {
            return false;
        }
        let Some(path) = self.project_registry_path.clone() else {
            return false;
        };
        self.project_registration_started = true;
        self.project_generation = self.project_generation.wrapping_add(1);
        let generation = self.project_generation;
        self.project_registry_refresh_pending = true;
        self.project_registry_refresh_queued = false;
        if self.project_snapshot.is_empty() {
            self.project_loaded = false;
        }
        let startup = self.base_dir.clone();
        let state_dir = self.state_dir.clone();
        spawn_project_work(
            app_tx,
            move || {
                let registration = crate::runtime_config::projects::register(&path, &startup)
                    .map_err(|error| format!("{error:#}"))?;
                Ok(annotate_projects(
                    registration.projects,
                    &state_dir,
                    &startup,
                ))
            },
            move |result| TuiMessage::Project(TuiProjectMessage::Registered { generation, result }),
        );
        true
    }

    pub(super) fn start_project_registry_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(path) = self.project_registry_path.clone() else {
            return false;
        };
        if self.project_registry_refresh_pending {
            self.project_registry_refresh_queued = true;
            return true;
        }
        self.project_generation = self.project_generation.wrapping_add(1);
        let generation = self.project_generation;
        self.project_registry_refresh_pending = true;
        self.project_registry_refresh_queued = false;
        let startup = self.base_dir.clone();
        let state_dir = self.state_dir.clone();
        spawn_project_work(
            app_tx,
            move || {
                let projects = crate::runtime_config::projects::load(&path)
                    .map_err(|error| format!("{error:#}"))?;
                Ok(annotate_projects(projects, &state_dir, &startup))
            },
            move |result| TuiMessage::Project(TuiProjectMessage::Refreshed { generation, result }),
        );
        true
    }

    pub(super) fn handle_project_message(
        &mut self,
        message: TuiProjectMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiProjectMessage::Registered { generation, result } => {
                self.apply_project_result(generation, result, "registration", app_tx)
            }
            TuiProjectMessage::Refreshed { generation, result } => {
                self.apply_project_result(generation, result, "refresh", app_tx)
            }
            TuiProjectMessage::LaunchFinished { target, result } => {
                self.handle_project_launch_finished(target, result);
            }
        }
    }

    fn apply_project_result(
        &mut self,
        generation: u64,
        result: std::result::Result<Vec<ProjectRow>, String>,
        kind: &str,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        if generation != self.project_generation {
            return;
        }
        self.project_registry_refresh_pending = false;
        self.project_loaded = true;
        match result {
            Ok(rows) => {
                let selected_path = self.selected_project_path();
                self.project_snapshot = rows;
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.restore_selection(&self.project_snapshot, selected_path.as_deref());
                }
                self.project_registry_warning = None;
            }
            Err(error) => {
                self.project_registry_warning =
                    Some(format!("Project registry {kind} failed: {error}"));
            }
        }
        if self.project_registry_refresh_queued {
            self.project_registry_refresh_queued = false;
            if let Some(app_tx) = app_tx {
                self.start_project_registry_refresh(app_tx);
            }
        }
    }

    fn selected_project_path(&self) -> Option<Utf8PathBuf> {
        let picker = self.project_picker.as_ref()?;
        let indices = picker.matching_indices(&self.project_snapshot);
        let index = *indices.get(picker.selected)?;
        self.project_snapshot.get(index).map(|row| row.path.clone())
    }

    fn handle_project_launch_finished(
        &mut self,
        target: ProjectLaunchTarget,
        result: std::result::Result<(), String>,
    ) {
        self.project_launch_pending = None;
        match result {
            Ok(()) => {
                self.project_launch_outcome = Some(ProjectLaunchOutcome::Opened(target.clone()));
                self.project_picker = None;
                self.status_message = Some(format!("opened {}", target.name));
            }
            Err(error) => {
                self.project_launch_outcome = Some(ProjectLaunchOutcome::Failed {
                    target: target.clone(),
                    error: error.clone(),
                });
                let message = if is_mac_launch_error(&error) {
                    format!("{error} (project: {})", target.name)
                } else {
                    format!("Could not open {}: {error}", target.name)
                };
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.feedback = Some(message);
                } else {
                    self.error_message = Some(message);
                }
            }
        }
    }

    pub(super) fn open_project_picker(
        &mut self,
        anchor: Rect,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.clear_transient_overlays();
        self.layout.project_picker_area = None;
        self.layout.project_picker_row_hits.clear();
        self.project_picker = Some(ProjectPickerState::new(anchor));
        self.start_project_registry_refresh(app_tx);
    }

    pub(super) fn handle_project_picker_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        match key.code {
            KeyCode::Esc => self.project_picker = None,
            KeyCode::Up => {
                let rows = &self.project_snapshot;
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.move_selection(rows, -1);
                }
            }
            KeyCode::Down => {
                let rows = &self.project_snapshot;
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.move_selection(rows, 1);
                }
            }
            KeyCode::Backspace => {
                let rows = &self.project_snapshot;
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.query.pop();
                    picker.clamp_for_filter(rows);
                }
            }
            KeyCode::Enter => self.activate_selected_project(app_tx),
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                let rows = &self.project_snapshot;
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.query.push(ch);
                    picker.clamp_for_filter(rows);
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_project_picker_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if self.project_picker.is_none() {
            return false;
        }
        let hit = self
            .layout
            .project_picker_row_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied();
        if let Some(hit) = hit {
            let rows = &self.project_snapshot;
            if let Some(picker) = self.project_picker.as_mut() {
                picker.selected = hit.index;
                picker.clamp_for_filter(rows);
            }
            self.activate_selected_project(app_tx);
            return true;
        }
        if self
            .layout
            .project_picker_area
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            return true;
        }
        self.project_picker = None;
        true
    }

    pub(super) fn handle_project_picker_scroll(&mut self, delta: isize) -> bool {
        let Some(picker) = self.project_picker.as_mut() else {
            return false;
        };
        let rows = &self.project_snapshot;
        picker.move_selection(rows, delta);
        true
    }

    fn activate_selected_project(&mut self, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        if self.project_launch_pending.is_some() {
            return;
        }
        let selected = self.project_picker.as_ref().and_then(|picker| {
            let indices = picker.matching_indices(&self.project_snapshot);
            let index = *indices.get(picker.selected)?;
            self.project_snapshot.get(index).cloned()
        });
        let Some(row) = selected else {
            return;
        };
        let target = ProjectLaunchTarget {
            path: row.path.clone(),
            name: row.name.clone(),
        };
        if let Some(picker) = self.project_picker.as_mut() {
            picker.feedback = None;
        }
        self.error_message = None;
        self.project_launch_pending = Some(target.clone());
        self.project_launch_outcome = None;
        let state_dir = self.state_dir.clone();
        let startup = self.base_dir.clone();
        let launcher = self.project_launcher.clone();
        let worker_target = target.clone();
        spawn_project_work(
            app_tx,
            move || {
                validate_project_launch_target(&worker_target.path, &state_dir, &startup)
                    .map_err(|error| format!("{error:#}"))?;
                launcher
                    .launch(&worker_target.path)
                    .map_err(|error| format!("{error:#}"))
            },
            move |result| TuiMessage::Project(TuiProjectMessage::LaunchFinished { target, result }),
        );
    }

    pub(super) fn render_project_picker(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.layout.project_picker_area = None;
        self.layout.project_picker_row_hits.clear();
        let palette = self.palette;
        let rows = &self.project_snapshot;
        let Some(picker) = self.project_picker.as_mut() else {
            return;
        };
        let matches = picker.matching_indices(rows);
        picker.clamp_selection(matches.len());
        let visible_rows = matches.len().clamp(1, MAX_PROJECT_PICKER_ROWS);
        let title = if picker.query.is_empty() {
            "Projects".to_owned()
        } else {
            format!("Projects ({})", picker.query)
        };
        let feedback = if let Some(target) = &self.project_launch_pending {
            Some((
                format!("opening {} ({})...", target.name, target.path),
                palette.accent,
            ))
        } else {
            picker
                .feedback
                .as_ref()
                .or(self.project_registry_warning.as_ref())
                .map(|message| (message.clone(), palette.error))
        };
        let width = project_picker_width(
            rows,
            &title,
            feedback.as_ref().map_or("", |(text, _)| text),
            area.width,
        );
        let height = visible_rows as u16 + 2;
        let popup = project_picker_rect(picker.anchor, width, height, area);
        self.layout.project_picker_area = Some(popup);
        let inner = inner_panel_rect(popup);
        let mut block = panel_block(title, palette);
        if let Some((text, color)) = feedback {
            block = block.title_bottom(Span::styled(text, Style::default().fg(color)));
        }
        clear_surface(frame, popup, palette);
        frame.render_widget(block, popup);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        if matches.is_empty() {
            let message = if !self.project_loaded {
                "Loading projects..."
            } else if rows.iter().any(ProjectRow::enabled) {
                "No matching projects"
            } else {
                "No available projects"
            };
            frame.render_widget(
                Paragraph::new(message).style(Style::default().fg(palette.muted)),
                inner,
            );
            return;
        }

        let capacity = usize::from(inner.height);
        picker.clamp_scroll(matches.len(), capacity);
        let mut items = Vec::with_capacity(capacity);
        for (offset, &index) in matches
            .iter()
            .skip(picker.scroll)
            .take(capacity)
            .enumerate()
        {
            let row = &rows[index];
            let spans = vec![
                Span::styled(row.name.clone(), Style::default().fg(palette.text)),
                Span::styled(
                    format!("  {}", row.path),
                    Style::default().fg(palette.muted),
                ),
            ];
            items.push(ListItem::new(Line::from(truncate_spans_to_width(
                spans,
                inner.width,
            ))));
            self.layout
                .project_picker_row_hits
                .push(ProjectPickerRowHit {
                    index: picker.scroll + offset,
                    area: Rect {
                        y: inner.y + offset as u16,
                        height: 1,
                        ..inner
                    },
                });
        }
        let mut state = ListState::default();
        state.select(Some(picker.selected - picker.scroll));
        frame.render_stateful_widget(
            List::new(items).highlight_style(palette.selection_style()),
            inner,
            &mut state,
        );
    }
}

fn project_picker_width(
    rows: &[ProjectRow],
    title: &str,
    status_text: &str,
    terminal_width: u16,
) -> u16 {
    if terminal_width == 0 {
        return 0;
    }
    let max_width = terminal_width;
    let min_width = 36.min(max_width);
    let row_width = rows
        .iter()
        .filter(|row| row.enabled())
        .map(|row| {
            display_width(&row.name)
                .saturating_add(2)
                .saturating_add(display_width(row.path.as_str()))
        })
        .max()
        .unwrap_or(0);
    let content_width = row_width
        .max(display_width(title))
        .max(display_width(status_text))
        .min(usize::from(u16::MAX)) as u16;
    content_width.saturating_add(4).clamp(min_width, max_width)
}

fn project_picker_rect(anchor: Rect, width: u16, height: u16, area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect {
            x: area.x,
            y: area.y,
            width: 0,
            height: 0,
        };
    }
    let width = width.min(area.width);
    let mut height = height.min(area.height);
    let available_above = anchor.y.saturating_sub(area.y);
    if available_above >= 3 {
        height = height.min(available_above);
    }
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
