use super::*;

impl TuiApp {
    pub(in crate::tui) fn has_unsent_chat(&self, tab: &MainTab) -> bool {
        let MainTabKind::CodexSession(chat) = &tab.kind else {
            return false;
        };
        if self
            .chat_composer
            .as_ref()
            .is_some_and(|(id, _)| *id == chat.session_id)
        {
            self.composer.has_chat_input() || !self.composer.failed_inputs.is_empty()
        } else {
            self.chat_drafts
                .get(&chat.session_id)
                .is_some_and(|state| state.has_chat_input() || !state.failed_inputs.is_empty())
        }
    }

    pub(in crate::tui) fn close_active_tab(&mut self) {
        let Some(tab_id) = self.active_tab_id() else {
            return;
        };
        self.close_tab_by_id(tab_id);
    }

    pub(in crate::tui) fn close_tab_by_id(&mut self, tab_id: u64) {
        if self.return_before(chat_tree::After::Tab(tab_id)) {
            return;
        }
        if self.active_tab_id() == Some(tab_id)
            && self
                .request_prompt_settings_continuation(PromptSettingsContinuation::CloseTab(tab_id))
        {
            return;
        }
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        self.clear_transient_tab_pickers();
        if is_detachable_running_acp_tab(&self.tabs[index]) {
            self.remove_tab_from_panes(tab_id);
            self.ensure_active_pane_valid();
            self.sync_context_from_active_tab();
            return;
        }
        if let MainTabKind::CodexSession(tab) = &self.tabs[index].kind
            && tab.harness == InteractiveHarness::OpenCode
            && tab.ask.is_none()
            && !tab.is_draft
            && tab.opencode_background.has_active()
        {
            self.confirmation = Some((
                format!(
                    "Stop OpenCode background work ({}) and close this chat?",
                    tab.opencode_background.summary()
                ),
                ConfirmAction::CloseTabWithBackground { tab_id },
            ));
            return;
        }
        let unsent = self.has_unsent_chat(&self.tabs[index]);
        if let MainTabKind::CodexSession(chat) = &self.tabs[index].kind
            && chat.harness == InteractiveHarness::Muse
            && (crate::tui::codex_session::muse_background_busy(chat)
                || chat.muse_question_unavailable)
        {
            let work = crate::tui::codex_session::muse_background_work_description(chat);
            self.confirmation = Some((
                format!(
                    "Close Muse chat '{}'? {work} will be stopped; detaching Muse cancels its managed commands and the session resumes later.",
                    chat.title
                ),
                ConfirmAction::KillCodexSession { tab_id },
            ));
            return;
        }
        if let Some(mut confirmation) = close_tab_confirmation(tab_id, &self.tabs[index]) {
            if unsent {
                confirmation.0 =
                    "Discard the unsent chat draft and kill this Codex session?".into();
            }
            self.confirmation = Some(confirmation);
            return;
        }
        if unsent {
            self.confirmation = Some((
                "Discard the unsent chat draft?".into(),
                ConfirmAction::DiscardChat { tab_id },
            ));
            return;
        }
        if let MainTabKind::UiPreview(tab) = &self.tabs[index].kind {
            let loading = matches!(tab.status, UiPreviewTabStatus::Loading { .. });
            self.cancel_ui_preview_for_tab(tab_id);
            if loading {
                self.status_message = Some("UI preview cancelled".into());
            }
        }
        let destination = match &self.tabs[index].kind {
            MainTabKind::GitDiff(diff) if self.active_tab_id() == Some(tab_id) => {
                diff.destination.clone()
            }
            MainTabKind::UiPreview(tab) if self.active_tab_id() == Some(tab_id) => {
                tab.destination.clone()
            }
            _ => None,
        };
        self.remove_tab_by_index(index);
        if let Some(destination) = destination {
            self.restore_implement(*destination);
        }
    }

    pub(in crate::tui) fn remove_tab_by_index(&mut self, index: usize) {
        let origin = self.tabs.get(index).and_then(|tab| match &tab.kind {
            MainTabKind::File(f) if self.active_tab_id() == Some(tab.id) => f.link_origin,
            _ => None,
        });
        let removed_tab_id = self.tabs.get(index).map(|tab| tab.id);
        if let Some(tab_id) = removed_tab_id {
            self.workflow_steering.dismiss(tab_id);
            self.cleanup_removed_tab(tab_id, index);
        }
        self.tabs.remove(index);
        if let Some(removed_tab_id) = removed_tab_id {
            self.remove_tab_from_panes(removed_tab_id);
            if let Some(id) = origin
                && self.tab_by_id(id).is_some()
            {
                self.activate_tab_by_id(id);
            }
        }
        self.refresh_git_diff_tab_titles();
        self.ensure_active_pane_valid();
        self.sync_context_from_active_tab();
    }

    pub(in crate::tui) fn close_pane_confirmation_message(
        &self,
        tab_ids: &[u64],
    ) -> Option<String> {
        let mut live_codex_sessions = 0;
        let mut live_processes = 0;
        // Muse background work counts independently of foreground running
        // state, so an idle Muse tab with busy background work still asks.
        let live_muse_background = tab_ids
            .iter()
            .filter_map(|tab_id| self.tab_by_id(*tab_id))
            .filter(|tab| {
                matches!(
                    &tab.kind,
                    MainTabKind::CodexSession(chat)
                        if chat.harness == InteractiveHarness::Muse
                            && crate::tui::codex_session::muse_background_busy(chat)
                )
            })
            .count();
        for (tab_id, guard) in tab_ids.iter().filter_map(|tab_id| {
            self.tab_by_id(*tab_id)
                .and_then(|tab| tab_close_guard(tab).map(|guard| (*tab_id, guard)))
        }) {
            let muse_background = self.tab_by_id(tab_id).is_some_and(|tab| {
                matches!(
                    &tab.kind,
                    MainTabKind::CodexSession(chat)
                        if chat.harness == InteractiveHarness::Muse
                            && crate::tui::codex_session::muse_background_busy(chat)
                )
            });
            match guard {
                TabCloseGuard::CodexSession if muse_background => {}
                TabCloseGuard::CodexSession => live_codex_sessions += 1,
                TabCloseGuard::Process => live_processes += 1,
            }
        }
        let drafts = tab_ids
            .iter()
            .filter_map(|id| self.tab_by_id(*id))
            .filter(|tab| !is_detachable_running_acp_tab(tab) && self.has_unsent_chat(tab))
            .count();
        let background = tab_ids
            .iter()
            .filter_map(|id| self.tab_by_id(*id))
            .filter(|tab| match &tab.kind {
                MainTabKind::CodexSession(chat) => {
                    chat.harness == InteractiveHarness::OpenCode
                        && chat.opencode_background.has_active()
                }
                _ => false,
            })
            .count();
        if live_codex_sessions == 0
            && live_muse_background == 0
            && live_processes == 0
            && drafts == 0
            && background == 0
        {
            return None;
        }
        let mut parts = Vec::new();
        if drafts > 0 {
            parts.push(format!("{drafts} unsent chat draft(s)"));
        }
        if background > 0 {
            parts.push(format!(
                "{background} chat(s) with OpenCode background work"
            ));
        }
        if live_codex_sessions > 0 {
            parts.push(format!("{live_codex_sessions} live Codex session(s)"));
        }
        if live_muse_background > 0 {
            parts.push(format!(
                "{live_muse_background} Muse background chat(s); detaching Muse cancels managed commands"
            ));
        }
        if live_processes > 0 {
            parts.push(format!("{live_processes} live terminal process(es)"));
        }
        Some(format!(
            "Close pane and discard/kill {}?",
            parts.join(" and ")
        ))
    }

    pub(in crate::tui) fn force_remove_tab_by_id(&mut self, tab_id: u64) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        let mut killed_session_ids = Vec::new();
        if let MainTabKind::Process(tab) = &mut self.tabs[index].kind
            && tab.is_running()
            && let Err(error) = kill_running_process(tab)
        {
            self.error_message = Some(format!("terminal kill failed: {error}"));
        }
        self.clear_codex_session_question_dialog_state_for_tab(tab_id);
        if let MainTabKind::CodexSession(tab) = &mut self.tabs[index].kind
            && tab.status.is_running()
        {
            killed_session_ids.push(tab.session_id);
            kill_running_codex_session(tab);
        }
        for session_id in killed_session_ids {
            self.mark_interactive_session_killed(session_id);
        }
        self.cleanup_removed_tab(tab_id, index);
        self.tabs.remove(index);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabCloseGuard {
    CodexSession,
    Process,
}

impl TabCloseGuard {
    fn confirmation(self, tab_id: u64, tab: &MainTab) -> (String, ConfirmAction) {
        match self {
            Self::CodexSession => {
                let name = match &tab.kind {
                    MainTabKind::CodexSession(session) => session.harness.label(),
                    _ => "Codex",
                };
                (
                    format!("Kill this {name} session?"),
                    ConfirmAction::KillCodexSession { tab_id },
                )
            }
            Self::Process => (
                "Kill this terminal process?".to_owned(),
                ConfirmAction::KillProcess { tab_id },
            ),
        }
    }
}

fn close_tab_confirmation(tab_id: u64, tab: &MainTab) -> Option<(String, ConfirmAction)> {
    tab_close_guard(tab).map(|guard| guard.confirmation(tab_id, tab))
}

pub(in crate::tui) fn is_detachable_running_acp_tab(tab: &MainTab) -> bool {
    matches!(
        &tab.kind,
        MainTabKind::CodexSession(session)
            if session.harness.is_acp() && session.status.is_running()
    )
}

fn tab_close_guard(tab: &MainTab) -> Option<TabCloseGuard> {
    match &tab.kind {
        MainTabKind::CodexSession(session)
            if session.status.is_running() && !session.harness.is_acp() =>
        {
            Some(TabCloseGuard::CodexSession)
        }
        MainTabKind::Process(tab) if tab.is_running() => Some(TabCloseGuard::Process),
        _ => None,
    }
}
