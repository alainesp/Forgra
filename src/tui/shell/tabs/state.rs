use super::*;

impl TuiApp {
    pub(in crate::tui) fn active_tab_id(&self) -> Option<u64> {
        self.active_pane_tab_id()
    }

    pub(in crate::tui) fn active_pane_tab_id(&self) -> Option<u64> {
        self.pane_tree.tab_id_for_pane(self.active_pane_id)
    }

    pub(in crate::tui) fn active_pane_tab(&self) -> Option<&MainTab> {
        self.active_pane_tab_id()
            .and_then(|tab_id| self.tab_by_id(tab_id))
    }

    pub(in crate::tui) fn tab_by_id(&self, tab_id: u64) -> Option<&MainTab> {
        self.tabs.iter().find(|tab| tab.id == tab_id)
    }

    pub(in crate::tui) fn tab_mut_by_id(&mut self, tab_id: u64) -> Option<&mut MainTab> {
        self.tabs.iter_mut().find(|tab| tab.id == tab_id)
    }

    pub(in crate::tui) fn tab_index_by_id(&self, tab_id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == tab_id)
    }

    pub(in crate::tui) fn ensure_active_pane_valid(&mut self) {
        if !self.pane_tree.contains_pane(self.active_pane_id) {
            self.active_pane_id = self.pane_tree.first_leaf_id();
        }
        let tab_ids = self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>();
        self.pane_tree.clear_missing_tabs(&tab_ids);
        self.sync_active_tab_index_from_pane();
    }

    pub(in crate::tui) fn sync_active_tab_index_from_pane(&mut self) {
        if let Some(tab_id) = self.active_pane_tab_id()
            && let Some(index) = self.tab_index_by_id(tab_id)
        {
            self.active_tab = index;
            return;
        }
        if self.tabs.is_empty() {
            self.active_tab = 0;
        } else {
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        }
    }

    pub(in crate::tui) fn set_active_pane_tab(&mut self, tab_id: Option<u64>) {
        self.pane_tree
            .set_active_tab_for_pane(self.active_pane_id, tab_id);
        self.sync_active_tab_index_from_pane();
    }

    pub(in crate::tui) fn active_pane_owns_tab(&self, tab_id: u64) -> bool {
        self.pane_tree
            .tab_ids_for_pane(self.active_pane_id)
            .is_some_and(|tab_ids| tab_ids.contains(&tab_id))
    }

    pub(in crate::tui) fn find_tab_in_active_pane(
        &self,
        mut matches: impl FnMut(&MainTab) -> bool,
    ) -> Option<u64> {
        self.pane_tree
            .tab_ids_for_pane(self.active_pane_id)?
            .iter()
            .filter_map(|tab_id| self.tab_by_id(*tab_id))
            .find(|tab| matches(tab))
            .map(|tab| tab.id)
    }

    pub(in crate::tui) fn activate_tab_by_id(&mut self, tab_id: u64) {
        if self.active_tab_id().is_some_and(|active| active != tab_id)
            && self.request_prompt_settings_continuation(PromptSettingsContinuation::ActivateTab(
                tab_id,
            ))
        {
            return;
        }
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        self.clear_transient_tab_pickers();
        let pane_id = if let Some(pane_id) = self.pane_tree.pane_for_tab(tab_id) {
            pane_id
        } else {
            self.active_pane_id
        };
        self.finish_tab_activation(pane_id, tab_id, index);
    }

    pub(in crate::tui) fn activate_tab_by_index(&mut self, index: usize) {
        if let Some(tab_id) = self.tabs.get(index).map(|tab| tab.id) {
            self.activate_tab_by_id(tab_id);
        }
    }

    pub(in crate::tui) fn switch_tab_next(&mut self) {
        self.switch_active_pane_tab(1);
    }

    pub(in crate::tui) fn switch_tab_previous(&mut self) {
        self.switch_active_pane_tab(-1);
    }

    pub(in crate::tui) fn switch_active_pane_tab(&mut self, delta: isize) {
        let Some(tab_ids) = self.pane_tree.tab_ids_for_pane(self.active_pane_id) else {
            return;
        };
        let Some(active_id) = self.active_pane_tab_id() else {
            return;
        };
        let Some(active) = tab_ids.iter().position(|id| *id == active_id) else {
            return;
        };
        let target = if delta > 0 {
            (active + 1) % tab_ids.len()
        } else if active == 0 {
            tab_ids.len() - 1
        } else {
            active - 1
        };
        let target_id = tab_ids[target];
        if self.request_prompt_settings_continuation(PromptSettingsContinuation::ActivateTab(
            target_id,
        )) {
            return;
        }
        self.clear_transient_tab_pickers();
        if self
            .pane_tree
            .switch_tab(self.active_pane_id, delta)
            .is_some()
        {
            self.sync_context_from_active_tab();
        }
    }

    pub(in crate::tui) fn sync_context_from_active_tab(&mut self) {
        self.reconcile_shared_composer();
        self.sync_chat_composer();
        self.sync_active_tab_index_from_pane();
        if let Some(tab_id) = self.active_pane_tab_id() {
            if let Some(chat) = self.codex_session_tab_mut_by_id(tab_id) {
                chat.detached_by_clear = false;
            }
            self.restore_dismissed_codex_session_question_for_tab(tab_id);
        }
        enum ActiveTabContext {
            Core(MainView),
            Main,
        }
        let context = self.active_pane_tab().map(|tab| match &tab.kind {
            MainTabKind::Core(view) => ActiveTabContext::Core(*view),
            MainTabKind::Task(_) | MainTabKind::ActiveTask(_) => {
                ActiveTabContext::Core(MainView::Dashboard)
            }
            MainTabKind::CodexSession(_)
            | MainTabKind::Process(_)
            | MainTabKind::File(_)
            | MainTabKind::BacklogDetail(_)
            | MainTabKind::UiPreview(_)
            | MainTabKind::GitDiff(_) => ActiveTabContext::Main,
        });
        match context {
            Some(ActiveTabContext::Core(view)) => {
                self.main_view = view;
            }
            Some(ActiveTabContext::Main) | None => {
                self.focus_pane = FocusPane::Main;
            }
        }
    }
}
