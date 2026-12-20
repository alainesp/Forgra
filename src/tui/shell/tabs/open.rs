use super::*;

#[derive(Debug, Clone, Copy)]
enum TabPlacement {
    ActivePane,
    AutoPanel,
    DashboardPane,
}

impl TuiApp {
    pub(in crate::tui) fn open_core_tab(&mut self, view: MainView) {
        if view != MainView::Settings
            && self.request_prompt_settings_continuation(PromptSettingsContinuation::OpenCore(view))
        {
            return;
        }
        self.clear_transient_tab_pickers();
        if let Some(tab_id) = self.find_tab_in_active_pane(
            |tab| matches!(&tab.kind, MainTabKind::Core(existing) if *existing == view),
        ) {
            self.activate_tab_by_id(tab_id);
        } else {
            self.push_tab(MainTabKind::Core(view));
        }
        self.main_view = view;
        self.focus_pane = FocusPane::Main;
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn open_existing_dashboard_or_create(&mut self) {
        self.clear_transient_tab_pickers();
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
            .map(|tab| tab.id)
        {
            self.activate_tab_by_id(tab_id);
        } else {
            self.push_tab(MainTabKind::Core(MainView::Dashboard));
        }
        self.main_view = MainView::Dashboard;
        self.focus_pane = FocusPane::Main;
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn keep_tab(&mut self, id: u64) {
        if let Some(tab) = self.tab_mut_by_id(id) {
            tab.preview = false;
        }
    }

    pub(in crate::tui) fn activate_document_tab(&mut self, id: u64, mode: TabOpenMode) {
        self.activate_tab_by_id(id);
        if mode == TabOpenMode::Permanent && self.active_tab_id() == Some(id) {
            self.keep_tab(id);
        }
    }

    pub(in crate::tui) fn push_document_tab(&mut self, kind: MainTabKind, mode: TabOpenMode) {
        let preview = mode == TabOpenMode::Preview;
        if preview
            && let Some(old) = self.find_tab_in_active_pane(|tab| tab.preview)
            && let Some(index) = self.tab_index_by_id(old)
        {
            let id = self.next_tab_id;
            if !self.pane_tree.replace_tab(self.active_pane_id, old, id) {
                return;
            }
            self.next_tab_id += 1;
            self.clear_transient_tab_pickers();
            self.cleanup_removed_tab(old, index);
            self.tabs[index] = MainTab { id, kind, preview };
            self.finish_tab_activation(self.active_pane_id, id, index);
        } else {
            self.push_tab(kind);
            self.tabs[self.active_tab].preview = preview;
            self.focus_pane = FocusPane::Main;
        }
        self.refresh_git_diff_tab_titles();
    }

    pub(in crate::tui) fn push_tab(&mut self, kind: MainTabKind) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.push_tab_with_id(id, kind);
        id
    }

    pub(in crate::tui) fn push_tab_with_id(&mut self, id: u64, kind: MainTabKind) {
        self.push_tab_with_id_placement(id, kind, TabPlacement::ActivePane);
    }

    pub(in crate::tui) fn push_tab_auto_panel(&mut self, kind: MainTabKind) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.push_tab_with_id_auto_panel(id, kind);
        id
    }

    pub(in crate::tui) fn push_tab_with_id_auto_panel(&mut self, id: u64, kind: MainTabKind) {
        self.push_tab_with_id_placement(id, kind, TabPlacement::AutoPanel);
    }

    pub(in crate::tui) fn push_tab_with_id_dashboard_pane(&mut self, id: u64, kind: MainTabKind) {
        self.push_tab_with_id_placement(id, kind, TabPlacement::DashboardPane);
    }

    pub(in crate::tui) fn push_tab_with_id_background(&mut self, id: u64, kind: MainTabKind) {
        self.next_tab_id = self.next_tab_id.max(id.saturating_add(1));
        self.tabs.push(MainTab::new(id, kind));
        if let Some(pane_id) = self.background_tab_pane_id() {
            let _ = self.pane_tree.insert_tab_background(pane_id, id);
        }
    }

    pub(in crate::tui) fn background_tab_pane_id(&self) -> Option<u64> {
        self.first_dashboard_pane_id().or_else(|| {
            self.pane_tree
                .contains_pane(self.active_pane_id)
                .then_some(self.active_pane_id)
        })
    }

    fn push_tab_with_id_placement(&mut self, id: u64, kind: MainTabKind, placement: TabPlacement) {
        self.clear_transient_tab_pickers();
        self.next_tab_id = self.next_tab_id.max(id.saturating_add(1));
        let prepared_pane = placement.prepare(self);
        self.tabs.push(MainTab::new(id, kind));
        self.active_tab = self.tabs.len() - 1;
        placement.place(self, id, prepared_pane);
        self.sync_context_from_active_tab();
    }

    fn dashboard_pane_or_create(&mut self) -> u64 {
        self.ensure_active_pane_valid();
        if let Some(pane_id) = self.first_dashboard_pane_id() {
            return pane_id;
        }

        let pane_id = self.active_pane_id;
        let dashboard_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        self.tabs.push(MainTab::new(
            dashboard_id,
            MainTabKind::Core(MainView::Dashboard),
        ));
        if self
            .pane_tree
            .insert_tab(pane_id, dashboard_id, None)
            .is_none()
        {
            self.set_active_pane_tab(Some(dashboard_id));
        }
        self.main_view = MainView::Dashboard;
        pane_id
    }

    fn first_dashboard_pane_id(&self) -> Option<u64> {
        self.tabs
            .iter()
            .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
            .and_then(|tab| self.pane_tree.pane_for_tab(tab.id))
    }
}

impl TabPlacement {
    fn prepare(self, app: &mut TuiApp) -> Option<u64> {
        match self {
            Self::DashboardPane => Some(app.dashboard_pane_or_create()),
            Self::ActivePane | Self::AutoPanel => None,
        }
    }

    fn place(self, app: &mut TuiApp, tab_id: u64, prepared_pane: Option<u64>) {
        match self {
            Self::ActivePane => {
                app.set_active_pane_tab(Some(tab_id));
            }
            Self::AutoPanel => {
                if !app.auto_place_tab_in_new_pane(tab_id) {
                    app.set_active_pane_tab(Some(tab_id));
                }
            }
            Self::DashboardPane => {
                let Some(pane_id) = prepared_pane else {
                    app.set_active_pane_tab(Some(tab_id));
                    return;
                };
                if app.pane_tree.insert_tab(pane_id, tab_id, None).is_some() {
                    app.active_pane_id = pane_id;
                    app.focus_pane = FocusPane::Main;
                } else {
                    app.set_active_pane_tab(Some(tab_id));
                }
            }
        }
    }
}
