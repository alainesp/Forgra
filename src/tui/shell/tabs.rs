use super::*;

mod close;
mod open;
mod panes;
mod state;

impl TuiApp {
    fn clear_transient_tab_pickers(&mut self) {
        self.command_palette = None;
        self.settings.popover = None;
        self.restore_committed_theme();
        self.composer.popover = None;
    }

    fn finish_tab_activation(&mut self, pane_id: u64, tab_id: u64, index: usize) {
        self.active_pane_id = pane_id;
        self.pane_tree
            .set_active_tab_for_pane(pane_id, Some(tab_id));
        self.active_tab = index;
        self.focus_pane = FocusPane::Main;
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn cleanup_removed_tab(&mut self, tab_id: u64, index: usize) {
        let removed_session = match &self.tabs[index].kind {
            MainTabKind::CodexSession(session) => Some((session.session_id, session.ask)),
            _ => None,
        };
        if let MainTabKind::ActiveTask(active_tab) = &self.tabs[index].kind
            && let Some(task_key) = active_tab.task_key
            && let Some(active) = self.active_tasks.get_mut(&task_key)
            && active.tab_id == Some(tab_id)
        {
            active.semantic_transcript.detach_history();
            active.tab_id = None;
            active.detached = true;
        }
        if let Some((session_id, ask)) = removed_session {
            self.failed_chat_drafts.retain(|_, id| *id != session_id);
            self.chat_drafts.remove(&session_id);
            self.detach_interactive_session_live_tab(session_id);
            let scope_still_open = self.tabs.iter().enumerate().any(|(i, tab)| {
                i != index
                    && matches!(
                        &tab.kind,
                        MainTabKind::CodexSession(other)
                            if other.session_id == session_id && other.ask == ask
                    )
            });
            if !scope_still_open {
                self.images
                    .remove_scope(&image_history::display::Scope::Session(session_id, ask));
            }
        }
        if let MainTabKind::CodexSession(session) = &mut self.tabs[index].kind
            && session.harness == InteractiveHarness::OpenCode
            && session.ask.is_none()
        {
            super::super::codex_session::close_opencode_host(session);
        }
        // Closing a chat stops its persistent Muse host; accepted
        // closure removes the handle so late events cannot repaint.
        if let MainTabKind::CodexSession(session) = &mut self.tabs[index].kind {
            session.cancellation_token.cancel();
            session.pending_question = None;
            session.pending_question_generation = None;
            session.muse_question_identity = None;
            session.muse_question_epoch = None;
            session.muse_question_unavailable = false;
            if let Some(worker) = session.muse_worker.clone() {
                self.shutdown_muse_worker(worker);
            }
        }
        self.clear_task_output_caches_for_tab(tab_id);
        self.task_transcript_replay_cache.remove(&tab_id);
        self.transcript_fold_states.remove(&tab_id);
    }

    fn collapse_empty_pane(&mut self, pane_id: u64) {
        if self.pane_tree.leaf_count() > 1
            && self.pane_tree.pane_is_empty(pane_id)
            && let Some(removal) = self.pane_tree.remove_pane(pane_id)
            && !self.pane_tree.contains_pane(self.active_pane_id)
        {
            self.active_pane_id = removal.next_focus_pane_id;
        }
    }
}
