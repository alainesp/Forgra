use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellShortcutContext {
    Normal,
    RunningTerminal,
}

fn dashboard_card_scope_for_view(view: MainView) -> Option<TaskDetailHitScope> {
    match view {
        MainView::Dashboard => Some(TaskDetailHitScope::Dashboard),
        MainView::ArchivedTasks => Some(TaskDetailHitScope::ArchivedTasks),
        MainView::Charts | MainView::Queue | MainView::Settings | MainView::Doctor => None,
    }
}

impl TuiApp {
    pub(in crate::tui) fn handle_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if key.kind == KeyEventKind::Press {
            self.mouse.image_press = None;
        }
        if self.tree.open {
            if key.kind == KeyEventKind::Press {
                self.tree_key(key.code);
            }
            return Ok(false);
        }
        if self.pending_quit.is_some() {
            return Ok(false);
        }
        self.dismiss_superseded_subtask_details();
        self.dismiss_superseded_dashboard_progress_dialog();
        if key.kind == KeyEventKind::Press
            && self.notifications.details_open()
            && !self.notice_obstructed()
            && self.notifications.dialog_key(key.code)
        {
            return Ok(false);
        }
        if self.route_subtasks_input(|app| {
            if key.kind == KeyEventKind::Press {
                app.subtasks_key(key);
            }
        }) {
            return Ok(false);
        }
        if self.route_subtask_details_input(|app| app.subtask_details_key(key)) {
            return Ok(false);
        }
        if self.route_dashboard_progress_input(|app| app.dashboard_progress_key(key)) {
            return Ok(false);
        }
        self.clear_error_message();
        if self.opencode_view.is_some() && self.select_visible_modal_dialog().is_none() {
            if key.kind == KeyEventKind::Press
                && let Err(e) = self.opencode_key(key, app_tx)
            {
                self.error_message = Some(format!("{e:#}"));
            }
            return Ok(false);
        }
        if self.handle_modal_dialog_notice_key(key) {
            return Ok(false);
        }
        if let Some(visible_modal_dialog) = self.select_visible_modal_dialog() {
            match visible_modal_dialog {
                VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                    self.clear_transient_overlays();
                    self.handle_user_question_key(key, app_tx, log_tx)?;
                    self.sync_modal_dialog_reveal_override();
                    return Ok(false);
                }
                VisibleModalDialog::Confirmation => {
                    let should_quit = self.handle_confirmation_key(key, app_tx, log_tx)?;
                    self.sync_modal_dialog_reveal_override();
                    return Ok(should_quit);
                }
                VisibleModalDialog::StepFailure => {
                    self.clear_transient_overlays();
                    self.handle_step_failure_dialog_key(key);
                    self.sync_modal_dialog_reveal_override();
                    return Ok(false);
                }
                VisibleModalDialog::CompletionResult => {
                    self.clear_transient_overlays();
                    let queue_fix = self
                        .pending_completion_result_dialog()
                        .and_then(CompletionResultDialog::queue_fix_origin);
                    if let Some(origin) = queue_fix
                        && is_fix_key(key)
                    {
                        if self.launch_fix(Some(origin), app_tx) {
                            self.dismiss_completion_result_dialog();
                        }
                    } else if let Some(id) = queue_fix.and_then(|o| o.item)
                        && key.kind == KeyEventKind::Press
                        && matches!(key.code, KeyCode::Char('q' | 'Q'))
                    {
                        if self.open_fix_queue_item(id) {
                            self.dismiss_completion_result_dialog();
                        }
                    } else {
                        self.handle_completion_result_dialog_key(key);
                    }
                    self.sync_modal_dialog_reveal_override();
                    return Ok(false);
                }
                VisibleModalDialog::FeatureSuggestions => {
                    self.clear_transient_overlays();
                    self.handle_feature_suggestions_dialog_key(key, app_tx);
                    self.sync_modal_dialog_reveal_override();
                    return Ok(false);
                }
                VisibleModalDialog::AuditFindings => {
                    self.clear_transient_overlays();
                    self.handle_audit_findings_dialog_key(key, app_tx);
                    self.sync_modal_dialog_reveal_override();
                    return Ok(false);
                }
            }
        }
        if self.plan_visible() {
            self.plan_key(key, app_tx)?;
            return Ok(false);
        }
        if self.onboarding.is_some() {
            self.clear_transient_overlays();
            self.handle_onboarding_key(key, app_tx)?;
            return Ok(false);
        }
        if self.task_label_editor.is_some() {
            self.clear_transient_overlays();
            self.handle_task_label_editor_key(key);
            return Ok(false);
        }
        if self.progress_dialog.is_some() {
            if key.kind == KeyEventKind::Press {
                self.progress_key(key.code);
            }
            return Ok(false);
        }
        let shortcut_context = if self.active_terminal_tab_is_running() {
            ShellShortcutContext::RunningTerminal
        } else {
            ShellShortcutContext::Normal
        };
        if self.git_view.menu.is_some() {
            if key.kind == KeyEventKind::Press
                && key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && self.handle_shell_shortcut_key(key, app_tx, shortcut_context)
            {
                self.git_view.menu = None;
            } else {
                self.handle_git_panel_key(key, app_tx);
            }
            return Ok(false);
        }
        if self.command_palette.is_some() {
            self.handle_command_palette_key(key, app_tx);
            return Ok(false);
        }
        if self.review_picker.is_some() {
            self.review_key(key, app_tx)?;
            return Ok(false);
        }
        if self.ui_preview_picker.is_some() {
            self.ui_preview_key(key, app_tx)?;
            return Ok(false);
        }
        if self.branch_picker.is_some() {
            self.handle_branch_picker_key(key, app_tx);
            return Ok(false);
        }
        if self.charts.picker.is_some() {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.handle_charts_key(key);
            }
            return Ok(false);
        }
        if self.project_picker.is_some() {
            self.handle_project_picker_key(key, app_tx);
            return Ok(false);
        }
        if self.handle_harness_limits_overlay_key(key, app_tx) {
            return Ok(false);
        }
        if self.workflow_steering_key(key) {
            return Ok(false);
        }
        if self.handle_recovery_key(key) {
            return Ok(false);
        }
        if matches!(
            self.composer.popover,
            Some(ComposerPopover::Difficulty(_) | ComposerPopover::PlanAuxiliary(_))
        ) {
            self.handle_composer_popover_key(key);
            return Ok(false);
        }
        if self.prompt_confirmation_open() {
            if key.kind == KeyEventKind::Press {
                self.handle_prompt_settings_key(key);
            }
            return Ok(false);
        }
        if self.focus_pane == FocusPane::Main
            && self.active_core_view() == Some(MainView::Settings)
            && matches!(key.code, KeyCode::Char(_))
            && (!key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                || key
                    .modifiers
                    .contains(KeyModifiers::CONTROL | KeyModifiers::ALT))
            && (self.settings.popover.is_some()
                || self.settings.page == SettingsPage::Prompts
                    && (self.settings.prompts.search_editing
                        || self.settings.prompts.region == PromptSettingsRegion::Editor
                        || self.settings.prompts.external_conflict))
        {
            self.handle_settings_key_with_tx(key, app_tx);
            return Ok(false);
        }
        if self.focus_pane == FocusPane::Main
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && let Some(id) = self.active_tab_id()
            && let Some(index) = self.tab_index_by_id(id)
            && let MainTabKind::GitDiff(diff) = &self.tabs[index].kind
            && (key.code == KeyCode::Char('r')
                || matches!(&diff.target,GitDiffTarget::Worktree(entry) if entry.path.ends_with('/')))
        {
            self.handle_git_diff_tab_key(key);
            return Ok(false);
        }
        if self.handle_shell_shortcut_key(key, app_tx, shortcut_context) {
            return Ok(false);
        }
        if shortcut_context == ShellShortcutContext::RunningTerminal {
            if self.focus_pane == FocusPane::Composer && self.composer_visible() {
                return self.handle_composer_key(key, app_tx, log_tx);
            }
            if self.focus_pane == FocusPane::Side && self.side_panel_visible {
                self.handle_side_panel_key(key, app_tx);
                return Ok(false);
            }
            if self.focus_pane == FocusPane::Main {
                self.handle_active_tab_key(key, app_tx, log_tx)?;
            }
            return Ok(false);
        }

        if self.focus_pane == FocusPane::Composer && self.composer_visible() {
            return self.handle_composer_key(key, app_tx, log_tx);
        }

        match key.code {
            KeyCode::Char('q') => Ok(self.request_quit()),
            KeyCode::Esc => {
                if self.focus_pane == FocusPane::Composer {
                    self.focus_pane = FocusPane::Main;
                } else {
                    self.handle_active_tab_key(key, app_tx, log_tx)?;
                }
                Ok(false)
            }
            _ => {
                if self.focus_pane == FocusPane::Side && self.side_panel_visible {
                    self.handle_side_panel_key(key, app_tx);
                } else {
                    self.handle_active_tab_key(key, app_tx, log_tx)?;
                }
                Ok(false)
            }
        }
    }

    pub(in crate::tui) fn handle_paste(&mut self, text: &str) -> Result<()> {
        self.dismiss_superseded_subtask_details();
        self.dismiss_superseded_dashboard_progress_dialog();
        if self.route_subtasks_input(|_| {}) {
            return Ok(());
        }
        if self.route_subtask_details_input(|_| {}) {
            return Ok(());
        }
        if self.route_dashboard_progress_input(|_| {}) {
            return Ok(());
        }
        if self.tree.open {
            return Ok(());
        }
        if !self.notice_obstructed() && self.notifications.details_open() {
            return Ok(());
        }
        if self.opencode_view.is_some() && self.select_visible_modal_dialog().is_none() {
            return Ok(());
        }
        if self.pending_quit.is_some() {
            return Ok(());
        }
        self.clear_error_message();
        if let Some(visible_modal_dialog) = self.select_visible_modal_dialog() {
            match visible_modal_dialog {
                VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                    self.clear_transient_overlays();
                    self.handle_user_question_paste(text);
                    self.sync_modal_dialog_reveal_override();
                    return Ok(());
                }
                VisibleModalDialog::Confirmation
                | VisibleModalDialog::StepFailure
                | VisibleModalDialog::CompletionResult
                | VisibleModalDialog::FeatureSuggestions
                | VisibleModalDialog::AuditFindings => {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(());
                }
            }
        }
        if self.plan_visible() {
            return Ok(());
        }
        if let Some(p) = &mut self.review_picker {
            p.filter(text);
            return Ok(());
        }
        if let Some(p) = &mut self.ui_preview_picker {
            p.filter(&normalize_single_line_paste(text));
            return Ok(());
        }
        if let Some(p) = &mut self.branch_picker {
            p.query.push_str(&normalize_single_line_paste(text));
            p.clamp_for_filter();
            return Ok(());
        }
        if self.project_picker.is_some() {
            let rows = &self.project_snapshot;
            if let Some(p) = self.project_picker.as_mut() {
                p.query.push_str(&normalize_single_line_paste(text));
                p.clamp_for_filter(rows);
            }
            return Ok(());
        }
        if self.onboarding.is_some() {
            self.clear_transient_overlays();
            self.handle_onboarding_paste(text);
            return Ok(());
        }
        if self.task_label_editor.is_some() {
            self.clear_transient_overlays();
            self.handle_task_label_editor_paste(text);
            return Ok(());
        }
        if self.progress_dialog.is_some() || self.git_view.menu.is_some() {
            return Ok(());
        }
        if self.command_palette.is_some() {
            self.handle_command_palette_paste(text);
            return Ok(());
        }
        if self.charts.picker.is_some()
            || self.harness_limits_overlay.is_some()
            || self.recovery_picker.is_some()
            || self.prompt_confirmation_open()
        {
            return Ok(());
        }
        if self.confirming_banked_reset() {
            return Ok(());
        }
        if self.workflow_steering_paste(Some(text)) {
            return Ok(());
        }
        self.handle_focused_surface_paste(text);
        Ok(())
    }

    fn handle_focused_surface_paste(&mut self, text: &str) {
        if self.focus_pane == FocusPane::Composer && self.composer_visible() {
            self.handle_composer_paste(text);
        } else if self.focus_pane == FocusPane::Main {
            self.handle_active_tab_paste(text);
        }
    }

    pub(in crate::tui) fn request_quit(&mut self) -> bool {
        if self.return_before(chat_tree::After::Quit) {
            return false;
        }
        let background: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                MainTabKind::CodexSession(chat)
                    if chat.harness == InteractiveHarness::OpenCode
                        && chat.opencode_background.has_active() =>
                {
                    Some(format!(
                        "{} ({})",
                        chat.title,
                        chat.opencode_background.summary()
                    ))
                }
                _ => None,
            })
            .collect();
        if !background.is_empty() {
            self.confirmation = Some((
                format!(
                    "OpenCode background work is running in {} chat(s): {}. Stop it and quit?",
                    background.len(),
                    background.join("; ")
                ),
                ConfirmAction::QuitWithOpenCodeBackground,
            ));
            return false;
        }
        self.request_quit_after_background()
    }

    pub(in crate::tui) fn request_quit_after_background(&mut self) -> bool {
        let muse_detach = self.tabs.iter().find_map(|tab| match &tab.kind {
            MainTabKind::CodexSession(chat)
                if chat.harness == InteractiveHarness::Muse
                    && crate::tui::codex_session::muse_background_busy(chat) =>
            {
                Some((
                    chat.title.clone(),
                    crate::tui::codex_session::muse_background_work_description(chat),
                ))
            }
            _ => None,
        });
        if self.tabs.iter().any(|tab| self.has_unsent_chat(tab)) {
            let (mut message, action) = if !self.active_tasks.is_empty() {
                (
                    self.active_task_quit_confirmation_message(),
                    ConfirmAction::QuitAfterAbortAllTasks,
                )
            } else if let Some((title, work)) = &muse_detach {
                (
                    format!(
                        "Quit and detach Muse from '{title}'? {work} is active; detaching Muse cancels its managed commands and the session resumes later."
                    ),
                    if self.live_process_count() > 0 {
                        ConfirmAction::QuitWithLiveTerminals
                    } else {
                        ConfirmAction::QuitWithLiveInteractive
                    },
                )
            } else {
                let live = self.live_quit_session_description();
                let message = if live.is_empty() {
                    "Quit?".into()
                } else {
                    format!("Kill all live {live} and quit?")
                };
                (message, ConfirmAction::QuitWithLiveTerminals)
            };
            message = format!("Unsent chat drafts will be discarded. {message}");
            self.confirmation = Some((message, action));
            return false;
        }
        if !self.active_tasks.is_empty() {
            self.composer.caret_epoch = Instant::now();
            self.confirmation = Some((
                self.active_task_quit_confirmation_message(),
                ConfirmAction::QuitAfterAbortAllTasks,
            ));
            false
        } else if self.live_process_count() > 0 {
            self.composer.caret_epoch = Instant::now();
            let message = muse_detach.as_ref().map_or_else(
                || "Kill all live terminal sessions and quit?".to_owned(),
                |(title, work)| {
                    format!(
                        "Detach Muse from '{title}' ({work}), kill all live terminal sessions and quit? Detaching Muse cancels its managed commands; the session resumes later."
                    )
                },
            );
            self.confirmation = Some((message, ConfirmAction::QuitWithLiveTerminals));
            false
        } else if let Some((title, work)) = &muse_detach {
            self.composer.caret_epoch = Instant::now();
            self.confirmation = Some((
                format!(
                    "Quit and detach Muse from '{title}'? {work} is active; detaching Muse cancels its managed commands and the session resumes later."
                ),
                ConfirmAction::QuitWithLiveInteractive,
            ));
            false
        } else if self.live_codex_session_count() > 0 {
            self.composer.caret_epoch = Instant::now();
            self.confirmation = Some((
                "Kill all live interactive sessions and quit?".to_owned(),
                ConfirmAction::QuitWithLiveInteractive,
            ));
            false
        } else {
            self.pending_plan_choice = None;
            let receipts = self.shutdown_all_opencode_hosts();
            self.opencode_quit_receipts.extend(receipts);
            if self.opencode_quit_receipts.is_empty() {
                true
            } else {
                self.pending_quit = Some(PendingQuit {
                    deadline: Instant::now() + Duration::from_secs(10),
                });
                false
            }
        }
    }

    fn active_task_quit_confirmation_message(&self) -> String {
        let live_session_description = self.live_quit_session_description();
        if live_session_description.is_empty() {
            return "Abort all active workflow tasks and quit? Metadata, logs, artifacts, patches, and worktrees will remain."
                .to_owned();
        }

        format!(
            "Abort all active workflow tasks, kill all live {live_session_description}, and quit? Metadata, logs, artifacts, patches, and worktrees will remain."
        )
    }

    fn live_quit_session_description(&self) -> String {
        let mut sessions = Vec::new();
        if self.live_process_count() > 0 {
            sessions.push("terminal");
        }
        for harness in [
            InteractiveHarness::Codex,
            InteractiveHarness::Antigravity,
            InteractiveHarness::OpenCode,
            InteractiveHarness::Muse,
            InteractiveHarness::Copilot,
        ] {
            let live = self.tabs.iter().any(|tab| {
                matches!(
                    &tab.kind,
                    MainTabKind::CodexSession(s)
                        if s.status.is_running() && s.harness == harness
                )
            });
            if live {
                sessions.push(harness.label());
            }
        }

        match sessions.as_slice() {
            [] => String::new(),
            [session] => format!("{session} sessions"),
            [first, second] => format!("{first} and {second} sessions"),
            [head @ .., last] => format!("{}, and {last} sessions", head.join(", ")),
        }
    }

    fn handle_shell_shortcut_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        context: ShellShortcutContext,
    ) -> bool {
        let focus_before = self.focus_pane;
        let handled = self.handle_shell_shortcut_key_inner(key, app_tx, context);
        if handled
            && (is_ctrl_char(key, 'b')
                || is_ctrl_char(key, 'e')
                || is_ctrl_char(key, 'g')
                || is_ctrl_char(key, 'i')
                || is_ctrl_char(key, 'p')
                || key.code == KeyCode::F(6)
                || (key.code == KeyCode::Esc && focus_before == FocusPane::Side)
                || (key.modifiers.contains(KeyModifiers::ALT)
                    && matches!(
                        key.code,
                        KeyCode::Left
                            | KeyCode::Right
                            | KeyCode::Up
                            | KeyCode::Down
                            | KeyCode::Char('\\' | '-' | 'w' | 'W')
                    )))
        {
            self.settings.popover = None;
            self.restore_committed_theme();
            self.composer.popover = None;
        }
        handled
    }

    fn handle_shell_shortcut_key_inner(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        context: ShellShortcutContext,
    ) -> bool {
        let normal = context == ShellShortcutContext::Normal;
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Char('\\') if normal => {
                    self.split_active_pane_right();
                    return true;
                }
                KeyCode::Char('-') if normal => {
                    self.split_active_pane_down();
                    return true;
                }
                KeyCode::Char('w' | 'W') => {
                    self.close_active_pane();
                    return true;
                }
                KeyCode::Left => {
                    self.focus_neighbor_pane(PaneFocusDirection::Left);
                    return true;
                }
                KeyCode::Right => {
                    self.focus_neighbor_pane(PaneFocusDirection::Right);
                    return true;
                }
                KeyCode::Up => {
                    self.focus_neighbor_pane(PaneFocusDirection::Up);
                    return true;
                }
                KeyCode::Down => {
                    self.focus_neighbor_pane(PaneFocusDirection::Down);
                    return true;
                }
                _ => {}
            }
        }
        if normal && is_ctrl_char(key, 'p') {
            self.command_palette = Some(CommandPalette {
                query: String::new(),
                selected: 0,
            });
            return true;
        }
        if is_ctrl_char(key, 'i') {
            if self.chat_composer.is_none() {
                let editing = self.shared_composer_expanded
                    && self.focus_pane == FocusPane::Composer
                    && self.composer.focus == ComposerFocus::Prompt;
                self.set_shared_composer_expanded(!editing);
            } else {
                self.focus_pane = FocusPane::Composer;
                self.composer.focus = ComposerFocus::Prompt;
            }
            return true;
        }
        if is_ctrl_char(key, 'w') {
            self.close_active_tab();
            return true;
        }
        if key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                self.switch_tab_previous();
            } else {
                self.switch_tab_next();
            }
            return true;
        }
        if key.code == KeyCode::BackTab && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.switch_tab_previous();
            return true;
        }
        if is_ctrl_char(key, 'b') {
            let requested = self.side_panel_override.unwrap_or(self.side_panel_visible);
            self.set_side_panel_visible(!requested);
            if self.git_panel_visible() {
                self.request_history_open_refresh(app_tx);
            }
            return true;
        }
        if is_ctrl_char(key, 'e') {
            self.reveal_side_panel(SidePanel::Explorer);
            return true;
        }
        if is_ctrl_char(key, 'g') {
            self.reveal_side_panel(SidePanel::Git);
            self.request_history_open_refresh(app_tx);
            return true;
        }
        if key.code == KeyCode::Esc && self.focus_pane == FocusPane::Side {
            self.focus_pane = FocusPane::Main;
            return true;
        }
        if key.code == KeyCode::F(6) {
            if self.side_panel_visible {
                self.focus_pane = match self.focus_pane {
                    FocusPane::Side => FocusPane::Main,
                    FocusPane::Main | FocusPane::Composer => FocusPane::Side,
                };
            }
            return true;
        }
        if self.focus_pane == FocusPane::Side
            && self.active_side_panel == SidePanel::Git
            && !self.git_mutations_allowed()
            && key.code == KeyCode::Char('r')
        {
            self.handle_git_panel_key(key, app_tx);
            return true;
        }
        if normal
            && key.code == KeyCode::Char('r')
            && key.modifiers.is_empty()
            && self.refresh_key_allowed()
        {
            if self.focus_pane == FocusPane::Main
                && self.active_core_view() == Some(MainView::Dashboard)
                && self.selected_dashboard_task_has_prompt()
            {
                return false;
            }
            if self.active_core_view() == Some(MainView::Queue) {
                self.refresh_queue();
                self.status_message = Some("queue refreshed".to_owned());
                return true;
            }
            self.request_project_refresh(app_tx);
            self.start_model_catalog_refresh(app_tx);
            self.status_message = Some("project state refreshed".to_owned());
            return true;
        }
        false
    }

    fn active_terminal_tab_is_running(&self) -> bool {
        matches!(
            self.active_pane_tab().map(|tab| &tab.kind),
            Some(MainTabKind::Process(tab)) if tab.is_running()
        )
    }

    fn handle_modal_dialog_notice_key(&mut self, key: KeyEvent) -> bool {
        if is_ctrl_char(key, 'd') && self.pending_modal_dialog_count() > 0 {
            self.reveal_pending_modal_dialogs();
            return true;
        }
        false
    }

    fn refresh_key_allowed(&self) -> bool {
        match self.focus_pane {
            FocusPane::Composer => false,
            FocusPane::Main => {
                if matches!(
                    self.active_pane_tab().map(|tab| &tab.kind),
                    Some(MainTabKind::BacklogDetail(_))
                ) {
                    return false;
                }
                self.active_core_view() != Some(MainView::Charts)
            }
            FocusPane::Side => true,
        }
    }

    pub(in crate::tui) fn reveal_side_panel(&mut self, panel: SidePanel) {
        let was_git_visible = self.git_panel_visible();
        self.active_side_panel = panel;
        // Before the first layout there is no visible panel to switch from.
        if !self.side_panel_visible || self.last_terminal_width.is_none() {
            self.set_side_panel_visible(true);
        }
        self.note_git_panel_visibility(was_git_visible);
        if self.side_panel_visible {
            self.focus_pane = FocusPane::Side;
        }
        if panel == SidePanel::Explorer {
            self.ensure_explorer_index_hydration();
        }
    }

    fn scroll_tab_strip(&mut self, pane_id: u64, delta: isize) {
        self.pane_tree.scroll_tab_strip(pane_id, delta);
    }

    fn handle_side_panel_key(&mut self, key: KeyEvent, app_tx: &mpsc::UnboundedSender<TuiMessage>) {
        match self.active_side_panel {
            SidePanel::Explorer => self.handle_explorer_key(key),
            SidePanel::Git => self.handle_git_panel_key(key, app_tx),
            SidePanel::Backlog => self.handle_backlog_key(key, app_tx),
        }
    }

    fn handle_active_tab_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return Ok(());
        };
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return Ok(());
        };
        self.active_tab = index;
        match self.tabs.get(index).map(|tab| &tab.kind) {
            Some(MainTabKind::Core(view)) => self.handle_core_tab_key(*view, key, app_tx),
            Some(MainTabKind::File(_)) => self.handle_file_tab_key(key),
            Some(MainTabKind::BacklogDetail(_)) => self.handle_backlog_detail_tab_key(key, app_tx),
            Some(MainTabKind::GitDiff(_)) => self.handle_git_diff_tab_key(key),
            Some(MainTabKind::Task(_) | MainTabKind::ActiveTask(_)) => {
                self.handle_tabbed_task_details_key(key, app_tx)
            }
            Some(MainTabKind::CodexSession(_)) => self.handle_codex_session_tab_key(key),
            Some(MainTabKind::Process(_)) => self.handle_process_tab_key(key),
            Some(MainTabKind::UiPreview(_)) => self.handle_ui_preview_tab_key(key, app_tx),
            None => {}
        }
        Ok(())
    }

    fn handle_active_tab_paste(&mut self, text: &str) {
        let Some(tab_id) = self.active_pane_tab_id() else {
            return;
        };
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        self.active_tab = index;
        match self.tabs.get(index).map(|tab| &tab.kind) {
            Some(MainTabKind::Core(view)) => self.handle_core_tab_paste(*view, text),
            Some(MainTabKind::Process(_)) => self.handle_process_tab_paste(text),
            Some(
                MainTabKind::File(_)
                | MainTabKind::BacklogDetail(_)
                | MainTabKind::GitDiff(_)
                | MainTabKind::Task(_)
                | MainTabKind::ActiveTask(_)
                | MainTabKind::UiPreview(_)
                | MainTabKind::CodexSession(_),
            )
            | None => {}
        }
    }

    fn handle_core_tab_paste(&mut self, view: MainView, text: &str) {
        match view {
            MainView::Settings => self.handle_settings_paste(text),
            MainView::Dashboard
            | MainView::ArchivedTasks
            | MainView::Charts
            | MainView::Queue
            | MainView::Doctor => {}
        }
    }

    fn handle_core_tab_key(
        &mut self,
        view: MainView,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if view == MainView::Dashboard
            && key.kind == KeyEventKind::Press
            && key.modifiers == KeyModifiers::ALT
            && self.plan_child_key(key.code)
        {
            return;
        }
        if view == MainView::Dashboard
            && key.modifiers.is_empty()
            && self.notifications.action(key.code)
        {
            return;
        }
        if let Some(scope) = dashboard_card_scope_for_view(view) {
            if is_ctrl_char(key, 'a') {
                self.select_all_dashboard_card_text_for_scope(scope);
                return;
            }
            if is_ctrl_char(key, 'c') {
                self.copy_dashboard_card_text_selection_for_scope(scope);
                return;
            }
        }
        match (view, key.code) {
            (MainView::Dashboard, KeyCode::Down) => self.move_dashboard_selection(1),
            (MainView::Dashboard, KeyCode::Up) => self.move_dashboard_selection(-1),
            (MainView::Dashboard, KeyCode::Right) => self.move_dashboard_selection_horizontal(1),
            (MainView::Dashboard, KeyCode::Left) => self.move_dashboard_selection_horizontal(-1),
            (MainView::Dashboard, KeyCode::Tab) => {
                self.dashboard_focus = self.dashboard_focus.next();
            }
            (MainView::Dashboard, KeyCode::BackTab) => {
                self.dashboard_focus = self.dashboard_focus.previous();
            }
            (MainView::Dashboard, KeyCode::Enter) => self.open_selected_dashboard_task(),
            (MainView::Dashboard, KeyCode::Char('t')) => self.open_selected_dashboard_terminal(),
            (MainView::Dashboard, KeyCode::Char('a')) => {
                self.confirm_abort_selected_dashboard_task();
            }
            (MainView::Dashboard, KeyCode::Char('f')) if key.modifiers.is_empty() => {
                self.toggle_selected_dashboard_favorite()
            }
            (MainView::Queue, _) if is_fix_key(key) => {
                self.launch_fix(self.queue_fix(), app_tx);
            }
            (MainView::Dashboard, KeyCode::Char('r')) => {
                self.resume_selected_dashboard_task(app_tx)
            }
            (MainView::Dashboard, KeyCode::Char('p')) => self.confirm_apply_selected_run(),
            (MainView::Dashboard, KeyCode::Char('o')) => {
                self.open_queue_for_selected_dashboard_task()
            }
            (MainView::Dashboard, KeyCode::Char('c')) => self.confirm_cleanup_selected_run(),
            (MainView::Dashboard, KeyCode::Char('d')) => self.open_core_tab(MainView::Doctor),
            (MainView::ArchivedTasks, KeyCode::Down) => self.move_archived_tasks_selection(1),
            (MainView::ArchivedTasks, KeyCode::Up) => self.move_archived_tasks_selection(-1),
            (MainView::ArchivedTasks, KeyCode::Right) => {
                self.move_archived_tasks_selection_horizontal(1)
            }
            (MainView::ArchivedTasks, KeyCode::Left) => {
                self.move_archived_tasks_selection_horizontal(-1)
            }
            (MainView::ArchivedTasks, KeyCode::Enter) => self.open_selected_archived_task(),
            (MainView::ArchivedTasks, KeyCode::Char('t')) => self.open_selected_archived_terminal(),
            (MainView::ArchivedTasks, KeyCode::Char('f')) if key.modifiers.is_empty() => {
                self.toggle_selected_archived_task_favorite()
            }
            (MainView::ArchivedTasks, KeyCode::Char('r')) => {
                self.resume_selected_archived_task(app_tx)
            }
            (MainView::ArchivedTasks, KeyCode::Char('p')) => {
                self.confirm_apply_selected_archived_task()
            }
            (MainView::ArchivedTasks, KeyCode::Char('o')) => {
                self.open_queue_for_selected_archived_task()
            }
            (MainView::ArchivedTasks, KeyCode::Char('c')) => {
                self.confirm_cleanup_selected_archived_task()
            }
            (MainView::Charts, _) => self.handle_charts_key(key),
            (MainView::Queue, KeyCode::Down) => self.move_queue_selection(1),
            (MainView::Queue, KeyCode::Up) => self.move_queue_selection(-1),
            (MainView::Queue, KeyCode::Char('r')) => {
                self.refresh_queue();
                self.status_message = Some("queue refreshed".to_owned());
            }
            (MainView::Queue, KeyCode::Enter) | (MainView::Queue, KeyCode::Char('t')) => {
                self.retry_selected_queue_item(app_tx)
            }
            (MainView::Queue, KeyCode::Char('y')) => {
                self.confirm_selected_queue_item();
                self.start_queue_worker_if_needed(app_tx);
            }
            (MainView::Queue, KeyCode::Char('c')) => self.cancel_selected_queue_item(),
            (MainView::Settings, _) => self.handle_settings_key_with_tx(key, app_tx),
            _ => {}
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn handle_mouse_event(&mut self, mouse: MouseEvent) {
        let (app_tx, _) = mpsc::unbounded_channel();
        let (log_tx, _) = mpsc::unbounded_channel();
        let _ = self.handle_mouse_event_with_channels(mouse, &app_tx, &log_tx);
    }

    pub(super) fn image_press_valid(&self, press: &ImagePress) -> bool {
        let (x, y) = press.position;
        press.tab == self.active_tab_id()
            && press.modal == self.current_visible_modal_dialog()
            && self.document_link_visible(x, y)
            && self.images.press(x, y, press.modal.is_some()) == Some(&press.target)
    }

    fn document_link_visible(&self, x: u16, y: u16) -> bool {
        !self.non_footer_transient_overlay_open()
            && self.harness_limits_overlay.is_none()
            && !self.tree.open
            && self.pending_quit.is_none()
            && self.onboarding.is_none()
            && self.recovery_picker.is_none()
            && !self.notifications.details_open()
            && self.opencode_view.is_none()
            && !self.review_effort_picker_open()
            && !self
                .layout
                .new_output_hits
                .iter()
                .any(|(area, _, _)| point_in_rect(x, y, *area))
            && !self
                .layout
                .composer_dialog_notice_hit
                .is_some_and(|area| point_in_rect(x, y, area))
    }

    pub(in crate::tui) fn handle_mouse_event_with_channels(
        &mut self,
        mouse: MouseEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        // Only the next matching release can complete a click. A drag,
        // scroll or release consumed by an overlay also clears the press.
        let image_press = self.mouse.image_press.take();
        if self.pending_quit.is_some() {
            return Ok(false);
        }
        if matches!(
            mouse.kind,
            MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight
                | MouseEventKind::Drag(_)
        ) {
            self.mark_tui_state_dirty_debounced(Instant::now());
        }
        self.dismiss_superseded_subtask_details();
        self.dismiss_superseded_dashboard_progress_dialog();
        if self.tree.open {
            return Ok(false);
        }
        if self.route_subtasks_input(|app| app.subtasks_mouse(mouse)) {
            return Ok(false);
        }
        if self.route_subtask_details_input(|app| app.subtask_details_mouse(mouse)) {
            return Ok(false);
        }
        if self.route_dashboard_progress_input(|app| app.dashboard_progress_mouse(mouse)) {
            return Ok(false);
        }
        // Dismiss before testing any underlying controls, including the tree
        // button and the pending-dialog notice in the composer header.
        if matches!(self.composer.popover, Some(ComposerPopover::Difficulty(_)))
            && self.select_visible_modal_dialog().is_none()
        {
            if let MouseEventKind::Down(button) = mouse.kind {
                match self
                    .popover_hit_at(mouse.column, mouse.row)
                    .map(|hit| hit.kind)
                {
                    Some(PopoverHitKind::ComposerWorkflowDifficulty(index)) => {
                        if button == MouseButton::Left {
                            self.confirm_difficulty(index);
                        }
                    }
                    Some(PopoverHitKind::ComposerWorkflowDifficultyBody) => {}
                    _ => self.handle_composer_popover_key(KeyEvent::new(
                        KeyCode::Esc,
                        KeyModifiers::NONE,
                    )),
                }
            }
            return Ok(false);
        }
        if matches!(
            self.composer.popover,
            Some(ComposerPopover::PlanAuxiliary(_))
        ) && self.select_visible_modal_dialog().is_none()
        {
            if let MouseEventKind::Down(button) = mouse.kind {
                match self
                    .popover_hit_at(mouse.column, mouse.row)
                    .map(|hit| hit.kind)
                {
                    Some(PopoverHitKind::ComposerWorkflowPlanAuxiliaryToggle) => {
                        if button == MouseButton::Left {
                            self.confirm_plan_auxiliary_toggle();
                        }
                    }
                    Some(PopoverHitKind::ComposerWorkflowPlanAuxiliaryBody) => {}
                    _ => {
                        self.dismiss_plan_auxiliary_dialog();
                    }
                }
            }
            return Ok(false);
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && self
                .tree
                .hit
                .is_some_and(|rect| point_in_rect(mouse.column, mouse.row, rect))
            && self.select_visible_modal_dialog().is_none()
            && self.command_palette.is_none()
        {
            self.open_tree(app_tx);
            return Ok(false);
        }
        if !self.notice_obstructed() && self.notifications.mouse(mouse) {
            return Ok(false);
        }
        if self.opencode_view.is_some() && self.select_visible_modal_dialog().is_none() {
            return Ok(false);
        }
        if self.git_view.menu.is_some() && self.select_visible_modal_dialog().is_none() {
            self.git_menu_mouse(mouse, app_tx);
            return Ok(false);
        }
        if self.plan_mouse(mouse, app_tx)? {
            return Ok(false);
        }
        if self.review_picker.is_some() && self.select_visible_modal_dialog().is_none() {
            self.review_mouse(mouse, app_tx)?;
            return Ok(false);
        }
        if self.ui_preview_picker.is_some() && self.select_visible_modal_dialog().is_none() {
            self.ui_preview_mouse(mouse, app_tx)?;
            return Ok(false);
        }
        if self.recovery_picker.is_some() && self.select_visible_modal_dialog().is_none() {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.recovery_picker = None;
            }
            return Ok(false);
        }
        if self
            .pending_user_question_dialog()
            .is_some_and(|question| self.user_question_submission_pending_for(&question.key))
        {
            return Ok(false);
        }
        if self.onboarding.is_some() {
            let over_body = self
                .layout
                .onboarding_body_hit
                .is_some_and(|hit| point_in_rect(mouse.column, mouse.row, hit.body_area));
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.click_onboarding(mouse.column, mouse.row, app_tx)?
                }
                MouseEventKind::ScrollDown if over_body => {
                    self.scroll_onboarding_body_by_mouse(1);
                }
                MouseEventKind::ScrollUp if over_body => {
                    self.scroll_onboarding_body_by_mouse(-1);
                }
                _ => {}
            }
            return Ok(false);
        }
        if self.select_visible_modal_dialog().is_none() {
            if self.progress_dialog.is_some() {
                match mouse.kind {
                    MouseEventKind::ScrollDown => self.progress_key(KeyCode::Down),
                    MouseEventKind::ScrollUp => self.progress_key(KeyCode::Up),
                    MouseEventKind::Down(MouseButton::Left) => self.progress_dialog_mouse(mouse),
                    _ => {}
                }
                return Ok(false);
            }
            if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && !self.non_footer_transient_overlay_open()
                && self.harness_limits_overlay.is_none()
            {
                if !self.plan_visible()
                    && let Some((id, request, rect)) = self.layout.reply_hit
                    && point_in_rect(mouse.column, mouse.row, rect)
                {
                    self.copy_reply(id, request, app_tx);
                    return Ok(false);
                }
                if let Some(progress_hit) = self.dashboard_progress_hit_at(mouse.column, mouse.row)
                {
                    // A stale label still owns the click until the next frame.
                    self.open_dashboard_progress_dialog(progress_hit);
                    return Ok(false);
                }
                if let Some(inline_hit) =
                    self.dashboard_inline_progress_hit_at(mouse.column, mouse.row)
                {
                    if self.toggle_dashboard_inline_progress_agent(mouse.column, mouse.row)
                        == Some(true)
                    {
                        return Ok(false);
                    }
                    self.activate_tab_by_id(inline_hit.tab_id);
                    self.focus_pane(inline_hit.pane_id);
                    self.dashboard_focus = DashboardFocus::Timeline;
                    self.select_task_card_in_scope(
                        TaskDetailHitScope::Dashboard,
                        inline_hit.selection,
                    );
                    return Ok(false);
                }
                let hit = self
                    .layout
                    .progress_hits
                    .iter()
                    .find(|(area, _)| point_in_rect(mouse.column, mouse.row, *area))
                    .map(|(_, id)| *id);
                if hit.is_some_and(|id| {
                    self.agent_progress_progress(id)
                        .is_some_and(|progress| progress.has_dialog_content())
                }) {
                    self.progress_dialog = hit.map(|id| (id, ProgressViewState::default()));
                    return Ok(false);
                }
            }
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Right)
            && mouse.modifiers.is_empty()
            && self.handle_right_click_text_copy(mouse.column, mouse.row)
        {
            return Ok(false);
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Right)
                if mouse.modifiers.is_empty()
                    && point_in_area(self.layout.composer_prompt, mouse.column, mouse.row)
                    && !self.modal_dialogs_visible()
                    && !self.non_footer_transient_overlay_open()
                    && self.harness_limits_overlay.is_none() =>
            {
                self.focus_pane = FocusPane::Composer;
                self.composer.focus = ComposerFocus::Prompt;
                self.composer.reset_selection_preferred_column();
                self.composer.reset_caret_blink();
                self.paste_composer_clipboard(app_tx);
                Ok(false)
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.mouse.file_press = None;
                self.clear_error_message();
                let modal = self.current_visible_modal_dialog();
                if let Some(hit) = self.images.press(mouse.column, mouse.row, modal.is_some())
                    && self.document_link_visible(mouse.column, mouse.row)
                    && mouse.modifiers.is_empty()
                {
                    self.mouse.image_press = Some(ImagePress {
                        position: (mouse.column, mouse.row),
                        tab: self.active_tab_id(),
                        modal,
                        target: hit.clone(),
                    });
                }
                self.handle_mouse_down(mouse, app_tx, log_tx)
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(press) = image_press
                    && mouse.modifiers.is_empty()
                    && press.position == (mouse.column, mouse.row)
                    && self.image_press_valid(&press)
                    && !self
                        .dialog_body_selection
                        .as_ref()
                        .is_some_and(|s| s.dragging && s.has_selection())
                    && !self
                        .codex_session_transcript_selection
                        .as_ref()
                        .is_some_and(|s| s.dragging && s.has_selection())
                {
                    self.activate_document_link(mouse.column, mouse.row);
                }
                let was_resizing =
                    self.mouse.resizing_side_panel || self.mouse.resizing_git_history;
                self.handle_pending_dashboard_card_click(mouse.column, mouse.row, app_tx, log_tx)?;
                self.release_dialog_file(mouse.column, mouse.row);
                self.finish_dialog_body_selection_drag();
                self.release_plan_control(mouse.column, mouse.row);
                self.finish_dashboard_card_text_selection_drag();
                self.finish_codex_session_transcript_selection_drag();
                self.finish_composer_selection_drag();
                self.workflow_steering.finish_drag();
                self.mouse.dragging_tab_id = None;
                self.mouse.resizing_side_panel = false;
                self.mouse.resizing_git_history = false;
                if was_resizing {
                    self.persist_tui_state();
                }
                Ok(false)
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.cancel_plan_press();
                self.handle_mouse_drag(mouse.column, mouse.row);
                Ok(false)
            }
            MouseEventKind::ScrollDown => {
                self.handle_mouse_wheel(mouse.column, mouse.row, 1);
                Ok(false)
            }
            MouseEventKind::ScrollUp => {
                self.handle_mouse_wheel(mouse.column, mouse.row, -1);
                Ok(false)
            }
            MouseEventKind::ScrollRight => {
                if self
                    .layout
                    .composer_workflow_preview_area
                    .is_some_and(|area| point_in_rect(mouse.column, mouse.row, area))
                {
                    self.scroll_composer_workflow_preview(1);
                } else if let Some(pane) = self.pane_tab_strip_at(mouse.column, mouse.row) {
                    self.scroll_tab_strip(pane.id, 1);
                }
                Ok(false)
            }
            MouseEventKind::ScrollLeft => {
                if self
                    .layout
                    .composer_workflow_preview_area
                    .is_some_and(|area| point_in_rect(mouse.column, mouse.row, area))
                {
                    self.scroll_composer_workflow_preview(-1);
                } else if let Some(pane) = self.pane_tab_strip_at(mouse.column, mouse.row) {
                    self.scroll_tab_strip(pane.id, -1);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    fn handle_right_click_text_copy(&mut self, column: u16, row: u16) -> bool {
        if self.current_visible_modal_dialog().is_some() {
            return self.copy_visible_dialog_selection_at(column, row);
        }
        if self.plan_visible()
            || self.non_footer_transient_overlay_open()
            || self.harness_limits_overlay.is_some()
        {
            return true;
        }
        if let Some(hit) = self.task_output_action_hit_at(column, row)
            && matches!(
                hit.action,
                TaskOutputAction::Steering(composer::steering::Action::Prompt)
            )
        {
            self.steering_right_click(hit.tab_id);
            return true;
        }
        if self
            .layout
            .composer_prompt
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            if self.prompt_has_selection() {
                self.composer.reset_selection_preferred_column();
                self.copy_selected_composer_text();
                return true;
            }
            return false;
        }
        if let Some(hit) = self.dashboard_card_text_body_hit_at(column, row) {
            let over_control = self.main_content_hit_at(column, row).is_some_and(|hit| {
                matches!(
                    hit.kind,
                    MainContentHitKind::DashboardAction { .. }
                        | MainContentHitKind::DashboardStepOutput { .. }
                        | MainContentHitKind::DashboardSubtaskBadge { .. }
                        | MainContentHitKind::Difficulty(..)
                )
            });
            if !over_control
                && self
                    .dashboard_card_text_selection
                    .as_ref()
                    .is_some_and(|selection| {
                        selection.target == hit.target && selection.has_selection()
                    })
            {
                self.copy_dashboard_card_text_selection_for_target(hit.target);
            }
            return true;
        }
        if let Some(hit) = self
            .layout
            .codex_session_transcript_body_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
        {
            let over_control = self
                .layout
                .main_content_hits
                .iter()
                .rev()
                .find(|hit| point_in_rect(column, row, hit.area))
                .is_some_and(|hit| matches!(hit.kind, MainContentHitKind::TranscriptFold(_)))
                || self
                    .layout
                    .new_output_hits
                    .iter()
                    .any(|(area, _, _)| point_in_rect(column, row, *area));
            if !over_control
                && self
                    .codex_session_transcript_selection
                    .as_ref()
                    .is_some_and(|selection| {
                        selection.tab_id == hit.tab_id && selection.has_selection()
                    })
            {
                self.copy_codex_session_transcript_selection(hit.tab_id);
            }
            return true;
        }
        false
    }

    fn copy_visible_dialog_selection_at(&mut self, column: u16, row: u16) -> bool {
        let Some(selection) = self.dialog_body_selection.as_ref() else {
            return true;
        };
        if !selection.has_selection() {
            return true;
        }
        let target = selection.target.clone();
        if let Some(target) = self.dialog_body_right_click_copy_target(&target, column, row) {
            self.copy_dialog_body_selection(target);
        }
        true
    }

    fn handle_mouse_down(
        &mut self,
        mouse: MouseEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        let (column, row) = (mouse.column, mouse.row);
        if self.pending_quit.is_some() {
            return Ok(false);
        }
        if self
            .layout
            .composer_dialog_notice_hit
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.reveal_pending_modal_dialogs();
            return Ok(false);
        }
        if let Some(should_quit) = self.handle_visible_modal_mouse_down(mouse, app_tx, log_tx)? {
            return Ok(should_quit);
        }
        if self.prompt_confirmation_open() {
            if let Some(hit) = self.prompt_modal_hit_at(column, row) {
                self.handle_prompt_mouse_down(hit, column, row);
            }
            return Ok(false);
        }
        if self.handle_composer_workflow_profiles_mouse_down(column, row) {
            return Ok(false);
        }
        if mouse.modifiers.contains(KeyModifiers::CONTROL)
            && self.document_link_visible(column, row)
            && self.activate_document_link(column, row)
        {
            return Ok(false);
        }
        self.clear_codex_session_transcript_selection_on_outside_mouse_down(column, row);
        self.clear_dashboard_card_text_selection_on_outside_mouse_down(column, row);

        if self.branch_picker.is_some() {
            self.handle_branch_picker_mouse_down(column, row, app_tx);
            return Ok(false);
        }
        if self.project_picker.is_some() {
            self.handle_project_picker_mouse_down(column, row, app_tx);
            return Ok(false);
        }

        if self.handle_footer_field_mouse_down(column, row, app_tx) {
            return Ok(false);
        }

        match self.handle_popover_mouse_down(column, row, app_tx) {
            PopoverMouseResult::Consumed => return Ok(false),
            PopoverMouseResult::Dismissed | PopoverMouseResult::None => {}
        }

        if self.handle_composer_control_mouse_down(column, row) {
            return Ok(false);
        }

        if self.handle_resize_mouse_down(column, row) {
            return Ok(false);
        }

        if self.handle_activity_rail_mouse_down(column, row) {
            return Ok(false);
        }

        if self.handle_tab_strip_mouse_down(column, row) {
            return Ok(false);
        }

        if self.handle_ui_preview_mouse_down(column, row, app_tx) {
            return Ok(false);
        }

        if self.handle_backlog_detail_mouse_down(column, row, app_tx) {
            return Ok(false);
        }

        if self.handle_side_panel_mouse_down(column, row, app_tx) {
            return Ok(false);
        }

        self.handle_main_content_mouse_down(column, row, app_tx, log_tx)
    }

    fn clear_dashboard_card_text_selection_on_outside_mouse_down(&mut self, column: u16, row: u16) {
        let Some(selection) = self.dashboard_card_text_selection.as_ref() else {
            self.mouse.pending_dashboard_card_click = None;
            return;
        };
        let target = selection.target;
        let plain_selected_card_hit = self.main_content_hit_at(column, row).is_some_and(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardCard(selection)
                    if hit.pane_id == target.pane_id
                        && hit.tab_id == target.tab_id
                        && hit.scope == target.scope
                        && selection == target.selection
            )
        });
        let inside_selected_body = plain_selected_card_hit
            && self
                .dashboard_card_text_body_hit_at(column, row)
                .is_some_and(|hit| hit.target == target);
        if !inside_selected_body {
            self.dashboard_card_text_selection = None;
            self.mouse.pending_dashboard_card_click = None;
        }
    }

    fn handle_pending_dashboard_card_click(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        let Some(target) = self.mouse.pending_dashboard_card_click else {
            return Ok(());
        };
        let Some(hit) = self.main_content_hit_at(column, row) else {
            self.mouse.pending_dashboard_card_click = None;
            return Ok(());
        };
        let same_plain_card = matches!(
            hit.kind,
            MainContentHitKind::DashboardCard(selection)
                if hit.pane_id == target.pane_id
                    && hit.tab_id == target.tab_id
                    && hit.scope == target.scope
                    && selection == target.selection
        );
        if same_plain_card {
            self.handle_main_content_click(hit, app_tx, log_tx)?;
        }
        self.mouse.pending_dashboard_card_click = None;
        Ok(())
    }

    fn handle_visible_modal_mouse_down(
        &mut self,
        mouse: MouseEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<Option<bool>> {
        let Some(visible_modal_dialog) = self.select_visible_modal_dialog() else {
            return Ok(None);
        };
        let (column, row) = (mouse.column, mouse.row);
        if self.model_picker_hint_click_at(column, row) {
            return Ok(Some(false));
        }
        let ctrl = mouse.modifiers.contains(KeyModifiers::CONTROL)
            && self.document_link_visible(column, row);
        match visible_modal_dialog {
            VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                self.clear_transient_overlays();
                if let Some(question) = self.pending_user_question_dialog() {
                    if let Some(panel) = question
                        .explain_id()
                        .and_then(|id| self.explanations.get(&id))
                        && point_in_rect(column, row, panel.button)
                    {
                        self.explain_action(&question, app_tx);
                        return Ok(Some(false));
                    }
                    if self.layout.explanation_hit.as_ref().is_some_and(|hit| {
                        hit.key == question.key && point_in_rect(column, row, hit.area)
                    }) {
                        return Ok(Some(false));
                    }
                }
                if self.handle_user_question_details_mouse_down(column, row) {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(Some(false));
                }
                if self.plan_dialog_mouse(false, column, row, None)
                    || (ctrl && self.activate_document_link(column, row))
                    || self.handle_review_checkbox_mouse_down(column, row)
                    || self.handle_dialog_body_selection_mouse_down(column, row)
                {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(Some(false));
                }
                if self.handle_approval_button_mouse_down(column, row, app_tx, log_tx)?
                    || self.handle_user_question_option_mouse_down(column, row, app_tx, log_tx)?
                {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(Some(false));
                }
                self.sync_modal_dialog_reveal_override();
                Ok(Some(false))
            }
            VisibleModalDialog::Confirmation => {
                let should_quit =
                    self.handle_confirmation_mouse_down(column, row, app_tx, log_tx)?;
                self.sync_modal_dialog_reveal_override();
                Ok(Some(should_quit))
            }
            VisibleModalDialog::StepFailure => {
                self.clear_transient_overlays();
                if (ctrl && self.activate_document_link(column, row))
                    || self.handle_dialog_body_selection_mouse_down(column, row)
                {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(Some(false));
                }
                self.handle_step_failure_dialog_mouse_down(column, row);
                self.sync_modal_dialog_reveal_override();
                Ok(Some(false))
            }
            VisibleModalDialog::CompletionResult => {
                self.clear_transient_overlays();
                if self.plan_dialog_mouse(true, column, row, None)
                    || (ctrl && self.activate_document_link(column, row))
                    || self.handle_dialog_body_selection_mouse_down(column, row)
                {
                    self.sync_modal_dialog_reveal_override();
                    return Ok(Some(false));
                }
                self.handle_completion_result_dialog_mouse_down(column, row);
                self.sync_modal_dialog_reveal_override();
                Ok(Some(false))
            }
            VisibleModalDialog::FeatureSuggestions => {
                self.clear_transient_overlays();
                if !ctrl || !self.activate_document_link(column, row) {
                    self.handle_feature_suggestions_dialog_mouse_down(column, row, app_tx);
                }
                self.sync_modal_dialog_reveal_override();
                Ok(Some(false))
            }
            VisibleModalDialog::AuditFindings => {
                self.clear_transient_overlays();
                if !ctrl || !self.activate_document_link(column, row) {
                    self.handle_audit_findings_dialog_mouse_down(column, row, app_tx);
                }
                self.sync_modal_dialog_reveal_override();
                Ok(Some(false))
            }
        }
    }

    fn handle_footer_field_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if let Some(confirmation) = self
            .harness_limits_overlay
            .as_ref()
            .and_then(|overlay| overlay.confirmation.as_ref())
        {
            if let Some(hit) = confirmation
                .hits
                .iter()
                .find(|hit| point_in_rect(column, row, hit.area))
            {
                self.finish_banked_reset_confirmation(hit.button, app_tx);
            }
            return true;
        }
        if self.harness_limits_overlay.is_some()
            && self
                .layout
                .banked_reset_hits
                .iter()
                .any(|area| point_in_rect(column, row, *area))
        {
            self.confirm_banked_reset();
            return true;
        }
        if self.active_codex_session_has_pending_request() {
            self.harness_limits_overlay = None;
        } else if let Some(hit) = self.footer_field_hit_at(column, row)
            && hit.field == FooterField::HarnessLimits
        {
            self.open_limits_view(hit.area, hit.view);
            return true;
        } else if let Some(hit) = self.footer_field_hit_at(column, row)
            && hit.field == FooterField::Workspace
        {
            self.open_project_picker(hit.area, app_tx);
            return true;
        } else if let Some(hit) = self.footer_field_hit_at(column, row)
            && hit.field == FooterField::GitBranch
        {
            self.open_branch_picker(hit.area);
            return true;
        } else if let Some(hit) = self.footer_field_hit_at(column, row)
            && hit.field == FooterField::Worktrees
        {
            self.worktree_prune_confirmation_anchor = Some(hit.area);
            self.confirm_prune_idle_worktrees();
            return true;
        }
        if let Some(overlay) = &self.harness_limits_overlay {
            if overlay
                .area
                .is_some_and(|area| point_in_rect(column, row, area))
            {
                return true;
            }
            self.harness_limits_overlay = None;
            return true;
        }
        false
    }

    pub(in crate::tui) fn open_limits_view(&mut self, anchor: Rect, view: LimitsView) {
        self.clear_transient_overlays();
        self.layout.banked_reset_hits.clear();
        // Explicit inspection is its own demand: opening a view (or the
        // overview) requests reads for the shown providers even when they
        // are not in live demand for the footer.
        if self.owns_workspace() && matches!(view, LimitsView::Claude | LimitsView::Overview) {
            self.claude_limits.next = None;
        }
        if self.owns_workspace() && self.muse_limits.shows_in(view) {
            self.muse_limits.on_open(crate::muse::usage::now());
        }
        if self.agy_limits.shows_in(view) {
            self.agy_limits.on_open();
        }
        if self.opencode_limits.shows_in(view) {
            self.opencode_limits
                .on_open(OffsetDateTime::now_utc().unix_timestamp());
        }
        if (view == LimitsView::Overview || view == LimitsView::Copilot) && self.owns_workspace() {
            self.copilot_limits.open();
        }
        self.harness_limits_overlay = Some(HarnessLimitsOverlay {
            codex_read_due: matches!(view, LimitsView::Codex | LimitsView::Overview)
                && self.owns_workspace()
                && !self.harness_limits_pending
                && self.codex_limits_need_refresh(),
            anchor,
            view,
            ..Default::default()
        });
    }

    fn handle_harness_limits_overlay_key(
        &mut self,
        key: KeyEvent,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        let Some(overlay) = self.harness_limits_overlay.as_mut() else {
            return false;
        };
        if let Some(confirmation) = &mut overlay.confirmation {
            match key.code {
                KeyCode::Esc => overlay.confirmation = None,
                KeyCode::Up => {
                    confirmation.message_scroll = confirmation.message_scroll.saturating_sub(1)
                }
                KeyCode::Down => {
                    confirmation.message_scroll = confirmation.message_scroll.saturating_add(1)
                }
                KeyCode::Home => confirmation.message_scroll = 0,
                KeyCode::End => confirmation.message_scroll = usize::MAX,
                // Buffered input must not select or activate a button before its first paint.
                _ if confirmation.hits.is_empty() => {}
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    confirmation.focus = match confirmation.focus {
                        ConfirmationButton::Confirm => ConfirmationButton::Cancel,
                        ConfirmationButton::Cancel => ConfirmationButton::Confirm,
                    };
                }
                KeyCode::Enter => {
                    let button = confirmation.focus;
                    self.finish_banked_reset_confirmation(button, app_tx);
                }
                _ => {}
            }
            return true;
        }
        let scroll = match key.code {
            KeyCode::Enter => {
                if overlay.view == LimitsView::Codex || !self.layout.banked_reset_hits.is_empty() {
                    self.confirm_banked_reset();
                }
                return true;
            }
            KeyCode::Esc => {
                self.harness_limits_overlay = None;
                return true;
            }
            KeyCode::Up => overlay.scroll.saturating_sub(1),
            KeyCode::Down => overlay.scroll.saturating_add(1),
            KeyCode::PageUp => overlay.scroll.saturating_sub(overlay.viewport_rows.max(1)),
            KeyCode::PageDown => overlay.scroll.saturating_add(overlay.viewport_rows.max(1)),
            KeyCode::Home => 0,
            KeyCode::End => overlay.max_scroll,
            _ => return false,
        };
        self.scroll_harness_limits_overlay_to(scroll);
        true
    }

    fn scroll_harness_limits_overlay_to(&mut self, scroll: usize) {
        if let Some(overlay) = self.harness_limits_overlay.as_mut() {
            let scroll = scroll.min(overlay.max_scroll);
            if scroll != overlay.scroll {
                overlay.scroll = scroll;
                self.layout.banked_reset_hits.clear();
            }
        }
    }

    fn handle_composer_control_mouse_down(&mut self, column: u16, row: u16) -> bool {
        if let Some(hit) = self.codex_composer_control_hit_at(column, row) {
            self.activate_tab_by_id(hit.tab_id);
            if hit.enabled && !self.confirm_acp_stop(hit.tab_id) {
                self.stop_codex_session_turn(hit.tab_id);
            }
            return true;
        }

        if point_in_area(self.layout.composer, column, row) {
            self.handle_composer_mouse_down(column, row);
            return true;
        }
        self.composer.clear_selection();
        false
    }

    fn handle_resize_mouse_down(&mut self, column: u16, row: u16) -> bool {
        if self.layout.side_splitter_x == Some(column) {
            self.mouse.resizing_side_panel = true;
            return true;
        }
        if self.active_side_panel == SidePanel::Git
            && point_in_area(self.layout.side_panel, column, row)
            && self.layout.git_history_splitter_y == Some(row)
        {
            self.mouse.resizing_git_history = true;
            return true;
        }
        false
    }

    fn handle_activity_rail_mouse_down(&mut self, column: u16, row: u16) -> bool {
        if point_in_area(self.layout.activity_rail, column, row) {
            if let Some(hit) = self
                .layout
                .activity_rail_hits
                .iter()
                .find(|hit| hit.y == row)
                .cloned()
            {
                self.activate_activity_rail_item(hit.item);
            }
            return true;
        }
        false
    }

    pub(in crate::tui) fn handle_tab_strip_mouse_down(&mut self, column: u16, row: u16) -> bool {
        if let Some(pane) = self.pane_tab_strip_at(column, row) {
            if let Some(hit) = self.tab_hit_at(column, row) {
                if column == hit.close_x {
                    self.close_tab_by_id(hit.id);
                    return true;
                }
                let double = self.record_click(ClickTarget::TabTitle(hit.id));
                self.activate_document_tab(hit.id, TabOpenMode::sidebar(double));
                self.mouse.dragging_tab_id = Some(hit.id);
            } else {
                self.focus_pane(pane.id);
            }
            return true;
        }
        false
    }

    fn handle_side_panel_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if point_in_area(self.layout.side_panel, column, row) {
            if self.active_side_panel == SidePanel::Backlog && self.backlog_sync_hit_at(column, row)
            {
                let _started = self.start_github_sync(app_tx);
                return true;
            }
            self.focus_pane = FocusPane::Side;
            match self.active_side_panel {
                SidePanel::Explorer => self.handle_explorer_row_click(row),
                SidePanel::Backlog => {
                    if let Some(hit) = self.backlog_action_hit_at(column, row) {
                        self.run_backlog_action_hit(hit, app_tx);
                    } else {
                        self.handle_backlog_row_click(row);
                    }
                }
                SidePanel::Git => {
                    if let Some(hit) = self.git_action_hit_at(column, row) {
                        self.run_git_action_hit(hit, app_tx);
                    } else if self.layout.git_history_splitter_y.is_some_and(|y| row > y) {
                        self.handle_git_history_row_click(row);
                    } else {
                        self.handle_git_row_click(row);
                    }
                }
            }
            return true;
        }
        false
    }

    fn handle_main_content_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if point_in_area(self.layout.main_content, column, row) {
            if let Some(hit) = self.warning_close_hit_at(column, row) {
                self.dismiss_warnings(&hit.warnings);
                return Ok(false);
            }
            if let Some(hit) = self.git_diff_control_hit_at(column, row) {
                self.activate_tab_by_id(hit.tab_id);
                if hit.enabled {
                    match hit.action {
                        GitDiffControlAction::LayoutAuto => {
                            self.set_git_diff_tab_layout(hit.tab_id, GitDiffLayoutMode::Auto)
                        }
                        GitDiffControlAction::LayoutSplit => {
                            self.set_git_diff_tab_layout(hit.tab_id, GitDiffLayoutMode::Split)
                        }
                        GitDiffControlAction::LayoutUnified => {
                            self.set_git_diff_tab_layout(hit.tab_id, GitDiffLayoutMode::Unified)
                        }
                        GitDiffControlAction::ToggleCollapse => {
                            self.toggle_git_diff_tab_collapse(hit.tab_id)
                        }
                        GitDiffControlAction::PreviousHunk => {
                            self.navigate_git_diff_tab_hunk(hit.tab_id, -1)
                        }
                        GitDiffControlAction::NextHunk => {
                            self.navigate_git_diff_tab_hunk(hit.tab_id, 1)
                        }
                    }
                }
                return Ok(false);
            }
            if let Some(hit) = self.git_diff_fold_hit_at(column, row) {
                self.activate_tab_by_id(hit.tab_id);
                self.reveal_git_diff_tab_fold(hit.tab_id, hit.display_index, hit.direction);
                return Ok(false);
            }
            if let Some(hit) = self.git_diff_row_hit_at(column, row) {
                self.activate_tab_by_id(hit.tab_id);
                self.select_git_diff_tab_row(hit.tab_id, hit.display_index);
                return Ok(false);
            }
            if let Some(&(_, tab_id, target)) = self
                .layout
                .new_output_hits
                .iter()
                .find(|(area, _, _)| point_in_rect(column, row, *area))
            {
                if self.active_tab_id() != Some(tab_id) {
                    self.activate_tab_by_id(tab_id);
                    if self.active_tab_id() != Some(tab_id) {
                        return Ok(false);
                    }
                    self.focus_pane = FocusPane::Main;
                    self.set_task_output_focus(tab_id, TaskOutputFocus::Content);
                }
                self.codex_session_transcript_selection = None;
                self.mouse.pending_codex_session_fold_click = None;
                match target {
                    NewOutputTarget::Chat => self.follow_chat_tail(tab_id),
                    NewOutputTarget::Live => self.follow_live_tail(tab_id),
                    NewOutputTarget::Artifact(max) => self.follow_artifact_tail(tab_id, max),
                }
                return Ok(false);
            }
            if self.handle_codex_session_transcript_mouse_down(column, row) {
                return Ok(false);
            }
            if let Some(hit) = self.task_output_action_hit_at(column, row) {
                self.activate_tab_by_id(hit.tab_id);
                if hit.enabled {
                    match hit.action {
                        TaskOutputAction::Steering(action) => {
                            self.steering_action(hit.tab_id, action, column, row)
                        }
                        TaskOutputAction::Continue => self.continue_task_output(hit.tab_id),
                        TaskOutputAction::OpenArtifactsFolder => {
                            self.open_task_artifacts_folder(hit.tab_id)
                        }
                        TaskOutputAction::CopySelectedArtifactFile => {
                            self.copy_selected_artifact_file(hit.tab_id)
                        }
                    }
                }
                return Ok(false);
            }
            if let Some(hit) = self.prompt_hit_at(column, row) {
                self.handle_prompt_mouse_down(hit, column, row);
                return Ok(false);
            }
            if let Some(hit) = self.main_content_hit_at(column, row) {
                if matches!(hit.kind, MainContentHitKind::DashboardSubtaskBadge { .. }) {
                    self.mouse.pending_dashboard_card_click = None;
                    self.mouse.last_click = None;
                    self.open_subtask_details_from_badge(&hit);
                    return Ok(false);
                }
                if matches!(hit.kind, MainContentHitKind::DashboardCard(_)) {
                    self.activate_tab_by_id(hit.tab_id);
                    self.handle_dashboard_card_text_mouse_down(&hit, column, row);
                    return Ok(false);
                }
                self.handle_main_content_click(hit, app_tx, log_tx)?;
                return Ok(false);
            }
            if let Some(pane) = self.pane_hit_at(column, row) {
                self.focus_pane(pane.id);
            } else {
                self.focus_pane = FocusPane::Main;
            }
        }
        Ok(false)
    }

    fn activate_activity_rail_item(&mut self, item: ActivityRailItem) {
        self.settings.popover = None;
        self.restore_committed_theme();
        self.composer.popover = None;
        if let Some(panel) = item.side_panel() {
            if self.side_panel_visible && self.active_side_panel == panel {
                self.set_side_panel_visible(false);
            } else {
                self.reveal_side_panel(panel);
            }
        } else if let Some(view) = item.main_view() {
            self.open_core_tab(view);
        }
    }

    fn handle_mouse_drag(&mut self, column: u16, row: u16) {
        if self.handle_dialog_body_selection_mouse_drag(column, row) {
            return;
        }
        if self.handle_dashboard_card_text_mouse_drag(column, row) {
            return;
        }
        if self.handle_codex_session_transcript_mouse_drag(column, row) {
            return;
        }
        if self.steering_drag(column, row) || self.handle_composer_mouse_drag(column, row) {
            return;
        }
        if self.mouse.resizing_side_panel {
            let width = self
                .layout
                .side_panel
                .map_or(column.saturating_sub(ACTIVITY_RAIL_WIDTH), |area| {
                    column.saturating_sub(area.x)
                });
            self.side_panel_width = sanitize_side_panel_width(Some(width));
            self.side_panel_drag_reveal = self.side_panel_override.is_none();
            return;
        }
        if self.mouse.resizing_git_history {
            self.resize_git_history_splitter(row);
            return;
        }
        let Some(dragged_id) = self.mouse.dragging_tab_id else {
            return;
        };
        let Some(pane) = self.pane_tab_strip_at(column, row) else {
            return;
        };
        if let Some(hit) = self.tab_hit_at(column, row) {
            self.move_tab_to_pane(dragged_id, hit.pane_id, Some(hit.index));
        } else {
            self.move_tab_to_pane(dragged_id, pane.id, None);
        }
    }

    fn handle_mouse_wheel(&mut self, column: u16, row: u16, delta: isize) {
        if self.handle_model_picker_wheel(column, row, delta) {
            return;
        }
        if let Some(visible_modal_dialog) = self.select_visible_modal_dialog() {
            match visible_modal_dialog {
                VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                    let question_key = self
                        .pending_user_question_dialog()
                        .map(|question| question.key.clone());
                    let explanation_hit = self
                        .layout
                        .explanation_hit
                        .clone()
                        .filter(|hit| Some(&hit.key) == question_key.as_ref())
                        .filter(|hit| point_in_rect(column, row, hit.area));
                    if let Some(hit) = explanation_hit {
                        if hit.overflows
                            && let Some(panel) = self
                                .pending_user_question_dialog()
                                .and_then(|q| q.explain_id())
                                .and_then(|id| self.explanations.get_mut(&id))
                            && panel.open
                        {
                            panel.scroll(delta);
                        }
                        return;
                    }
                    if self.plan_dialog_mouse(false, column, row, Some(delta)) {
                        return;
                    }
                    if self.approval_body_hit_at(column, row).is_some() {
                        self.scroll_approval_body_by_mouse(delta);
                        return;
                    }
                    if let Some(hit) = self
                        .layout
                        .question_region_hit
                        .clone()
                        .filter(|hit| Some(&hit.key) == question_key.as_ref())
                        .filter(|hit| point_in_rect(column, row, hit.area))
                    {
                        if hit.overflows {
                            self.scroll_approval_body_by_mouse(delta);
                        }
                        return;
                    }
                    if self.approval_dialog_hit_at(column, row).is_some() {
                        return;
                    }
                }
                VisibleModalDialog::StepFailure => {
                    self.clear_transient_overlays();
                    if self.scroll_step_failure_dialog_by_mouse(column, row, delta) {
                        return;
                    }
                }
                VisibleModalDialog::CompletionResult => {
                    self.clear_transient_overlays();
                    if self.plan_dialog_mouse(true, column, row, Some(delta)) {
                        return;
                    }
                    if self.scroll_completion_result_dialog_by_mouse(column, row, delta) {
                        return;
                    }
                }
                VisibleModalDialog::FeatureSuggestions => {
                    self.clear_transient_overlays();
                    if self.scroll_feature_suggestions_dialog_by_mouse(column, row, delta) {
                        return;
                    }
                }
                VisibleModalDialog::AuditFindings => {
                    self.clear_transient_overlays();
                    if self.scroll_audit_findings_dialog_by_mouse(column, row, delta) {
                        return;
                    }
                }
                VisibleModalDialog::Confirmation => {
                    self.confirmation_scroll = self
                        .confirmation_scroll
                        .saturating_add_signed(delta.saturating_mul(3));
                    return;
                }
            }
        }
        if self.handle_composer_workflow_profiles_wheel(delta) {
            return;
        }
        if self.prompt_confirmation_open() {
            self.scroll_prompt_confirmation_modal(delta);
            return;
        }
        if let Some(confirmation) = self
            .harness_limits_overlay
            .as_mut()
            .and_then(|overlay| overlay.confirmation.as_mut())
        {
            confirmation.message_scroll = confirmation
                .message_scroll
                .saturating_add_signed(delta.saturating_mul(3));
            return;
        }
        if let Some(overlay) = &self.harness_limits_overlay
            && overlay
                .area
                .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.scroll_harness_limits_overlay_to(
                overlay
                    .scroll
                    .saturating_add_signed(delta.saturating_mul(3)),
            );
            return;
        }
        if self.charts.picker.is_some() {
            self.scroll_charts(delta);
            return;
        }
        if self.handle_branch_picker_scroll(delta) {
            return;
        }
        if self.handle_project_picker_scroll(delta) {
            return;
        }
        if let Some(pane) = self.pane_tab_strip_at(column, row) {
            self.scroll_tab_strip(pane.id, delta);
            return;
        }
        if self
            .layout
            .composer_workflow_preview_area
            .is_some_and(|area| point_in_rect(column, row, area))
        {
            self.scroll_composer_workflow_preview(delta);
            return;
        }
        if self
            .layout
            .role_panels
            .iter()
            .any(|&area| point_in_rect(column, row, area))
        {
            if self.settings.popover.is_none() {
                self.settings_scroll_role_selection(delta);
            }
            return;
        }
        if self
            .layout
            .preference_panels
            .iter()
            .any(|&area| point_in_rect(column, row, area))
        {
            if self.settings.popover.is_none() {
                let review_enabled = self.settings_review_enabled();
                let classification_enabled = self.settings_classification_enabled();
                let action = match self.settings.selection {
                    SettingsSelection::Role(_) => settings_first_action(),
                    SettingsSelection::Action(action) if delta > 0 => {
                        settings_next_action(action, review_enabled, classification_enabled)
                    }
                    SettingsSelection::Action(action) => {
                        match settings_previous_action(
                            action,
                            review_enabled,
                            classification_enabled,
                        ) {
                            SettingsSelection::Action(previous) => previous,
                            SettingsSelection::Role(_) => action,
                        }
                    }
                };
                self.settings.selection = SettingsSelection::Action(action);
            }
            return;
        }
        if let Some(hit) = self.prompt_hit_at(column, row)
            && self.handle_prompt_mouse_wheel(hit, delta)
        {
            return;
        }
        if point_in_area(self.layout.side_panel, column, row) {
            match self.active_side_panel {
                SidePanel::Explorer => {
                    if delta > 0 {
                        self.explorer.select_next();
                    } else {
                        self.explorer.select_previous();
                    }
                }
                SidePanel::Git => {
                    if self.layout.git_history_splitter_y.is_some_and(|y| row > y) {
                        self.git_panel_focus = GitPanelFocus::History;
                        self.move_git_history_selection(delta);
                    } else {
                        self.git_panel_focus = GitPanelFocus::Status;
                        self.move_git_selection(delta);
                    }
                }
                SidePanel::Backlog => self.move_backlog_selection(delta),
            }
            return;
        }
        if point_in_area(self.layout.main_content, column, row)
            && let Some(pane) = self.pane_hit_at(column, row)
            && let Some(tab_id) = pane.tab_id
        {
            if self
                .task_artifact_preview_area_for_tab(tab_id)
                .is_some_and(|area| point_in_rect(column, row, area))
            {
                if self.task_selected_output_is_transcript(tab_id) {
                    self.scroll_task_transcript_by_id(tab_id, delta, 3);
                } else {
                    self.scroll_task_output_content_by_id(tab_id, delta, 3);
                }
                return;
            }
            if let Some(hit) = self
                .layout
                .dashboard_inline_progress_hits
                .iter()
                .rev()
                .find(|hit| hit.overflows && point_in_rect(column, row, hit.area))
                .copied()
            {
                let _ = self.scroll_dashboard_inline_progress(hit.source, delta);
                return;
            }
            if self.scroll_ui_preview_tab_at(tab_id, column, row, delta) {
                return;
            }
            self.scroll_tab_by_id(tab_id, delta);
        }
    }

    fn tab_hit_at(&self, column: u16, row: u16) -> Option<TabHit> {
        self.layout
            .tab_hits
            .iter()
            .find(|hit| {
                column >= hit.x_start
                    && column <= hit.x_end
                    && self.layout.pane_hits.iter().any(|pane| {
                        pane.id == hit.pane_id && point_in_rect(column, row, pane.tab_strip)
                    })
            })
            .cloned()
    }

    fn pane_tab_strip_at(&self, column: u16, row: u16) -> Option<PaneHit> {
        self.layout
            .pane_hits
            .iter()
            .find(|pane| point_in_rect(column, row, pane.tab_strip))
            .cloned()
    }

    fn pane_hit_at(&self, column: u16, row: u16) -> Option<PaneHit> {
        self.layout
            .pane_hits
            .iter()
            .find(|pane| {
                point_in_rect(column, row, pane.content) || point_in_rect(column, row, pane.area)
            })
            .cloned()
    }

    fn git_diff_control_hit_at(&self, column: u16, row: u16) -> Option<GitDiffControlHit> {
        self.layout
            .git_diff_control_hits
            .iter()
            .find(|hit| hit.y == row && column >= hit.x_start && column <= hit.x_end)
            .cloned()
    }

    fn git_diff_fold_hit_at(&self, column: u16, row: u16) -> Option<GitDiffFoldHit> {
        self.layout
            .git_diff_fold_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn git_diff_row_hit_at(&self, column: u16, row: u16) -> Option<GitDiffRowHit> {
        self.layout
            .git_diff_row_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn git_action_hit_at(&self, column: u16, row: u16) -> Option<GitActionHit> {
        self.layout
            .git_action_hits
            .iter()
            .find(|hit| hit.y == row && column >= hit.x_start && column <= hit.x_end)
            .copied()
    }

    fn task_output_action_hit_at(&self, column: u16, row: u16) -> Option<TaskOutputActionHit> {
        self.layout
            .task_output_action_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn main_content_hit_at(&self, column: u16, row: u16) -> Option<MainContentHit> {
        self.layout
            .main_content_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
    }

    fn warning_close_hit_at(&self, column: u16, row: u16) -> Option<WarningCloseHit> {
        self.layout
            .warning_close_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
    }

    fn prompt_hit_at(&self, column: u16, row: u16) -> Option<PromptHit> {
        self.layout
            .prompt_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn popover_hit_at(&self, column: u16, row: u16) -> Option<PopoverHit> {
        self.layout
            .popover_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
    }

    fn footer_field_hit_at(&self, column: u16, row: u16) -> Option<FooterFieldHit> {
        self.layout
            .footer_field_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    fn codex_composer_control_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<CodexComposerControlHit> {
        self.layout
            .codex_composer_control_hits
            .iter()
            .rev()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn confirmation_button_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<ConfirmationButtonHit> {
        self.layout
            .confirmation_button_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn approval_button_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<ApprovalButtonHit> {
        self.layout
            .approval_button_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .copied()
    }

    pub(in crate::tui) fn approval_body_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<ApprovalBodyHit> {
        self.layout
            .approval_body_hit
            .as_ref()
            .filter(|hit| point_in_rect(column, row, hit.body_area))
            .cloned()
    }

    fn approval_dialog_hit_at(&self, column: u16, row: u16) -> Option<ApprovalBodyHit> {
        self.layout
            .approval_body_hit
            .as_ref()
            .filter(|hit| point_in_rect(column, row, hit.dialog_area))
            .cloned()
    }

    pub(in crate::tui) fn user_question_option_hit_at(
        &self,
        column: u16,
        row: u16,
    ) -> Option<UserQuestionOptionHit> {
        self.layout
            .user_question_option_hits
            .iter()
            .find(|hit| point_in_rect(column, row, hit.area))
            .cloned()
    }

    fn handle_popover_mouse_down(
        &mut self,
        column: u16,
        row: u16,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> PopoverMouseResult {
        if self.model_picker_hint_click_at(column, row) {
            return PopoverMouseResult::Consumed;
        }
        let Some(hit) = self.popover_hit_at(column, row) else {
            if self.dismiss_composer_workflow_profiles_dialog() {
                return PopoverMouseResult::Consumed;
            }
            if self.dismiss_picker_popovers() {
                return PopoverMouseResult::Dismissed;
            }
            return PopoverMouseResult::None;
        };
        match hit.kind {
            PopoverHitKind::CommandPaletteEntry(index) => {
                if let Some(palette) = self.command_palette.clone() {
                    let entries = self.palette_entries(&palette.query);
                    if let Some(entry) = entries.get(index).cloned() {
                        if let Some(palette) = self.command_palette.as_mut() {
                            palette.selected = index;
                        }
                        self.execute_palette_entry(entry, app_tx);
                    }
                }
            }
            PopoverHitKind::SettingsPopoverBody => {}
            PopoverHitKind::AutoReviewReworksOption(index) => {
                self.settings.popover =
                    Some(SettingsPopover::AutoReviewReworks { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ReviewEffortOption(index) => {
                self.settings.popover = Some(SettingsPopover::ReviewEffort { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ReviewImpactOption(index) => {
                self.settings.popover = Some(SettingsPopover::ReviewImpact { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::PlanClassificationOption(index) => {
                self.settings.popover =
                    Some(SettingsPopover::PlanClassification { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::TaskLabelingOption(index) => {
                self.settings.popover = Some(SettingsPopover::TaskLabeling { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::MinimumDifficultyOption(index) => {
                let action = match &self.settings.popover {
                    Some(SettingsPopover::MinimumDifficulty { action, .. }) => Some(*action),
                    _ => None,
                };
                if let Some(action) = action {
                    self.settings.popover = Some(SettingsPopover::MinimumDifficulty {
                        action,
                        selected: index,
                    });
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::GitHubOption(index) => {
                if let Some(SettingsPopover::GitHubPicker { selected, .. }) =
                    &mut self.settings.popover
                {
                    *selected = index;
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::SettingsHarnessEntry(index) => {
                if index
                    >= self
                        .settings_harness_choices(self.selected_settings_role())
                        .len()
                {
                    return PopoverMouseResult::Consumed;
                }
                if let Some(SettingsPopover::Harness { selected }) = &mut self.settings.popover {
                    *selected = index;
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::SettingsModelEntry(index) => {
                if let Some(SettingsPopover::Model { value, .. }) = self.settings.popover.clone() {
                    self.settings.popover = Some(SettingsPopover::Model {
                        value,
                        selected_entry: Some(index),
                    });
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::SettingsEffortEntry(index) => {
                if let Some(SettingsPopover::Effort { value, .. }) = self.settings.popover.clone() {
                    self.settings.popover = Some(SettingsPopover::Effort {
                        value,
                        selected_entry: Some(index),
                    });
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::SettingsSpeedEntry(index) => {
                self.settings.popover = Some(SettingsPopover::Speed { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::SettingsApprovalEntry(index) => {
                self.settings.popover = Some(SettingsPopover::Approval { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ChatDefaultApprovalOption(index) => {
                self.settings.popover =
                    Some(SettingsPopover::ChatDefaultApproval { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ModelQuestionsOption(index) => {
                self.settings.popover = Some(SettingsPopover::ModelQuestions { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::DashboardTasksOption(index) => {
                self.settings.popover = Some(SettingsPopover::DashboardTasks { selected: index });
                self.handle_settings_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ThemeOption(index) => {
                if index < ThemeId::ALL.len() {
                    self.settings.popover = Some(SettingsPopover::Theme { selected: index });
                    self.handle_settings_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::ChartPickerAction(action) => self.chart_picker_action(action),
            PopoverHitKind::ChartsPickerEntry(index) => {
                self.toggle_chart_picker_row(index);
            }
            // Only composer hits remain. These may belong to a chat from the previous frame.
            _ if self.dashboard_composer_busy() => return PopoverMouseResult::Consumed,
            PopoverHitKind::ComposerModeEntry(index) => {
                self.composer.popover = Some(ComposerPopover::Mode { selected: index });
                self.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ComposerTargetEntry(index) => {
                self.composer.popover = Some(ComposerPopover::Target { selected: index });
                self.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            PopoverHitKind::ComposerModelPreset(index) => {
                if let Some(ComposerPopover::Model {
                    selected_preset, ..
                }) = &mut self.composer.popover
                {
                    *selected_preset = Some(index);
                    self.handle_composer_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::ComposerEffortEntry(index) => {
                if let Some(ComposerPopover::Effort { value, .. }) = self.composer.popover.clone() {
                    self.composer.popover = Some(ComposerPopover::Effort {
                        value,
                        selected_entry: Some(index),
                    });
                    self.handle_composer_popover_key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    ));
                }
            }
            PopoverHitKind::ComposerSpeedEntry(index) => {
                self.composer.popover = Some(ComposerPopover::Speed { selected: index });
                self.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            kind @ (PopoverHitKind::ComposerWorkflowHarnessEntry(_)
            | PopoverHitKind::ComposerWorkflowModelEntry(_)
            | PopoverHitKind::ComposerWorkflowEffortEntry(_)
            | PopoverHitKind::ComposerWorkflowSpeedEntry(_)
            | PopoverHitKind::ComposerWorkflowApprovalEntry(_)
            | PopoverHitKind::ComposerWorkflowTitleMenuEntry(_)
            | PopoverHitKind::ComposerWorkflowTitleMenuTrailingAction(_)
            | PopoverHitKind::ComposerWorkflowSkillEntry(_)) => {
                self.handle_composer_workflow_popover_mouse_commit(kind);
            }
            PopoverHitKind::ComposerWorkflowDifficulty(_)
            | PopoverHitKind::ComposerWorkflowDifficultyBody
            | PopoverHitKind::ComposerWorkflowPlanAuxiliaryBody
            | PopoverHitKind::ComposerWorkflowPlanAuxiliaryToggle
            | PopoverHitKind::ComposerWorkflowProfilesBody => {}
            PopoverHitKind::ComposerSlashCommand(index) => {
                if let Some(command) = self.composer_slash_command_matches().get(index) {
                    self.click_slash_command(command);
                }
            }
            PopoverHitKind::ComposerFileMention(index) => {
                self.accept_file_mention_completion(index);
            }
        }
        PopoverMouseResult::Consumed
    }

    fn dismiss_picker_popovers(&mut self) -> bool {
        let dismissed = self.command_palette.is_some()
            || self.settings.popover.is_some()
            || self.charts.picker.is_some()
            || self.composer.popover.is_some()
            || self.composer.slash_completion.is_some()
            || self.composer.file_completion.is_some();
        self.command_palette = None;
        self.settings.popover = None;
        self.restore_committed_theme();
        self.charts.picker = None;
        self.composer.popover = None;
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        dismissed
    }

    fn handle_main_content_click(
        &mut self,
        hit: MainContentHit,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<()> {
        if matches!(hit.kind, MainContentHitKind::WarningClose) {
            return Ok(());
        }
        self.activate_tab_by_id(hit.tab_id);
        let double_click = self.record_click(ClickTarget::MainContent {
            pane_id: hit.pane_id,
            tab_id: hit.tab_id,
            kind: hit.kind,
        });
        match hit.kind {
            MainContentHitKind::WarningOpenQueue => {
                self.open_queue_tab_for_first_blocker();
            }
            MainContentHitKind::WarningClose => {}
            MainContentHitKind::WarningOpenDoctor => {
                self.open_core_tab(MainView::Doctor);
            }
            MainContentHitKind::QueueItem(index) => {
                self.selected_queue_item = index.min(self.queue_items.len().saturating_sub(1));
            }
            MainContentHitKind::QueueAction(action) => match action {
                QueueAction::Fix(o) => {
                    self.launch_fix(Some(o), app_tx);
                }
                QueueAction::Retry => self.retry_selected_queue_item(app_tx),
                QueueAction::Confirm => {
                    self.confirm_selected_queue_item();
                    self.start_queue_worker_if_needed(app_tx);
                }
                QueueAction::Cancel => self.cancel_selected_queue_item(),
                QueueAction::Refresh => {
                    self.refresh_queue();
                    self.status_message = Some("queue refreshed".to_owned());
                }
            },
            MainContentHitKind::DashboardSubtaskBadge { .. } => {}
            MainContentHitKind::Difficulty(selection, id) => {
                if let Some(run) = self.recent_task(id)
                    && let Some(assessment) = crate::tui::dashboard::current_difficulty(run)
                    && let Some(reason) = assessment.details(self.icon_mode == IconMode::Ascii)
                {
                    let rating = assessment.tier();
                    self.show_step_preview(CompletionResultDialog {
                        fix_approval: None,
                        fix_origin: None,
                        history: None,
                        task_id: id,
                        step_id: crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into(),
                        title: rating.map_or_else(
                            || "Difficulty unavailable".into(),
                            |r| {
                                format!(
                                    "Difficulty: {}",
                                    r.compact(
                                        assessment.score(),
                                        usize::MAX,
                                        self.icon_mode == IconMode::Ascii
                                    )
                                )
                            },
                        ),
                        difficulty: rating.map(|r| (r, assessment.score())),
                        execution: None,
                        origin: Some(TaskCardDialogOwner {
                            scope: hit.scope,
                            selection,
                        }),
                        preview_available: false,
                        ui_preview_summary: None,
                        result: CompletionResult::Difficulty(
                            reason,
                            model_execution::Forecast::new(
                                run.metadata.latest_step_execution("plan"),
                            ),
                        ),
                        plan_reading: PlanReading::default(),
                        body_scroll: 0,
                    });
                }
            }
            MainContentHitKind::DashboardCard(selection) => {
                if hit.scope == TaskDetailHitScope::ArchivedTasks {
                    self.select_archived_task_card(selection);
                    if double_click {
                        self.open_selected_archived_task();
                    }
                } else {
                    self.dashboard_focus = DashboardFocus::Timeline;
                    self.select_dashboard_card(selection);
                    if double_click {
                        self.open_selected_dashboard_task();
                    }
                }
            }
            MainContentHitKind::DashboardAction { selection, action } => {
                if hit.scope == TaskDetailHitScope::ArchivedTasks {
                    self.activate_archived_task_card_action(selection, action, app_tx);
                } else {
                    self.dashboard_focus = DashboardFocus::Timeline;
                    self.activate_dashboard_card_action(selection, action, app_tx);
                }
            }
            MainContentHitKind::DashboardStepOutput {
                selection,
                step_index,
            } => {
                if hit.scope == TaskDetailHitScope::ArchivedTasks {
                    self.open_archived_step_output(selection, step_index);
                } else {
                    self.dashboard_focus = DashboardFocus::Timeline;
                    self.open_dashboard_step_output(selection, step_index);
                }
            }
            MainContentHitKind::ChartView(view) => self.switch_chart_view(view),
            MainContentHitKind::ChartRow(index) => self.select_chart_row(index),
            MainContentHitKind::ChartsFilter(kind) => {
                self.activate_charts_filter(kind);
            }
            MainContentHitKind::DoctorCrashDelete(index) => {
                self.delete_doctor_crash_report(index);
            }
            MainContentHitKind::HistoryHeading(sequence) => {
                self.select_history_heading(hit.tab_id, sequence);
            }
            MainContentHitKind::TaskOutputArtifact(index) => {
                self.activate_task_output_index(hit.tab_id, index);
            }
            MainContentHitKind::TaskOutputContent => {
                self.pin_active_task_output_selection(hit.tab_id);
                self.set_task_output_focus(hit.tab_id, TaskOutputFocus::Content);
            }
            MainContentHitKind::TranscriptFold(event_index) => {
                self.toggle_transcript_fold(hit.tab_id, event_index);
            }
            MainContentHitKind::SettingsCell { role_index, column } => {
                self.settings_select_role_from_hit(role_index);
                self.settings.selected_column = column;
                self.open_settings_popover_for_column();
            }
            MainContentHitKind::GitHubLabel(index) => self.select_github_index(index),
            MainContentHitKind::SettingsAction(action) => {
                self.dispatch_settings_action(action, app_tx, SettingsActionTrigger::Mouse);
            }
        }
        Ok(())
    }

    fn delete_doctor_crash_report(&mut self, index: usize) {
        if !self.ensure_workspace_owner("delete crash reports") {
            return;
        }
        let Some(path) = self
            .doctor_report
            .as_ref()
            .and_then(|report| report.recent_crashes.get(index))
            .map(|crash| crash.path.clone())
        else {
            self.error_message = Some("Crash report row is no longer available.".to_owned());
            return;
        };

        match crate::crash::delete_crash_report(&self.state_dir, &path) {
            Ok(outcome) => {
                if let Some(report) = &mut self.doctor_report {
                    if report
                        .recent_crashes
                        .get(index)
                        .is_some_and(|crash| crash.path == path)
                    {
                        report.recent_crashes.remove(index);
                    } else {
                        report.recent_crashes.retain(|crash| crash.path != path);
                    }
                }
                self.crash_warning = crate::crash::tui_recent_crash_warning(&self.state_dir);
                self.status_message = Some(match outcome {
                    crate::crash::CrashDeleteOutcome::Deleted => "crash report deleted".to_owned(),
                    crate::crash::CrashDeleteOutcome::AlreadyRemoved => {
                        "crash report already removed".to_owned()
                    }
                });
                self.error_message = None;
            }
            Err(error) => {
                self.status_message = None;
                self.error_message = Some(format!("Crash report delete failed: {error:#}"));
            }
        }
    }

    fn select_dashboard_card(&mut self, selection: TaskCardSelection) {
        self.selected_task_card = Some(selection);
    }

    fn select_archived_task_card(&mut self, selection: TaskCardSelection) {
        self.archived_task_card = Some(selection);
    }

    fn scroll_tab_by_id(&mut self, tab_id: u64, delta: isize) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        if matches!(
            self.tabs.get(index).map(|tab| &tab.kind),
            Some(MainTabKind::BacklogDetail(_))
        ) {
            self.scroll_backlog_detail_by(tab_id, delta * 3);
            return;
        }
        let options = self.markdown_preview_options_for_tab(tab_id);
        let transcript_pending = self.transcript_layout_pending(tab_id);
        let pane_width = self
            .layout
            .pane_hits
            .iter()
            .find(|pane| pane.tab_id == Some(tab_id))
            .map_or(0, |pane| pane.content.width);
        match self.tabs.get_mut(index).map(|tab| &mut tab.kind) {
            Some(MainTabKind::File(file)) => {
                let visible_width = usize::from(pane_width.saturating_sub(2));
                if file.transcript_max_scroll.is_some() && transcript_pending {
                    file.layout.nav.shift(delta, 3);
                    return;
                }
                if let Some(max) = file.transcript_max_scroll
                    && let Some(cache) = self.task_artifact_preview_cache.get(&tab_id)
                    && let Some(view) = self
                        .task_artifact_views
                        .get_mut(&tab_id)
                        .and_then(|views| views.get_mut(&file.path))
                    && view.change_page(
                        cache,
                        file.scroll.min(max),
                        cache.line_count.saturating_sub(max),
                        delta.signum() * 3,
                    )
                {
                    return;
                }
                scroll_file_tab(file, delta, 3, self.palette, options, visible_width);
            }
            Some(MainTabKind::GitDiff(diff)) => {
                scroll_git_diff_tab(diff, delta, 3, pane_width);
            }
            Some(MainTabKind::Core(view)) => match view {
                MainView::Dashboard => {
                    self.move_dashboard_selection(delta);
                }
                MainView::ArchivedTasks => {
                    self.move_archived_tasks_selection(delta);
                }
                MainView::Charts => self.scroll_charts(delta),
                MainView::Queue => {
                    self.move_queue_selection(delta);
                }
                MainView::Settings
                    if self.settings.page == SettingsPage::GitHub
                        && self.settings.popover.is_none() =>
                {
                    self.move_github_selection(delta)
                }
                MainView::Doctor | MainView::Settings => {}
            },
            Some(MainTabKind::CodexSession(_)) => {
                self.scroll_codex_session_by_id(tab_id, if delta > 0 { 3 } else { -3 });
            }
            Some(MainTabKind::Process(_)) => {
                self.scroll_process_by_id(tab_id, if delta > 0 { 3 } else { -3 });
            }
            Some(MainTabKind::Task(_) | MainTabKind::ActiveTask(_)) => {
                self.scroll_task_transcript_by_id(tab_id, delta, 3);
            }
            _ => {}
        }
    }

    fn handle_explorer_row_click(&mut self, row: u16) {
        let Some(row_hit) = self
            .layout
            .explorer_row_hits
            .iter()
            .find(|hit| hit.y == row)
            .cloned()
        else {
            return;
        };
        self.explorer.selected = row_hit
            .index
            .min(self.explorer.rows.len().saturating_sub(1));
        let Some(row) = self.explorer.selected_row().cloned() else {
            return;
        };
        let double = self.record_click(ClickTarget::ExplorerRow(row.path.clone()));
        if !row.is_dir {
            self.open_file_with_mode(row.path, TabOpenMode::sidebar(double));
        } else if double {
            self.activate_selected_explorer_row();
        }
    }

    fn handle_git_row_click(&mut self, row: u16) {
        let Some(row_hit) = self
            .layout
            .git_row_hits
            .iter()
            .find(|hit| hit.y == row)
            .cloned()
        else {
            return;
        };
        if !self.git_view.loaded {
            return;
        }
        self.git_selected_line = row_hit.index;
        self.git_panel_focus = GitPanelFocus::Status;
        if let Some(entry) = self
            .git_rows()
            .get(row_hit.index)
            .and_then(GitPanelRow::entry)
        {
            let double = self.record_click(ClickTarget::GitFile(entry.clone()));
            if entry.status != GitFileStatus::Conflict && !entry.path.ends_with('/') {
                self.open_diff_with_mode(
                    GitDiffTarget::Worktree(entry.clone()),
                    TabOpenMode::sidebar(double),
                );
            } else if double {
                self.activate_selected_git_row();
            }
        } else if self.record_click(ClickTarget::GitRow(self.git_selected_line)) {
            self.activate_selected_git_row();
        }
    }

    fn handle_git_history_row_click(&mut self, row: u16) {
        self.git_panel_focus = GitPanelFocus::History;
        // Expanding or wrapping the first click may move the target under the cursor.
        if let Some((time, ClickTarget::History(key, Some(y)))) = &self.mouse.last_click
            && *y == row
            && time.elapsed() <= DOUBLE_CLICK_WINDOW
        {
            let key = key.clone();
            self.mouse.last_click = None;
            if let Some(index) = self.history_items().locate(&key)
                && matches!(self.history_items().get(index), Some(HistoryItem::File(_)))
            {
                self.select_history(index);
                self.activate_selected_git_history_row(true);
            }
            return;
        }
        let Some((_, key)) = self
            .layout
            .git_history_row_hits
            .iter()
            .find(|(y, _)| *y == row)
        else {
            return;
        };
        let Some(index) = self.history_items().locate(key) else {
            return;
        };
        let same_item = matches!(&self.mouse.last_click, Some((time, ClickTarget::History(previous, _)))
            if previous == key && time.elapsed() <= DOUBLE_CLICK_WINDOW);
        self.record_click(ClickTarget::History(key.clone(), Some(row)));
        self.select_history(index);
        if let Some(HistoryItem::File(file)) = self.history_items().get(index) {
            self.open_diff_with_mode(
                GitDiffTarget::CommitFile(Box::new(file.clone())),
                TabOpenMode::sidebar(same_item),
            );
        } else if !same_item {
            self.activate_selected_git_history_row(false);
        }
    }

    pub(in crate::tui) fn record_click(&mut self, target: ClickTarget) -> bool {
        let now = Instant::now();
        let double_click = self
            .mouse
            .last_click
            .as_ref()
            .is_some_and(|(last, last_target)| {
                last_target == &target
                    && now.saturating_duration_since(*last) <= DOUBLE_CLICK_WINDOW
            });
        self.mouse.last_click = Some((now, target));
        double_click
    }
}

fn is_fix_key(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && (key.code == KeyCode::Char('F') && key.modifiers.is_empty()
            || matches!(key.code, KeyCode::Char('f' | 'F')) && key.modifiers == KeyModifiers::SHIFT)
}
