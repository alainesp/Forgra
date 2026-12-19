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
                if row.omitted {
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
        let len = self.matching_indices(rows).len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(len - 1);
            self.scroll = self.scroll.min(len - 1);
        }
    }

    fn clamp_scroll(&mut self, rows: &[ProjectRow], visible_rows: usize) {
        let len = self.matching_indices(rows).len();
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

fn spawn_project_work<T, F, M>(app_tx: &mpsc::UnboundedSender<TuiMessage>, work: F, message: M)
where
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
                if let Some(picker) = self.project_picker.as_mut() {
                    picker.feedback = Some(format!("Could not open {}: {error}", target.name));
                } else {
                    self.error_message = Some(format!("Could not open {}: {error}", target.name));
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
            let message = if !self.project_loaded {
                "projects are still loading"
            } else if self.project_snapshot.iter().any(|row| !row.omitted) {
                "no matching projects"
            } else {
                "no other registered projects"
            };
            if let Some(picker) = self.project_picker.as_mut() {
                picker.feedback = Some(message.to_owned());
            }
            self.error_message = Some(message.to_owned());
            return;
        };
        if let Some(reason) = &row.disabled_reason {
            let message = format!("{} is unavailable: {reason}", row.name);
            if let Some(picker) = self.project_picker.as_mut() {
                picker.feedback = Some(message.clone());
            }
            self.error_message = Some(message);
            return;
        }
        if row.omitted {
            return;
        }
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
        if self.project_picker.is_none() {
            return;
        }
        let palette = self.palette;
        let warning = self.project_registry_warning.clone();
        let launch_pending = self.project_launch_pending.clone();
        let loaded = self.project_loaded;
        let refreshing = self.project_registry_refresh_pending;
        let total_projects = self
            .project_snapshot
            .iter()
            .filter(|row| !row.omitted)
            .count();
        let rows = &self.project_snapshot;
        let Some(picker) = self.project_picker.as_mut() else {
            return;
        };
        picker.clamp_for_filter(rows);
        let matches = picker.matching_indices(rows);
        let visible_rows = matches.len().clamp(1, MAX_PROJECT_PICKER_ROWS);
        let (status_text, status_color) = project_picker_status(ProjectPickerStatus {
            feedback: picker.feedback.as_deref(),
            warning: warning.as_deref(),
            launch_pending: launch_pending.as_ref(),
            loaded,
            refreshing,
            total_projects,
            no_matches: matches.is_empty(),
            palette,
        });
        let width = project_picker_width(picker, rows, &status_text, area.width);
        let height = project_picker_height(visible_rows, area.height);
        let popup = project_picker_rect(picker.anchor, width, height, area);
        self.layout.project_picker_area = Some(popup);
        let inner = inner_panel_rect(popup);
        let row_capacity = inner.height.saturating_sub(2) as usize;
        picker.clamp_scroll(rows, row_capacity);
        let scroll = picker.scroll;
        let selected = picker.selected;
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
                let row = &rows[*index];
                let disabled = row.disabled_reason.is_some();
                let name_style = Style::default().fg(if disabled {
                    palette.muted
                } else {
                    palette.text
                });
                let mut spans = vec![
                    Span::styled(row.name.clone(), name_style),
                    Span::styled(
                        format!("  {}", row.path),
                        Style::default().fg(palette.muted),
                    ),
                ];
                if let Some(reason) = &row.disabled_reason {
                    spans.push(Span::styled(
                        format!("  ({reason})"),
                        Style::default().fg(palette.muted),
                    ));
                }
                ListItem::new(Line::from(truncate_spans_to_width(spans, inner.width)))
            })
            .collect::<Vec<_>>();
        let selected_disabled = matches
            .get(selected)
            .and_then(|index| rows.get(*index))
            .is_some_and(|row| !row.enabled());

        frame.render_widget(Clear, popup);
        frame.render_widget(panel_block("Projects", palette), popup);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let query_line = Line::from(vec![
            Span::styled("Filter: ", Style::default().fg(palette.muted)),
            Span::styled(query, Style::default().fg(palette.text)),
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
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                status_text,
                Style::default().fg(status_color),
            ))),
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
            self.layout
                .project_picker_row_hits
                .push(ProjectPickerRowHit {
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
        let highlight_style = if selected_disabled {
            Style::default().fg(palette.muted)
        } else {
            palette.selection_style()
        };
        frame.render_stateful_widget(
            List::new(items).highlight_style(highlight_style),
            rows_area,
            &mut state,
        );
    }
}

struct ProjectPickerStatus<'a> {
    feedback: Option<&'a str>,
    warning: Option<&'a str>,
    launch_pending: Option<&'a ProjectLaunchTarget>,
    loaded: bool,
    refreshing: bool,
    total_projects: usize,
    no_matches: bool,
    palette: ThemePalette,
}

fn project_picker_status(status: ProjectPickerStatus<'_>) -> (String, Color) {
    let palette = status.palette;
    if let Some(target) = status.launch_pending {
        return (
            format!("opening {} ({})...", target.name, target.path),
            palette.accent,
        );
    }
    if let Some(feedback) = status.feedback {
        return (feedback.to_owned(), palette.error);
    }
    if let Some(warning) = status.warning {
        return (warning.to_owned(), palette.error);
    }
    if !status.loaded {
        return ("Loading projects...".to_owned(), palette.muted);
    }
    if status.total_projects == 0 {
        return ("No other registered projects".to_owned(), palette.muted);
    }
    if status.no_matches {
        return ("No matching projects".to_owned(), palette.muted);
    }
    if status.refreshing {
        return ("Refreshing projects...".to_owned(), palette.muted);
    }
    ("Enter opens in a new terminal".to_owned(), palette.muted)
}

fn project_picker_width(
    picker: &ProjectPickerState,
    rows: &[ProjectRow],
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
        .filter(|row| !row.omitted)
        .map(|row| {
            let mut width = display_width(&row.name)
                .saturating_add(2)
                .saturating_add(display_width(row.path.as_str()));
            if let Some(reason) = &row.disabled_reason {
                width = width
                    .saturating_add(2)
                    .saturating_add(display_width(reason))
                    .saturating_add(2);
            }
            width
        })
        .max()
        .unwrap_or(0);
    let query_width = display_width("Filter: ").saturating_add(display_width(&picker.query));
    let status_width = display_width(status_text);
    let title_width = display_width("Projects");
    let content_width = row_width
        .max(query_width)
        .max(status_width)
        .max(title_width)
        .min(usize::from(u16::MAX)) as u16;
    content_width.saturating_add(4).clamp(min_width, max_width)
}

fn project_picker_height(visible_rows: usize, terminal_height: u16) -> u16 {
    if terminal_height == 0 {
        return 0;
    }
    let desired = visible_rows.saturating_add(4).min(usize::from(u16::MAX)) as u16;
    desired.clamp(4.min(terminal_height), terminal_height)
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
    if available_above >= 4 {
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
