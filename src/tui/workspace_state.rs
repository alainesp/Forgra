use super::*;

mod ids;
mod panes;
mod paths;
mod tabs;

use ids::{
    focus_pane_id, git_panel_focus_id, parse_focus_pane_id, parse_git_panel_focus_id,
    parse_side_panel_id, side_panel_id,
};
use panes::{
    PaneRestore, append_unreferenced_tabs_to_first_pane, insert_tab_first_in_first_pane,
    workspace_pane_node,
};
use paths::{path_for_state, path_from_state};
use tabs::{main_tab_from_state, restored_main_view, workspace_tab_state};

pub(super) const TUI_STATE_SCROLL_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum TuiStateDirty {
    #[default]
    Clean,
    Debounced(Instant),
    Immediate,
}

pub(super) struct RestoredWorkspace {
    pub(super) tabs: Vec<MainTab>,
    pub(super) active_tab: usize,
    pub(super) next_tab_id: u64,
    pub(super) pane_tree: PaneNode,
    pub(super) active_pane_id: u64,
    pub(super) next_pane_id: u64,
    pub(super) main_view: MainView,
}

pub(in crate::tui) fn validate_tui_state_shape(state: &TuiState) -> Result<()> {
    validate_optional_id(
        state.active_side_panel.as_deref(),
        parse_side_panel_id,
        "active_side_panel",
    )?;
    validate_optional_id(
        state.focus_pane.as_deref(),
        parse_focus_pane_id,
        "focus_pane",
    )?;
    validate_optional_id(
        state.git_panel_focus.as_deref(),
        parse_git_panel_focus_id,
        "git_panel_focus",
    )?;
    for tab in &state.tabs {
        validate_workspace_tab_state(tab)?;
    }
    if let Some(pane_tree) = &state.pane_tree {
        validate_workspace_pane_node(pane_tree)?;
    }
    Ok(())
}

fn validate_optional_id<T>(
    value: Option<&str>,
    parse: impl Fn(&str) -> Option<T>,
    field: &str,
) -> Result<()> {
    if let Some(value) = value
        && parse(value).is_none()
    {
        bail!("unknown TUI workspace {field} identifier '{value}'");
    }
    Ok(())
}

fn validate_workspace_tab_state(tab: &WorkspaceTabState) -> Result<()> {
    match &tab.kind {
        WorkspaceTabKindState::Core { view } => {
            validate_optional_id(Some(view), ids::parse_main_view_id, "core view")?;
        }
        WorkspaceTabKindState::File { view_mode, .. } => {
            validate_optional_id(
                view_mode.as_deref(),
                ids::parse_file_view_mode_id,
                "file view_mode",
            )?;
        }
        WorkspaceTabKindState::Chat { .. }
        | WorkspaceTabKindState::Ask { .. }
        | WorkspaceTabKindState::BacklogDetail { .. } => {}
        WorkspaceTabKindState::GitDiff {
            target,
            layout_mode,
            ..
        } => {
            if GitDiffLayoutMode::from_id(layout_mode).is_none() {
                bail!("unknown TUI workspace Git diff layout_mode '{layout_mode}'");
            }
            match target {
                WorkspaceGitDiffTargetState::Worktree { status, .. } => {
                    validate_optional_id(
                        Some(status),
                        ids::parse_git_file_status_id,
                        "Git diff status",
                    )?;
                }
                WorkspaceGitDiffTargetState::CommitFile { status, .. } => {
                    validate_optional_id(
                        Some(status),
                        ids::parse_git_commit_file_status_id,
                        "Git commit diff status",
                    )?;
                }
            }
        }
        WorkspaceTabKindState::UiPreview { zoom, .. } => {
            if let Some(zoom) = zoom
                && UiPreviewZoom::from_id(zoom).is_none()
            {
                bail!("unknown TUI workspace UI preview zoom '{zoom}'");
            }
        }
        WorkspaceTabKindState::Task { output_focus, .. } => {
            validate_optional_id(
                output_focus.as_deref(),
                ids::parse_task_output_focus_id,
                "task output_focus",
            )?;
        }
    }
    Ok(())
}

fn validate_workspace_pane_node(node: &WorkspacePaneNode) -> Result<()> {
    match node {
        WorkspacePaneNode::Leaf { .. } => Ok(()),
        WorkspacePaneNode::Split {
            axis,
            first,
            second,
        } => {
            validate_optional_id(Some(axis), ids::parse_pane_axis_id, "pane axis")?;
            validate_workspace_pane_node(first)?;
            validate_workspace_pane_node(second)
        }
    }
}

struct WorkspaceRestoreContext<'a> {
    base_dir: &'a Utf8Path,
    state_dir: &'a Utf8Path,
    git_base_dir: &'a Utf8Path,
    recent_tasks: &'a [RecentTask],
    backlog_items: &'a [BacklogItem],
}

pub(super) fn capture_tui_state(app: &TuiApp) -> TuiState {
    let tabs = app
        .tabs
        .iter()
        .filter_map(|tab| workspace_tab_state(tab, app))
        .collect::<Vec<_>>();
    let durable_tab_ids = tabs.iter().map(|tab| tab.id).collect::<BTreeSet<_>>();
    TuiState {
        side_panel_visible: Some(app.side_panel_visible),
        side_panel_override: app.side_panel_override,
        side_panel_auto_hidden: Some(app.side_panel_auto_hidden()),
        active_side_panel: Some(side_panel_id(app.active_side_panel).to_owned()),
        side_panel_width: Some(app.side_panel_width),
        focus_pane: Some(focus_pane_id(app.focus_pane).to_owned()),
        active_pane_id: Some(app.active_pane_id),
        active_tab_id: app.active_tab_id(),
        next_tab_id: Some(app.next_tab_id),
        next_pane_id: Some(app.next_pane_id),
        explorer_expanded_paths: app
            .explorer
            .expanded
            .iter()
            .filter(|path| path.starts_with(&app.explorer.root))
            .map(|path| path_for_state(path, &app.state_dir))
            .collect(),
        explorer_selected_path: app
            .explorer
            .selected_row()
            .map(|row| path_for_state(&row.path, &app.state_dir)),
        explorer_selected_row: Some(app.explorer.selected),
        git_panel_focus: Some(git_panel_focus_id(app.git_panel_focus).to_owned()),
        git_selected_line: app.saved_git_line(),
        git_history_selected_line: Some(app.git_history_selected_line),
        history_selection: app
            .history_restore
            .clone()
            .or_else(|| app.history_selection()),
        git_history_scroll: Some(app.git_history_scroll),
        git_history_expanded_commit: app.git_history_expanded_commit.clone(),
        git_history_height_percent: Some(app.git_history_height_percent),
        charts: app.charts.filters.clone(),
        backlog_selected_line: Some(app.backlog_selected_line),
        backlog_scroll: Some(app.backlog_scroll),
        tabs,
        pane_tree: workspace_pane_node(&app.pane_tree, &durable_tab_ids),
        prompt_history: app
            .chat_composer
            .as_ref()
            .map_or(&app.composer, |(_, global)| global)
            .prompt_history
            .clone(),
    }
}

pub(super) fn restore_side_panel(ui_state: &TuiState) -> SidePanel {
    ui_state
        .active_side_panel
        .as_deref()
        .and_then(parse_side_panel_id)
        .unwrap_or(SidePanel::Explorer)
}

pub(super) fn restore_focus_pane(ui_state: &TuiState) -> FocusPane {
    ui_state
        .focus_pane
        .as_deref()
        .and_then(parse_focus_pane_id)
        .unwrap_or(FocusPane::Composer)
}

pub(super) fn restore_git_panel_focus(ui_state: &TuiState) -> GitPanelFocus {
    ui_state
        .git_panel_focus
        .as_deref()
        .and_then(parse_git_panel_focus_id)
        .unwrap_or(GitPanelFocus::Status)
}

pub(super) fn apply_explorer_workspace_state(
    explorer: &mut ExplorerState,
    ui_state: &TuiState,
    state_dir: &Utf8Path,
) {
    let mut expanded = BTreeSet::new();
    expanded.insert(explorer.root.clone());
    for path in ui_state
        .explorer_expanded_paths
        .iter()
        .filter_map(|path| path_from_state(path, state_dir))
    {
        if path.starts_with(&explorer.root) {
            expanded.insert(path);
        }
    }
    explorer.expanded = expanded;
}

pub(super) fn apply_explorer_selection_workspace_state(
    explorer: &mut ExplorerState,
    ui_state: &TuiState,
    state_dir: &Utf8Path,
) {
    if let Some(selected_path) = ui_state
        .explorer_selected_path
        .as_deref()
        .and_then(|path| path_from_state(path, state_dir))
        .filter(|path| path.starts_with(&explorer.root))
    {
        explorer.pending_selected_path = Some(selected_path.clone());
        if let Some(index) = explorer
            .rows
            .iter()
            .position(|row| row.path == selected_path)
        {
            explorer.selected = index;
            explorer.pending_selected_path = None;
            return;
        }
    }
    if let Some(selected) = ui_state.explorer_selected_row {
        explorer.selected = selected.min(explorer.rows.len().saturating_sub(1));
    }
}

impl TuiApp {
    pub(super) fn restore_layout(&mut self, state: &TuiState) {
        let mut chats = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for saved in &state.tabs {
            if saved.id == 0 || !seen.insert(saved.id) {
                continue;
            }
            let (result, viewport) = match saved.kind {
                WorkspaceTabKindState::Chat {
                    session_id,
                    scroll,
                    follow_tail,
                    section,
                } => (
                    self.restore_standalone(session_id, saved.id),
                    (scroll, follow_tail, section),
                ),
                WorkspaceTabKindState::Ask {
                    task_id,
                    sequence,
                    scroll,
                    follow_tail,
                    section,
                } => {
                    let key = AskKey {
                        task: task_id,
                        sequence,
                    };
                    if self
                        .interactive_sessions
                        .iter()
                        .any(|r| r.ask.as_ref().is_some_and(|a| a.key == key))
                    {
                        continue;
                    }
                    (
                        self.restore_ask_tab(key, saved.id),
                        (scroll, follow_tail, section),
                    )
                }
                _ => continue,
            };
            if let Ok(mut tab) = result {
                let (scroll, follow_tail, section) = viewport;
                tab.follow_tail = follow_tail;
                tab.scroll = if follow_tail { 0 } else { scroll };
                if !follow_tail && let Some(section) = section {
                    self.transcript_fold_states
                        .entry(saved.id)
                        .or_default()
                        .section = Some(section);
                }
                // Gate submission even before the runtime installs its sender.
                tab.restoring_history = true;
                tab.history_request = Some((Uuid::new_v4(), tab.semantic_transcript_version));
                chats.insert(
                    saved.id,
                    MainTab::new(saved.id, MainTabKind::CodexSession(Box::new(tab))),
                );
            }
        }
        let layout = restore_workspace_state(
            state,
            &self.base_dir,
            &self.state_dir,
            self.git_base_dir(),
            &self.recent_tasks,
            &self.backlog_items,
            chats,
        );
        self.tabs = layout.tabs;
        self.active_tab = layout.active_tab;
        self.next_tab_id = layout.next_tab_id;
        self.pane_tree = layout.pane_tree;
        self.active_pane_id = layout.active_pane_id;
        self.next_pane_id = layout.next_pane_id;
        self.main_view = layout.main_view;
    }

    fn restore_standalone(&mut self, id: Uuid, tab_id: u64) -> Result<CodexSessionTab> {
        anyhow::ensure!(!self.interactive_sessions.iter().any(|r| r.id == id));
        let path = interactive_session_metadata_path(&self.state_dir, id);
        let roots = crate::path_containment::ContainmentRoots::from_existing_dirs([(
            self.state_dir.as_path(),
            "workspace",
        )])?;
        roots.resolve_existing_file(&self.state_dir, &path, "session metadata")?;
        let record = interactive_sessions::read_interactive_session(&path)?;
        anyhow::ensure!(!record.empty_review);
        self.build_saved_chat(&record, tab_id, true)
    }
}

pub(super) fn restore_workspace_state(
    ui_state: &TuiState,
    base_dir: &Utf8Path,
    state_dir: &Utf8Path,
    git_base_dir: &Utf8Path,
    recent_tasks: &[RecentTask],
    backlog_items: &[BacklogItem],
    mut chats: BTreeMap<u64, MainTab>,
) -> RestoredWorkspace {
    let context = WorkspaceRestoreContext {
        base_dir,
        state_dir,
        git_base_dir,
        recent_tasks,
        backlog_items,
    };
    let mut tabs = Vec::new();
    let mut seen_tab_ids = BTreeSet::new();
    let mut dashboard_seen = false;
    for saved in &ui_state.tabs {
        if saved.id == 0 || !seen_tab_ids.insert(saved.id) {
            continue;
        }
        let Some(tab) = chats
            .remove(&saved.id)
            .or_else(|| main_tab_from_state(saved, &context))
        else {
            continue;
        };
        if matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)) {
            if dashboard_seen {
                continue;
            }
            dashboard_seen = true;
        }
        tabs.push(tab);
    }

    let valid_tab_ids = tabs.iter().map(|tab| tab.id).collect::<BTreeSet<_>>();
    let tab_ids = tabs.iter().map(|tab| tab.id).collect::<Vec<_>>();
    let mut pane_restore = PaneRestore::new(&valid_tab_ids, ui_state);
    let mut pane_tree = pane_restore.restore(ui_state.pane_tree.as_ref(), &tab_ids);
    let mut max_pane_id = pane_restore.max_pane_id();

    append_unreferenced_tabs_to_first_pane(&mut pane_tree, &tab_ids);

    if !dashboard_seen {
        let dashboard_id = next_available_tab_id(&tabs, ui_state.next_tab_id);
        tabs.insert(
            0,
            MainTab::new(dashboard_id, MainTabKind::Core(MainView::Dashboard)),
        );
        insert_tab_first_in_first_pane(&mut pane_tree, dashboard_id);
    }

    if tabs.is_empty() {
        tabs.push(MainTab::new(1, MainTabKind::Core(MainView::Dashboard)));
        pane_tree = PaneRestore::fallback_pane_tree(&[1], ui_state);
        max_pane_id = 1;
    }

    let active_pane_id = ui_state
        .active_pane_id
        .filter(|pane_id| pane_tree.contains_pane(*pane_id))
        .or_else(|| {
            ui_state
                .active_tab_id
                .and_then(|tab_id| pane_tree.pane_for_tab(tab_id))
        })
        .unwrap_or_else(|| pane_tree.first_leaf_id());
    let active_tab = pane_tree
        .tab_id_for_pane(active_pane_id)
        .and_then(|tab_id| tabs.iter().position(|tab| tab.id == tab_id))
        .unwrap_or(0);
    let max_tab_id = tabs.iter().map(|tab| tab.id).max().unwrap_or(1);
    let next_tab_id = ui_state.next_tab_id.unwrap_or(max_tab_id.saturating_add(1));
    let next_tab_id = next_tab_id.max(max_tab_id.saturating_add(1));
    let next_pane_id = ui_state
        .next_pane_id
        .unwrap_or(max_pane_id.saturating_add(1))
        .max(max_pane_id.saturating_add(1));
    let main_view = restored_main_view(&tabs, active_tab);

    RestoredWorkspace {
        tabs,
        active_tab,
        next_tab_id,
        pane_tree,
        active_pane_id,
        next_pane_id,
        main_view,
    }
}

fn next_available_tab_id(tabs: &[MainTab], preferred: Option<u64>) -> u64 {
    let used = tabs.iter().map(|tab| tab.id).collect::<BTreeSet<_>>();
    let mut next = preferred.unwrap_or(1).max(1);
    while used.contains(&next) {
        next = next.saturating_add(1);
    }
    next
}

// One pending value per file. A wakeup already queued covers any newer value.
#[derive(Default)]
struct PendingWrites {
    notifications: Option<notifications::State>,
    layout: Option<TuiState>,
    limits: Option<UsageLimitEstimateSnapshot>,
    provider_health: Option<ProviderHealthDocument>,
}

enum WriteAck {
    Notifications(Result<(), String>),
    Layout(Result<Box<TuiState>, String>),
    Limits(Result<(), String>),
    ProviderHealth(Result<(), String>),
}

pub(super) struct WorkspaceWriter {
    pending: std::sync::Arc<std::sync::Mutex<PendingWrites>>,
    wake: Option<std::sync::mpsc::SyncSender<()>>,
    replies: std::sync::mpsc::Receiver<WriteAck>,
    worker: Option<std::thread::JoinHandle<()>>,
    submitted: Option<TuiState>,
}

impl WorkspaceWriter {
    pub(super) fn start(base: Utf8PathBuf) -> Self {
        let pending = std::sync::Arc::new(std::sync::Mutex::new(PendingWrites::default()));
        let queue = pending.clone();
        let (wake, requests) = std::sync::mpsc::sync_channel(1);
        let (tx, replies) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            while requests.recv().is_ok() {
                let batch = std::mem::take(&mut *queue.lock().unwrap());
                if let Some(state) = batch.notifications {
                    let result = write_json(notifications::path(&base), &state)
                        .map_err(|e| format!("Dashboard notification save failed: {e:#}"));
                    let _ = tx.send(WriteAck::Notifications(result));
                }
                if let Some(layout) = batch.layout {
                    let result = save_tui_state(&base, layout.clone())
                        .map(|()| Box::new(layout))
                        .map_err(|error| format!("TUI state save failed: {error:#}"));
                    let _ = tx.send(WriteAck::Layout(result));
                }
                if let Some(limits) = batch.limits {
                    let result =
                        save_usage_limit_estimate_snapshot(&base, &limits).map_err(|error| {
                            format!("Usage-limit estimate cache save failed: {error:#}")
                        });
                    let _ = tx.send(WriteAck::Limits(result));
                }
                if let Some(health) = batch.provider_health {
                    let result = write_json(provider_health::path(&base), &health)
                        .map_err(|e| format!("Provider health save failed: {e:#}"));
                    let _ = tx.send(WriteAck::ProviderHealth(result));
                }
                super::terminal::wake_active_event_loop();
            }
        });
        Self {
            pending,
            wake: Some(wake),
            replies,
            worker: Some(worker),
            submitted: None,
        }
    }

    pub(super) fn submit(&mut self, layout: TuiState) {
        self.submitted = Some(layout.clone());
        self.pending.lock().unwrap().layout = Some(layout);
        let _ = self.wake.as_ref().unwrap().try_send(());
    }

    pub(super) fn limits(&self, limits: UsageLimitEstimateSnapshot) {
        self.pending.lock().unwrap().limits = Some(limits);
        let _ = self.wake.as_ref().unwrap().try_send(());
    }

    pub(super) fn notifications(&self, state: notifications::State) {
        self.pending.lock().unwrap().notifications = Some(state);
        let _ = self.wake.as_ref().unwrap().try_send(());
    }

    pub(super) fn provider_health(&self, document: ProviderHealthDocument) {
        self.pending.lock().unwrap().provider_health = Some(document);
        let _ = self.wake.as_ref().unwrap().try_send(());
    }

    fn join(&mut self) -> Result<()> {
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow!("Workspace writer stopped unexpectedly"))?;
        }
        Ok(())
    }
}

impl Drop for WorkspaceWriter {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

impl TuiApp {
    pub(super) fn mark_tui_state_dirty_debounced(&mut self, now: Instant) {
        if !matches!(self.tui_state_dirty, TuiStateDirty::Immediate) {
            self.tui_state_dirty = TuiStateDirty::Debounced(now + TUI_STATE_SCROLL_DEBOUNCE);
        }
    }

    pub(super) fn mark_tui_state_dirty_immediate(&mut self) {
        self.tui_state_dirty = TuiStateDirty::Immediate;
    }

    pub(super) fn tui_state_debounce_deadline(&self) -> Option<Instant> {
        match self.tui_state_dirty {
            TuiStateDirty::Debounced(deadline) => Some(deadline),
            TuiStateDirty::Clean | TuiStateDirty::Immediate => None,
        }
    }

    pub(super) fn service_tui_state_persistence(&mut self, now: Instant) -> bool {
        match self.tui_state_dirty {
            TuiStateDirty::Clean => false,
            TuiStateDirty::Debounced(deadline) if now < deadline => false,
            TuiStateDirty::Debounced(_) | TuiStateDirty::Immediate => {
                self.tui_state_dirty = TuiStateDirty::Clean;
                self.persist_tui_state_if_changed();
                true
            }
        }
    }

    pub(super) fn flush_pending_tui_state(&mut self) {
        if matches!(self.tui_state_dirty, TuiStateDirty::Debounced(_)) {
            self.tui_state_dirty = TuiStateDirty::Immediate;
        }
        if matches!(self.tui_state_dirty, TuiStateDirty::Immediate) {
            self.tui_state_dirty = TuiStateDirty::Clean;
            self.persist_tui_state_if_changed();
        }
    }

    pub(super) fn latest_layout(&self) -> Option<&TuiState> {
        self.writer
            .as_ref()
            .and_then(|writer| writer.submitted.as_ref())
            .or(self.last_tui_state_snapshot.as_ref())
    }

    pub(super) fn poll_workspace_writer(&mut self) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        for reply in writer.replies.try_iter() {
            match reply {
                WriteAck::Notifications(result) => self.notifications.warning = result.err(),
                WriteAck::Layout(Ok(layout)) => {
                    self.last_tui_state_snapshot = Some(*layout);
                    self.ui_state_warning = None;
                }
                WriteAck::Layout(Err(error)) => {
                    writer.submitted = None;
                    self.ui_state_warning = Some(error);
                }
                WriteAck::Limits(Err(error)) => self.harness_limits_warning = Some(error),
                WriteAck::Limits(Ok(())) => {}
                WriteAck::ProviderHealth(result) => {
                    self.provider_health.warning = result.err();
                }
            }
        }
        self.reconcile_dismissed_warnings();
    }

    pub(super) fn flush_workspace_writer(&mut self) -> Result<()> {
        self.flush_pending_tui_state();
        if let Some(writer) = self.writer.as_mut() {
            writer.join()?;
            self.poll_workspace_writer();
            self.writer = None;
            if let Some(error) = &self.notifications.warning
                && error.starts_with("Dashboard notification save failed")
            {
                bail!("{error}");
            }
            if let Some(error) = &self.ui_state_warning
                && error.starts_with("TUI state save failed")
            {
                bail!("{error}");
            }
        }
        Ok(())
    }
}
