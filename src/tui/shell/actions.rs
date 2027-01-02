use super::*;

const PROJECT_REFRESH_STALE_WARNING_AFTER: Duration = Duration::from_secs(30);

impl TuiApp {
    pub(in crate::tui) fn confirm_prune_idle_worktrees(&mut self) {
        if !self.ensure_workspace_owner("prune worktrees") {
            self.worktree_prune_confirmation_anchor = None;
            return;
        }
        if self.worktree_prune_pending {
            self.worktree_prune_confirmation_anchor = None;
            self.status_message = Some("worktree prune already running".to_owned());
            return;
        }
        let idle = self.worktree_snapshot.counts.idle;
        if idle == 0 {
            self.worktree_prune_confirmation_anchor = None;
            self.status_message = Some("no idle pooled worktrees to prune".to_owned());
            return;
        }
        let reclaimable = self
            .worktree_snapshot
            .idle_reclaimable_bytes
            .map(format_byte_size)
            .unwrap_or_else(|| "unknown size".to_owned());
        self.confirmation = Some((
            format!(
                "Prune {idle} idle pooled worktree slot(s) and reclaim {reclaimable}? Active, waiting, retained, and per-task worktrees will be left untouched."
            ),
            ConfirmAction::PruneIdleWorktrees,
        ));
    }

    pub(in crate::tui) fn execute_confirmed(
        &mut self,
        action: ConfirmAction,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        _log_tx: &mpsc::UnboundedSender<TaskEvent>,
    ) -> Result<bool> {
        if let Some(action_label) = action.workspace_owner_action_label()
            && !self.ensure_workspace_owner(action_label)
        {
            return Ok(false);
        }
        match action {
            ConfirmAction::ApplyFinal { task_id } => {
                if self.task_has_outstanding_apply_item(task_id) {
                    self.error_message = Some("task is already in the git queue".to_owned());
                    return Ok(false);
                }
                let metadata = ArtifactStore::find_from(&self.state_dir, task_id)
                    .and_then(|store| store.read_metadata());
                let enqueue_result = if let Ok(metadata) = metadata {
                    enqueue_task_delivery_from_metadata(
                        &self.state_dir,
                        &metadata,
                        crate::artifacts::FINAL_PATCH_SELECTOR,
                    )
                } else {
                    enqueue_task_commit(
                        &self.state_dir,
                        task_id,
                        crate::artifacts::FINAL_PATCH_SELECTOR,
                    )
                };
                match enqueue_result {
                    Ok(item_id) => {
                        self.status_message = Some(format!("queued apply item {item_id}"));
                        self.refresh_queue();
                        self.start_queue_worker_if_needed(app_tx);
                    }
                    Err(error) => self.error_message = Some(format!("{error:#}")),
                }
            }
            ConfirmAction::RemoveBacklogItem { item_id, tab_id } => {
                self.remove_backlog_item_by_id(item_id, tab_id);
            }
            ConfirmAction::StartTrackerBacklogAnyway {
                item_id,
                open_started_tab,
            } => {
                let _ = self.queue_backlog_item_local_only_by_id(item_id, open_started_tab, app_tx);
            }
            ConfirmAction::CleanupSelected { task_id } => {
                match cleanup_task(&self.state_dir, task_id) {
                    Ok(()) => {
                        let chats: Vec<_> = self
                            .asks_for_task(task_id)
                            .map(|record| (record.id, record.live_tab_id))
                            .collect();
                        for (id, tab) in chats {
                            if let Some(index) = tab.and_then(|tab_id| self.tab_index_by_id(tab_id))
                            {
                                self.remove_tab_by_index(index);
                            }
                            self.chat_drafts.remove(&id);
                            self.interactive_sessions.retain(|r| r.id != id);
                            self.invalidate_session_usage(id);
                        }
                        self.remove_active_tasks_for_persisted_run(task_id);
                        self.status_message = Some(format!("removed {task_id}"));
                        self.refresh_tasks();
                        self.request_project_refresh(app_tx);
                        self.main_view = MainView::Dashboard;
                    }
                    Err(error) => self.error_message = Some(format!("{error:#}")),
                }
            }
            ConfirmAction::AbortInteractiveSession { session_id } => {
                self.abort_interactive_session_card(session_id);
            }
            ConfirmAction::CleanupInteractiveSession { session_id } => {
                self.cleanup_interactive_session_card(session_id);
            }
            ConfirmAction::StopAcpTurn { tab_id, generation } => {
                if self
                    .codex_session_tab_mut_by_id(tab_id)
                    .is_some_and(|tab| tab.active_turn_generation == Some(generation))
                {
                    self.stop_codex_session_turn(tab_id);
                }
            }
            ConfirmAction::DiscardChat { tab_id } => {
                if let Some(index) = self.tab_index_by_id(tab_id) {
                    if matches!(&self.tabs[index].kind, MainTabKind::CodexSession(tab) if tab.status.is_running())
                    {
                        self.close_tab_by_id(tab_id);
                    } else {
                        self.remove_tab_by_index(index);
                    }
                }
            }
            ConfirmAction::KillCodexSession { tab_id } => {
                self.kill_codex_session_tab(tab_id);
            }
            ConfirmAction::StopMuseHost { tab_id } => {
                let worker = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
                    MainTabKind::CodexSession(chat) => chat.muse_worker.clone(),
                    _ => None,
                });
                if let Some(worker) = worker {
                    // Paused queue entries do not relaunch Muse; return
                    // them to recoverable drafts until explicitly resumed.
                    self.recover_queued_inputs(tab_id);
                    crate::tui::codex_session::spawn_muse_stop_host(worker);
                    self.status_message =
                        Some("Stopping Muse host; background commands cancelled".into());
                }
            }
            ConfirmAction::ClearMuseChat { tab_id } => {
                if let Some(worker) = self.take_muse_worker_for_replacement(tab_id) {
                    self.shutdown_muse_worker(worker);
                }
                self.activate_tab_by_id(tab_id);
                let done = self.pending_clear_chat_done.take();
                self.clear_chat_with_done(done.unwrap_or_else(|| Box::new(|_| {})));
            }
            ConfirmAction::FreshMuseChat {
                tab_id,
                prompt,
                replay,
            } => {
                let worker = self.tab_by_id(tab_id).and_then(|tab| match &tab.kind {
                    MainTabKind::CodexSession(chat) => chat.muse_worker.clone(),
                    _ => None,
                });
                if let Some(index) = self.tab_index_by_id(tab_id) {
                    self.clear_codex_session_question_dialog_state_for_tab(tab_id);
                    if let MainTabKind::CodexSession(chat) = &mut self.tabs[index].kind {
                        chat.queued_turns.clear();
                        chat.pending_question = None;
                        chat.pending_question_generation = None;
                        chat.muse_question_identity = None;
                        chat.muse_question_epoch = None;
                        chat.muse_question_unavailable = false;
                        chat.muse_background_active = false;
                        chat.muse_worker = None;
                        chat.muse_snapshot = None;
                        chat.status = CodexSessionStatus::Idle;
                    }
                }
                self.error_message = None;
                if let Some(worker) = worker {
                    crate::tui::codex_session::spawn_muse_fresh_after_shutdown(
                        worker,
                        tab_id,
                        prompt,
                        replay,
                        app_tx.clone(),
                    );
                } else {
                    let intent = if replay {
                        SubmissionIntent::Replay
                    } else {
                        SubmissionIntent::Replacement
                    };
                    if let Err(error) =
                        self.submit_interactive_launch(None, &prompt, app_tx, intent)
                    {
                        self.error_message =
                            Some(format!("Cannot start fresh Muse chat: {error:#}"));
                    }
                }
            }
            ConfirmAction::KillProcess { tab_id } => {
                self.kill_process_tab(tab_id);
            }
            ConfirmAction::OpenCodePostureSwitch { tab_id } => {
                if let Some((pending_tab, responder)) = self.pending_opencode_posture_switch.take()
                    && pending_tab == tab_id
                {
                    let _ = responder.send(true);
                }
            }
            ConfirmAction::CloseTabWithBackground { tab_id } => {
                if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                    super::super::codex_session::close_opencode_host(tab);
                }
                // Preserve the existing unsent-draft and worktree-return
                // confirmations after the background work is stopped.
                self.close_tab_by_id(tab_id);
            }
            ConfirmAction::ClearChatWithBackground { tab_id } => {
                if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                    super::super::codex_session::close_opencode_host(tab);
                }
                self.activate_tab_by_id(tab_id);
                let done = self.pending_clear_chat_done.take();
                self.clear_chat_with_done(done.unwrap_or_else(|| Box::new(|_| {})));
            }
            ConfirmAction::FreshChatWithBackground { tab_id } => {
                if let Some((_, rest, intent)) = self.pending_opencode_fresh.take() {
                    if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                        super::super::codex_session::close_opencode_host(tab);
                    }
                    self.activate_tab_by_id(tab_id);
                    if let Err(error) = self.submit_interactive_launch(None, &rest, app_tx, intent)
                    {
                        self.error_message = Some(format!("{error:#}"));
                    }
                }
            }
            ConfirmAction::SwitchWorktreeWithBackground { tab_id, session_id } => {
                self.pending_opencode_worktree_switch = None;
                if let Some(tab) = self.codex_session_tab_mut_by_id(tab_id) {
                    super::super::codex_session::close_opencode_host(tab);
                }
                self.opencode_worktree_switch_approved = Some(session_id);
                self.tree_key(crossterm::event::KeyCode::Enter);
                self.opencode_worktree_switch_approved = None;
            }
            ConfirmAction::StopOpenCodeBackground { tab_id } => {
                if let Some(tab) = self.codex_session_tab_ref_by_id(tab_id)
                    && let Some(host) = &tab.opencode_host
                    && let Ok(receiver) = host.stop_background()
                {
                    std::thread::spawn(move || {
                        let _ = receiver.blocking_recv();
                    });
                }
            }
            ConfirmAction::QuitWithOpenCodeBackground => {
                self.pending_plan_choice = None;
                let mut receipts = self.shutdown_all_opencode_hosts();
                self.opencode_quit_receipts.append(&mut receipts);
                if self.request_quit_after_background() {
                    return Ok(self.finish_quit_with_host_receipts());
                }
                return Ok(false);
            }
            ConfirmAction::ClosePane { pane_id } => {
                self.force_close_pane(pane_id);
            }
            ConfirmAction::QuitWithLiveInteractive => {
                self.pending_plan_choice = None;
                let mut receipts = self.shutdown_all_opencode_hosts();
                self.opencode_quit_receipts.append(&mut receipts);
                self.kill_all_codex_session_tabs();
                return Ok(self.finish_quit_with_host_receipts());
            }
            ConfirmAction::QuitWithLiveTerminals => {
                self.pending_plan_choice = None;
                let mut receipts = self.shutdown_all_opencode_hosts();
                self.opencode_quit_receipts.append(&mut receipts);
                self.kill_all_codex_session_tabs();
                self.kill_all_process_tabs();
                return Ok(self.finish_quit_with_host_receipts());
            }
            ConfirmAction::RetryPlanChild { parent, result } => {
                if !self.ensure_workspace_owner("retry Plan subtask") {
                    return Ok(false);
                }
                let affected = crate::task_runner::plan_subtasks::request_retry(
                    &self.state_dir,
                    parent,
                    &result,
                )?;
                for id in affected {
                    if let Some(key) = self.active_task_key_for_task_id(id) {
                        if self.active_tasks[&key].has_worker() {
                            self.abort_active_task(key, true, true, Some("retry requested"));
                        } else {
                            self.detach_scheduled_task(key, id);
                        }
                    }
                }
                self.request_workflow_refresh(true);
            }
            ConfirmAction::StopPlanChild {
                parent,
                child,
                task_key,
            } => {
                if self.ensure_workspace_owner("stop Plan group")
                    && self.active_tasks.get(&task_key).and_then(|a| a.task_id) == Some(child)
                {
                    crate::task_runner::plan_subtasks::pause_child(&self.state_dir, parent, child)?;
                    self.abort_active_task(task_key, true, true, Some("group stop requested"));
                    self.request_workflow_refresh(true);
                }
            }
            ConfirmAction::AbortTask {
                task_key,
                suppress_step_failure_dialog_on_finish,
            } => {
                self.abort_active_task(
                    task_key,
                    suppress_step_failure_dialog_on_finish,
                    true,
                    Some("abort requested"),
                );
            }
            ConfirmAction::ViewImplementationDiffs {
                task_id,
                step_id,
                question_key,
            } => match self.open_implementation_checkpoint_diff_tabs(task_id, &step_id) {
                Ok(opened) => {
                    self.status_message = Some(format!(
                        "opened {opened} implementation diff tab{}",
                        if opened == 1 { "" } else { "s" }
                    ));
                }
                Err(error) => {
                    self.restore_dismissed_user_question(&question_key);
                    self.error_message = Some(format!("{error:#}"));
                }
            },
            ConfirmAction::AddVisibleFeatureSuggestions { task_id } => {
                if let Err(error) = self.add_all_visible_feature_suggestions(task_id, app_tx) {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            ConfirmAction::BatchAuditFindings {
                summary_task_id,
                action,
            } => {
                if let Err(error) =
                    self.run_visible_audit_findings_batch(summary_task_id, action, app_tx)
                {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            ConfirmAction::RunForEachBatch { batch } => {
                if let Err(error) = self.start_for_each_batch(*batch, Some(app_tx)) {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            ConfirmAction::RunAuditCodebaseFanout { batch } => {
                if let Err(error) = self.start_audit_codebase_batch(*batch, Some(app_tx)) {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
            ConfirmAction::ReplaceGlobalDefaults => self.save_global_defaults(true),
            ConfirmAction::DeleteUntrackedPaths { paths } => {
                if self.git_mutations_allowed()
                    && paths.iter().all(|path| {
                        self.git_status
                            .groups
                            .untracked
                            .iter()
                            .any(|entry| entry.path == *path)
                    })
                {
                    self.delete_untracked_paths(paths);
                } else {
                    self.error_message =
                        Some("Git status changed. Review untracked paths again.".into());
                }
            }
            ConfirmAction::PruneIdleWorktrees => {
                self.worktree_prune_confirmation_anchor = None;
                self.start_worktree_prune_worker(app_tx);
            }
            ConfirmAction::StopBlocker(id) => {
                match crate::checkout_gate::stop(&self.state_dir, id) {
                    Ok(()) => {
                        self.clear_pending_launch_requests(id);
                        if let Some(key) = self
                            .active_tasks
                            .iter()
                            .find_map(|(key, active)| (active.task_id == Some(id)).then_some(*key))
                        {
                            self.active_tasks.remove(&key);
                            self.replace_active_task_tab(key, id);
                        }
                        self.status_message = Some(format!("Stopped task {id}"));
                        self.request_workflow_refresh(true);
                    }
                    Err(error) => self.error_message = Some(format!("{error:#}")),
                }
            }
            ConfirmAction::ContinueLimitRisk { task_key } => {
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.limit_risk_accepted = true;
                    active.pending_limit_risk_confirmation = None;
                    self.try_start_queued_tasks(app_tx);
                } else {
                    self.error_message = Some("task is no longer active".to_owned());
                }
            }
            ConfirmAction::QuitAfterAbortAllTasks => {
                self.pending_plan_choice = None;
                let mut receipts = self.shutdown_all_opencode_hosts();
                self.opencode_quit_receipts.append(&mut receipts);
                self.abort_all_active_tasks();
                self.kill_all_codex_session_tabs();
                self.kill_all_process_tabs();
                if self.active_tasks.is_empty() && self.opencode_quit_receipts.is_empty() {
                    return Ok(true);
                }
                self.pending_quit = Some(PendingQuit {
                    deadline: Instant::now() + QUIT_AFTER_ABORT_TIMEOUT,
                });
                self.status_message = Some(format!(
                    "abort requested for {} task(s); exiting when stopped or after 10s",
                    self.active_tasks.len()
                ));
            }
        }
        self.show_next_pending_limit_confirmation();
        Ok(false)
    }

    fn finish_quit_with_host_receipts(&mut self) -> bool {
        if self.opencode_quit_receipts.is_empty() {
            return true;
        }
        self.pending_quit = Some(PendingQuit {
            deadline: Instant::now() + Duration::from_secs(10),
        });
        false
    }

    fn delete_untracked_paths(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            self.error_message = Some("no untracked paths selected".to_owned());
            return;
        }
        let git_base = self.git_base_dir().to_path_buf();
        let mut args = vec!["--literal-pathspecs", "clean", "-f", "-d", "--"];
        args.extend(paths.iter().map(String::as_str));
        match crate::git::run_git_checked_at(&git_base, &args) {
            Ok(_) => {
                self.status_message = Some(format!("deleted {} untracked path(s)", paths.len()));
                self.request_git_event_refresh_via_runtime();
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                self.request_git_event_refresh_via_runtime();
            }
        }
    }

    pub(in crate::tui) fn start_worktree_prune_worker(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("prune worktrees") {
            return;
        }
        if self.worktree_prune_pending {
            self.status_message = Some("worktree prune already running".to_owned());
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            self.error_message = Some("worktree prune worker unavailable".to_owned());
            return;
        }
        self.worktree_prune_pending = true;
        self.status_message = Some("pruning idle worktrees...".to_owned());
        let base = self.state_dir.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                GitRepo::require(&base)
                    .and_then(|repo| repo.prune_idle_pooled_worktrees(false))
                    .map_err(|error| format!("{error:#}"))
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            let _ = tx.send(TuiMessage::WorktreePruneFinished { result });
        });
    }

    pub(in crate::tui) fn handle_worktree_prune_finished(
        &mut self,
        result: Result<WorktreePruneReport, String>,
    ) {
        self.worktree_prune_pending = false;
        self.request_git_event_refresh_via_runtime();
        match result {
            Ok(report) => {
                self.status_message = Some(worktree_prune_status_message(&report));
                if let Some(warning) = worktree_prune_warning(&report) {
                    self.worktree_warning = Some(warning);
                }
            }
            Err(error) => self.error_message = Some(format!("worktree prune failed: {error}")),
        }
    }

    fn remove_active_tasks_for_persisted_run(&mut self, task_id: Uuid) {
        let task_keys = self
            .active_tasks
            .iter()
            .filter_map(|(task_key, active)| (active.task_id == Some(task_id)).then_some(*task_key))
            .collect::<Vec<_>>();
        if task_keys.is_empty() {
            return;
        }
        for task_key in &task_keys {
            self.active_tasks.remove(task_key);
        }
        if self.selected_task_card.is_some_and(|selection| {
            matches!(selection, TaskCardSelection::Active(task_key) if task_keys.contains(&task_key))
        }) {
            self.selected_task_card = None;
        }
    }

    pub(in crate::tui) fn abort_all_active_tasks(&mut self) {
        let task_keys = self.active_tasks.keys().copied().collect::<Vec<_>>();
        for task_key in task_keys {
            self.abort_active_task(task_key, false, true, None);
        }
    }

    fn abort_active_task(
        &mut self,
        task_key: TaskKey,
        suppress_step_failure_dialog_on_finish: bool,
        report_missing: bool,
        running_status: Option<&'static str>,
    ) {
        let Some(phase) = self.active_tasks.get(&task_key).map(|active| active.phase) else {
            if report_missing {
                self.error_message = Some("task is no longer active".to_owned());
            }
            return;
        };
        if phase == ActiveTaskPhase::Queued {
            if let Err(error) = self.stop_queued_run(task_key) {
                self.error_message = Some(format!("{error:#}"));
            }
            return;
        }
        if self.stop_waiting_active_task_or_report(task_key) {
            return;
        }
        if let Some(active) = self.active_tasks.get_mut(&task_key) {
            if suppress_step_failure_dialog_on_finish {
                active.suppress_step_failure_dialog_on_finish = true;
            }
            active.stop_requested = report_missing;
            active.cancel();
            if let Some(status) = running_status {
                self.status_message = Some(status.to_owned());
            }
        }
    }

    fn stop_waiting_active_task_or_report(&mut self, task_key: TaskKey) -> bool {
        match self.stop_waiting_active_task(task_key) {
            Ok(stopped) => stopped,
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                false
            }
        }
    }

    pub(in crate::tui) fn stop_waiting_active_task(&mut self, task_key: TaskKey) -> Result<bool> {
        let Some(active) = self.active_tasks.get(&task_key) else {
            return Ok(false);
        };
        if active.phase == ActiveTaskPhase::Queued || active.has_worker() {
            return Ok(false);
        }
        let (Some(task_id), Some(task_dir)) = (active.task_id, active.task_dir.as_ref()) else {
            return Ok(false);
        };

        let base = task_base_from_task_dir(task_dir, task_id)?;
        let store = ArtifactStore::open(&base, task_id)?;
        let mut metadata = store.read_metadata()?;
        if metadata.status != TaskStatus::WaitingForUser {
            return Ok(false);
        }

        store.set_task_status(&mut metadata, TaskStatus::Stopped)?;
        remove_tui_launch_manifest(store.root())?;
        crate::checkout_gate::stop_if_owner(&base, task_id)?;
        self.replace_active_task_tab(task_key, task_id);
        self.active_tasks.remove(&task_key);
        self.status_message = Some(format!("task {task_id} stopped"));
        self.refresh_tasks();
        self.request_git_event_refresh_via_runtime();
        Ok(true)
    }

    #[allow(dead_code)]
    pub(in crate::tui) fn reload_tui_config(&mut self) {
        let (config, warning) = load_tui_config(&self.state_dir);
        self.apply_tui_config(config, warning);
    }

    fn apply_tui_config(&mut self, config: TuiConfig, warning: Option<String>) {
        let worktree_sizes_visible = self.worktree_sizes_visible();
        self.footer_config = config.footer;
        if self.worktree_sizes_visible() != worktree_sizes_visible {
            self.worktree_sizes_checked_at = None;
        }
        self.icon_mode = config.icon_mode;
        self.images.mode = config.model_images;
        self.committed_theme_id = config.theme_id_enum;
        self.theme_color_overrides = config.color_overrides;
        let preview_selected = if self.theme_preview_active {
            match self.settings.popover {
                Some(SettingsPopover::Theme { selected }) => Some(selected),
                _ => None,
            }
        } else {
            None
        };
        let effective_theme = match preview_selected {
            Some(selected) => ThemeId::ALL
                .get(selected)
                .copied()
                .unwrap_or(self.committed_theme_id),
            None => {
                self.theme_preview_active = false;
                self.committed_theme_id
            }
        };
        let palette = resolve_theme_palette(effective_theme, &self.theme_color_overrides);
        self.theme_id = effective_theme.id().to_owned();
        if self.palette != palette {
            self.palette = palette;
            self.dashboard_frame_cache.clear();
        }
        self.max_auto_open_panes = config.panes.max_auto_open;
        self.remote_push_after_task_delivery = config.git.remote_push_after_task_delivery;
        self.pr_ui_preview = config.git.pr_ui_preview;
        self.apply_chat_default_mode_approval(config.chat_default_mode_approval);
        self.max_active_tasks_config = config.tasks.max_active;
        self.max_active_tasks = effective_max_active_tasks(config.tasks.max_active);
        self.dashboard_max_age_hours_config = config.tasks.dashboard_max_age_hours;
        self.dashboard_max_age_hours =
            effective_dashboard_max_age_hours(config.tasks.dashboard_max_age_hours);
        let dashboard_tasks_mode = effective_dashboard_tasks_mode(config.tasks.dashboard_tasks);
        if self.dashboard_tasks_mode != dashboard_tasks_mode {
            self.dashboard_tasks_mode = dashboard_tasks_mode;
            self.dashboard_frame_cache.clear();
            if dashboard_tasks_mode == DashboardTasksMode::Compact {
                self.dashboard_inline_progress_views.clear();
            }
        }
        self.dashboard_tasks_mode_config = config.tasks.dashboard_tasks;
        if self.label_definitions != config.labels {
            self.label_definitions = config.labels;
            self.dashboard_frame_cache.clear();
            self.sync_limit_relevance();
        }
        self.github_settings = config.github;
        let dashboard = self
            .chat_composer
            .as_mut()
            .map_or(&mut self.composer, |(_, global)| global);
        dashboard.mode = ComposerMode::Workflow;
        dashboard.workflow_id = config.composer.workflow_id;
        dashboard.targets = config.composer.targets;
        dashboard.role_overrides = config.composer.role_overrides;
        dashboard.interactive_harness = config.composer.interactive_harness;
        dashboard.interactive_preset = config.composer.interactive_preset;
        if warning.is_none() {
            self.workflow_overrides = config.workflow_overrides;
            self.publish_workspace_automation();
        }
        self.config_warning = warning;
        self.harness_limits_refresh_due = true;
        self.invalidate_opencode_limits();
    }

    /// Cache the Chats setting for Settings rendering. Permission workers
    /// read the document fresh, so a change only invalidates previews and
    /// clears stale displayed snapshots for open unpinned chats to refresh.
    /// Explicit pins and submitted turns keep their frozen permissions.
    pub(in crate::tui) fn apply_chat_default_mode_approval(&mut self, policy: ApprovalPolicy) {
        if self.chat_default_mode_approval == policy {
            return;
        }
        self.chat_default_mode_approval = policy;
        self.permission_previews.invalidate();
        self.composer.displayed_permissions = None;
        if let Some((_, composer)) = &mut self.chat_composer {
            composer.displayed_permissions = None;
        }
        for composer in self.chat_drafts.values_mut() {
            composer.displayed_permissions = None;
        }
        for tab in &mut self.tabs {
            if let MainTabKind::CodexSession(tab) = &mut tab.kind
                && let Some(proposal) = &mut tab.proposal
            {
                proposal.displayed_permissions = None;
            }
        }
    }

    pub(in crate::tui) fn start_model_catalog_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.refresh_catalog(app_tx, false);
    }
    pub(in crate::tui) fn refresh_catalog(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        hourly: bool,
    ) {
        if !self.ensure_workspace_owner("refresh the model catalog") {
            return;
        }
        if self.model_catalog_pending || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.model_catalog_pending = true;
        self.provider_health.clear_discoveries();
        self.notifications.accepted.clear();
        let unchanged = if hourly {
            self.notifications.opencode_ids()
        } else {
            None
        };
        let base = self.state_dir.clone();
        let cached = self.model_catalog.clone();
        let tx = app_tx.clone();
        let priority = self
            .composer
            .targets
            .get(&InteractiveHarness::OpenCode)
            .and_then(|t| t.model.clone())
            .into_iter()
            .chain(
                self.forgra_config
                    .harness_profiles
                    .values()
                    .filter(|p| p.harness.real_kind() == HarnessKind::OpenCode)
                    .filter_map(|p| p.model.clone()),
            )
            .collect();
        tokio::spawn(async move {
            let partial_tx = tx.clone();
            let refresh = crate::harness_catalog::refresh_progressively(
                base,
                cached,
                priority,
                unchanged,
                move |partial| {
                    let _ = partial_tx.send(TuiMessage::CatalogPartial(
                        partial.catalog.clone(),
                        partial.fresh.clone(),
                        partial.discoveries.clone(),
                    ));
                },
            )
            .await;
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
                refresh,
            )));
        });
    }

    pub(in crate::tui) fn begin_harness_limits_refresh(&mut self) -> u64 {
        self.limit_relevance.codex_read_due = false;
        if let Some(overlay) = &mut self.harness_limits_overlay {
            overlay.codex_read_due = false;
        }
        self.harness_limits_generation += 1;
        self.harness_limits_pending = true;
        self.harness_limits_refresh_due = false;
        self.harness_limits_generation
    }

    pub(in crate::tui) fn start_harness_limits_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !self.owns_workspace()
            || self.harness_limits_pending
            || tokio::runtime::Handle::try_current().is_err()
        {
            return false;
        }
        let include_codex = self.limit_relevance.codex
            || self.harness_limits_overlay.as_ref().is_some_and(|overlay| {
                matches!(overlay.view, LimitsView::Codex | LimitsView::Overview)
            });
        let generation = self.begin_harness_limits_refresh();
        let base = self.state_dir.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let refresh = refresh_harness_limits(base, include_codex).await;
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
                generation, refresh,
            )));
        });
        true
    }

    pub(in crate::tui) fn start_github_sync(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        self.start_tracker_sync_worker(app_tx, None)
    }

    pub(in crate::tui) fn start_github_sync_for_connectors(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        connector_ids: Vec<String>,
    ) -> bool {
        self.start_tracker_sync_worker(app_tx, Some(connector_ids))
    }

    pub(in crate::tui) fn has_enabled_trackers(&self) -> bool {
        self.connector_config_projection
            .snapshot()
            .config
            .trackers
            .values()
            .any(|tracker| tracker.enabled)
    }

    pub(in crate::tui) fn has_auto_create_tracker(&self) -> bool {
        self.connector_config_projection
            .snapshot()
            .config
            .auto_create_tracker_config()
            .is_some()
    }

    pub(in crate::tui) fn start_startup_tracker_label_sync(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !self.owns_workspace()
            || self.tracker_label_sync_pending
            || tokio::runtime::Handle::try_current().is_err()
        {
            return false;
        }
        let has_enabled_default = self
            .connector_config_projection
            .snapshot()
            .config
            .default_tracker_config()
            .is_some_and(|tracker| tracker.config.enabled);
        if !has_enabled_default {
            return false;
        }
        #[cfg(test)]
        let Some(clients) = self.tracker_claim_clients.clone() else {
            return false;
        };
        #[cfg(not(test))]
        let clients = crate::connectors::TrackerClaimClients::default();

        let edit_epoch = self.label_definitions_edit_epoch;
        let base = self.state_dir.clone();
        let tx = app_tx.clone();
        self.tracker_label_sync_pending = true;
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                crate::connectors::sync_default_tracker_label_definitions(&base, &clients)
                    .map_err(|error| format!("{error:#}"))
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::TrackerLabelSync {
                edit_epoch,
                result,
            }));
        });
        true
    }

    fn start_tracker_sync_worker(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        connector_ids: Option<Vec<String>>,
    ) -> bool {
        if !self.ensure_workspace_owner("sync trackers") {
            return false;
        }
        let should_sync = match &connector_ids {
            Some(connector_ids) => !connector_ids.is_empty(),
            None => self.has_enabled_trackers(),
        };
        if self.github_sync_pending
            || !should_sync
            || tokio::runtime::Handle::try_current().is_err()
        {
            return false;
        }
        let manual = connector_ids.is_none();
        if manual {
            self.dismissed_warnings.remove(&WarningSource::TrackerSync);
            self.record_manual_tracker_sync_reset(Instant::now());
        }
        self.github_sync_pending = true;
        let base = self.state_dir.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                if let Some(connector_ids) = connector_ids {
                    crate::connectors::sync_selected_trackers(&base, &connector_ids)
                        .map_err(|error| format!("{error:#}"))
                } else {
                    #[cfg(test)]
                    let result = crate::connectors::sync_all_trackers_with_apis(
                        &base,
                        Some(crate::github::empty_github_api()),
                        None,
                    );
                    #[cfg(not(test))]
                    let result = crate::connectors::sync_all_trackers(&base);
                    result.map_err(|error| format!("{error:#}"))
                }
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            let _ = tx.send(TuiMessage::Backlog(TuiBacklogMessage::GitHubSync {
                manual,
                result,
            }));
        });
        true
    }

    pub(in crate::tui) fn handle_terminal_focus_gained(&mut self) {
        self.terminal_focused = true;
        self.composer.reset_caret_blink();
        // Focus gain marks relevant domains due; cached data stays visible
        // until the worker publishes.
        self.git_status_dirty = true;
        self.git_history_checked_at = None;
        self.config_checked_at = None;
        self.skills_checked_at = None;
        self.invalidate_pending_project_refresh();
        self.dashboard_audit_cache.retry_failed_targets();
        self.permission_previews.invalidate();
        if let Some(tx) = self.runtime_tx.clone() {
            if self.branch_picker.is_some() {
                self.invalidate_repository_branch_candidates(Some(&tx));
            }
            self.start_project_refresh_worker_if_needed(&tx, Instant::now());
        }
    }

    pub(in crate::tui) fn handle_terminal_focus_lost(&mut self) {
        self.terminal_focused = false;
    }

    pub(in crate::tui) fn invalidate_pending_project_refresh(&mut self) {
        // Invalidate the in-flight result so the next worker reloads it.
        // Domain-specific dirty flags remain the caller's responsibility.
        if let Some(pending) = self.project_refresh_pending.as_mut() {
            pending.invalidated = true;
        }
    }

    pub(in crate::tui) fn invalidate_config_inputs(&mut self) {
        self.config_dirty = true;
        self.skills_dirty = true;
        self.permission_previews.invalidate();
        self.invalidate_pending_project_refresh();
        if let Some(tx) = self.runtime_tx.clone() {
            self.start_project_refresh_worker_if_needed(&tx, Instant::now());
        }
    }

    /// Event-triggered Git refresh: record dirty status and file data, then
    /// enqueue background inspection when the terminal is focused. Explicit
    /// user refreshes keep using the forced explicit-load path.
    pub(in crate::tui) fn request_git_event_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.git_status_dirty = true;
        self.mark_file_mentions_dirty();
        if file_mention_token_at(&self.composer.prompt, self.composer.cursor).is_some() {
            self.invalidate_repository_mention_candidates(Some(app_tx));
        }
        self.invalidate_pending_project_refresh();
        if self.terminal_focused {
            self.start_project_refresh_worker_if_needed(app_tx, Instant::now());
        }
    }

    pub(in crate::tui) fn request_git_event_refresh_via_runtime(&mut self) {
        if let Some(tx) = self.runtime_tx.clone() {
            self.request_git_event_refresh(&tx);
        } else {
            self.refresh_project_state();
        }
    }

    /// Explicit history open/focus: retain lazy-fetch behavior while loading
    /// only the history domain (plus any already-due status/stash work).
    pub(in crate::tui) fn request_history_open_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.git_history_dirty = true;
        self.invalidate_pending_project_refresh();
        if let Some(pending) = self.project_refresh_pending.as_mut() {
            pending.explicit_load = true;
        }
        self.start_project_refresh_worker_internal(app_tx, Instant::now(), false, true);
    }

    fn project_refresh_fingerprints(&self) -> ProjectRefreshFingerprints {
        ProjectRefreshFingerprints {
            config: self.config_fingerprint.clone(),
            skills: self.skills_fingerprint.clone(),
        }
    }

    pub(in crate::tui) fn git_panel_visible(&self) -> bool {
        self.side_panel_visible && self.active_side_panel == SidePanel::Git
    }

    pub(in crate::tui) fn note_git_panel_visibility(&mut self, was_visible: bool) {
        if !was_visible && self.git_panel_visible() {
            self.git_history_dirty = true;
            self.git_stashes_dirty = true;
        }
    }

    fn history_visible(&self) -> bool {
        self.git_panel_visible()
    }

    fn worktree_sizes_visible(&self) -> bool {
        self.worktree_prune_confirmation_anchor.is_some()
            || self.footer_config.fields.contains(&FooterField::Worktrees)
            || self
                .footer_config
                .right_fields
                .contains(&FooterField::Worktrees)
    }

    /// Domain needs for one refresh run, from in-memory deadlines only.
    /// `force` is explicit user action (`r`, post-mutation handlers).
    pub(in crate::tui) fn project_refresh_needs(
        &self,
        now: Instant,
        force: bool,
    ) -> ProjectRefreshNeeds {
        fn due(checked_at: Option<Instant>, now: Instant, interval: Duration) -> bool {
            checked_at.is_none_or(|checked| now.saturating_duration_since(checked) >= interval)
        }
        let focused = force || self.terminal_focused;
        let worktree_sizes_visible = self.worktree_sizes_visible();
        let stashes_due = self.git_panel_visible()
            && (force
                || (self.git_status.stash_count != Some(0)
                    && (self.git_stashes_dirty || !self.git_stashes_loaded)));
        ProjectRefreshNeeds {
            status: focused
                && (force
                    || self.git_status_dirty
                    || due(self.git_status_checked_at, now, GIT_STATUS_INTERVAL)),
            stashes: focused && stashes_due,
            history: focused
                && self.history_visible()
                && (force
                    || self.git_history_dirty
                    || !self.history_loaded
                    || due(self.git_history_checked_at, now, GIT_HISTORY_INTERVAL)),
            config: focused
                && (force
                    || self.config_dirty
                    || due(self.config_checked_at, now, CONFIG_PROBE_INTERVAL)),
            skills: focused
                && (force
                    || self.skills_dirty
                    || due(self.skills_checked_at, now, SKILLS_PROBE_INTERVAL)),
            worktree_sizes: worktree_sizes_visible
                && (force
                    || (self.terminal_focused
                        && (self.worktree_sizes_checked_at.is_none()
                            || self.worktree_prune_confirmation_anchor.is_some()))),
        }
    }

    pub(in crate::tui) fn refresh_project_state(&mut self) {
        self.dashboard_audit_cache.retry_failed_targets();
        self.invalidate_pending_project_refresh();
        let needs = self.project_refresh_needs(Instant::now(), true);
        let repo_context = self.repo_context.clone();
        let history_hint = (!needs.status && needs.history).then(|| {
            (
                self.git_status.head_oid.clone(),
                self.git_status.upstream.clone(),
            )
        });
        let snapshot =
            crate::git::with_git_intent_sync(crate::git::GitInvocationIntent::ExplicitLoad, || {
                load_project_refresh_snapshot_with_context(
                    &self.base_dir,
                    &self.state_dir,
                    self.git_base_dir(),
                    &self.explorer.root,
                    &self.explorer.expanded,
                    self.workflow_target_git_root.as_deref(),
                    needs,
                    &self.project_refresh_fingerprints(),
                    repo_context,
                    history_hint,
                    true,
                )
            });
        self.apply_project_refresh_snapshot(snapshot);
    }

    pub(in crate::tui) fn start_project_refresh_worker_if_needed(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
    ) -> bool {
        self.start_project_refresh_worker_internal(app_tx, now, false, false)
    }

    /// Explicit refresh (`r`): forces due domains with explicit-load Git
    /// behavior instead of background inspection.
    pub(in crate::tui) fn start_project_refresh_worker_forced(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
    ) -> bool {
        self.start_project_refresh_worker_internal(app_tx, now, true, true)
    }

    /// Handler entry point for explicit refreshes. Enqueues worker work when
    /// a runtime is available; falls back to the synchronous load only where
    /// no runtime exists (tests and pre-runtime paths). A pending refresh is
    /// coalesced and upgraded to an explicit forced follow-up.
    pub(in crate::tui) fn request_project_refresh(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.dashboard_audit_cache.retry_failed_targets();
        if self.branch_picker.is_some() {
            self.invalidate_repository_branch_candidates(Some(app_tx));
        }
        self.invalidate_pending_project_refresh();
        if let Some(pending) = self.project_refresh_pending.as_mut() {
            pending.force = true;
            pending.explicit_load = true;
        }
        if self.start_project_refresh_worker_forced(app_tx, Instant::now()) {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            self.refresh_project_state();
        }
    }

    /// Same as `request_project_refresh` using the stored runtime sender.
    #[allow(dead_code)]
    pub(in crate::tui) fn request_project_refresh_via_runtime(&mut self) {
        match self.runtime_tx.clone() {
            Some(tx) => self.request_project_refresh(&tx),
            None => self.refresh_project_state(),
        }
    }

    fn start_project_refresh_worker_internal(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        force: bool,
        explicit_load: bool,
    ) -> bool {
        if self.project_refresh_pending.is_some() || tokio::runtime::Handle::try_current().is_err()
        {
            return false;
        }
        self.project_refresh_request_id = self.project_refresh_request_id.wrapping_add(1);
        let request_id = self.project_refresh_request_id;
        self.project_refresh_pending = Some(ProjectRefreshPending {
            request_id,
            started_at: now,
            warned_stale: false,
            invalidated: false,
            force,
            explicit_load,
        });
        let needs = self.project_refresh_needs(now, force);
        let fingerprints = self.project_refresh_fingerprints();
        let repo_context = self.repo_context.clone();
        let history_hint = (!needs.status && needs.history).then(|| {
            (
                self.git_status.head_oid.clone(),
                self.git_status.upstream.clone(),
            )
        });
        let intent = if explicit_load {
            crate::git::GitInvocationIntent::ExplicitLoad
        } else {
            crate::git::GitInvocationIntent::BackgroundInspection
        };
        let base_dir = self.base_dir.clone();
        let state_dir = self.state_dir.clone();
        let git_base_dir = self.git_base_dir().to_path_buf();
        let explorer_root = self.explorer.root.clone();
        let explorer_expanded = self.explorer.expanded.clone();
        let explorer_visible = self.explorer_visible();
        let workflow_target_git_root = self.workflow_target_git_root.clone();
        let signatures = self.projection_signatures.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                crate::git::with_git_intent_sync(
                    intent,
                    || -> std::result::Result<Option<ProjectRefreshSnapshot>, String> {
                        let can_skip = !force
                            && !needs.status
                            && !needs.stashes
                            && !needs.history
                            && !needs.config
                            && !needs.skills
                            && !needs.worktree_sizes;
                        let signature = project_refresh_signature(
                            &state_dir,
                            &explorer_root,
                            explorer_visible,
                            &explorer_expanded,
                            workflow_target_git_root.as_deref(),
                        );
                        if can_skip {
                            let guard = signatures
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if guard.project.as_ref() == Some(&signature) {
                                return Ok(None);
                            }
                        }
                        let snapshot = load_project_refresh_snapshot_with_context(
                            &base_dir,
                            &state_dir,
                            &git_base_dir,
                            &explorer_root,
                            &explorer_expanded,
                            workflow_target_git_root.as_deref(),
                            needs,
                            &fingerprints,
                            repo_context,
                            history_hint,
                            force,
                        );
                        signatures
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .project = Some(signature);
                        Ok(Some(snapshot))
                    },
                )
            })
            .await
            .map_err(|error| format!("{error:#}"))
            .and_then(|result| result);
            match result {
                Ok(Some(snapshot)) => {
                    let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::Project {
                        request_id,
                        result: Box::new(Ok(snapshot)),
                    }));
                }
                Ok(None) => {
                    let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::ProjectUnchanged {
                        request_id,
                    }));
                }
                Err(error) => {
                    let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::Project {
                        request_id,
                        result: Box::new(Err(error)),
                    }));
                }
            }
        });
        true
    }

    pub(in crate::tui) fn service_project_refresh_stale_warning(&mut self, now: Instant) -> bool {
        let Some(pending) = self.project_refresh_pending.as_mut() else {
            return false;
        };
        if pending.warned_stale
            || now
                .checked_duration_since(pending.started_at)
                .is_none_or(|elapsed| elapsed < PROJECT_REFRESH_STALE_WARNING_AFTER)
        {
            return false;
        }
        pending.warned_stale = true;
        self.project_warning = Some(format!(
            "Project refresh is still running after {}s",
            PROJECT_REFRESH_STALE_WARNING_AFTER.as_secs()
        ));
        true
    }

    pub(in crate::tui) fn handle_project_refresh_finished(
        &mut self,
        request_id: u64,
        result: ProjectRefreshResult,
    ) {
        let Some(pending) = self.project_refresh_pending.as_ref() else {
            return;
        };
        if pending.request_id != request_id {
            return;
        }
        let invalidated = pending.invalidated;
        let follow_up_force = pending.force;
        let follow_up_explicit = pending.explicit_load;
        self.project_refresh_pending = None;
        if invalidated {
            self.projection_signatures
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .project = None;
            if (follow_up_force || self.terminal_focused)
                && let Some(tx) = self.runtime_tx.clone()
            {
                self.start_project_refresh_worker_internal(
                    &tx,
                    Instant::now(),
                    follow_up_force,
                    follow_up_explicit,
                );
            }
            return;
        }
        match result {
            Ok(snapshot) => {
                let stash_follow_up = self.apply_project_refresh_snapshot(snapshot);
                // A status result can make visible history or stashes dirty
                // (branch/HEAD/upstream or stash count changes). Start that
                // coalesced follow-up immediately while focused.
                let now = Instant::now();
                let needs = self.project_refresh_needs(now, false);
                if self.terminal_focused
                    && (needs.history || stash_follow_up)
                    && let Some(tx) = self.runtime_tx.clone()
                {
                    self.start_project_refresh_worker_internal(&tx, now, false, false);
                }
            }
            Err(error) => {
                self.fail_git_status(error.clone());
                self.project_warning = Some(format!("Project refresh failed: {error}"));
            }
        }
    }

    pub(in crate::tui) fn handle_project_refresh_unchanged(&mut self, request_id: u64) {
        let Some(pending) = self.project_refresh_pending.as_ref() else {
            return;
        };
        if pending.request_id != request_id {
            return;
        }
        let invalidated = pending.invalidated;
        let follow_up_force = pending.force;
        let follow_up_explicit = pending.explicit_load;
        self.project_refresh_pending = None;
        if invalidated {
            self.projection_signatures
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .project = None;
            if (follow_up_force || self.terminal_focused)
                && let Some(tx) = self.runtime_tx.clone()
            {
                self.start_project_refresh_worker_internal(
                    &tx,
                    Instant::now(),
                    follow_up_force,
                    follow_up_explicit,
                );
            }
        }
    }

    fn apply_project_refresh_snapshot(&mut self, snapshot: ProjectRefreshSnapshot) -> bool {
        // Permission previews keep their cached display across unrelated
        // refreshes; only a config/trust input revision invalidates them.
        let now = Instant::now();
        let mut warnings = Vec::new();
        let mut stash_follow_up = false;
        match snapshot.explorer_rows {
            Ok(rows) => self.explorer.replace_rows(rows),
            Err(error) => warnings.push(format!("Explorer refresh failed: {error}")),
        }
        let new_stashes = snapshot.git_stashes;
        let status_loaded_ok = matches!(snapshot.git_status, Some(Ok(_)));
        if let Some(git_status) = snapshot.git_status {
            self.git_status_checked_at = Some(now);
            self.git_status_dirty = false;
            match git_status {
                Ok(mut status) => {
                    let branch_label_changed = self.git_status.branch != status.branch;
                    let upstream_changed = self.git_status.upstream != status.upstream
                        || self.git_status.ahead != status.ahead
                        || self.git_status.behind != status.behind;
                    let had_branch = self.git_status.branch.is_some();
                    let head_changed = self.git_status.head_oid != status.head_oid;
                    let groups_changed = self.git_status.groups != status.groups;
                    let previous_stash_count = self.git_status.stash_count;
                    let stash_count = status.stash_count;
                    let previous_stashes = std::mem::take(&mut self.git_status.stashes);
                    if stash_count == Some(0) {
                        status.stashes.clear();
                        self.git_stashes_loaded = true;
                        self.git_stashes_dirty = false;
                    } else if let Some(stashes) = new_stashes.clone() {
                        match stashes {
                            Ok(stashes) => {
                                status.stashes = stashes;
                                self.git_stashes_loaded = true;
                                self.git_stashes_dirty = false;
                            }
                            Err(error) => {
                                status.stashes = previous_stashes;
                                self.git_stashes_dirty = true;
                                warnings.push(format!("Git stash refresh failed: {error}"));
                            }
                        }
                    } else {
                        status.stashes = previous_stashes;
                        if stash_count != previous_stash_count {
                            self.git_stashes_loaded = stash_count == Some(0);
                            self.git_stashes_dirty = stash_count != Some(0);
                            if self.git_panel_visible()
                                && stash_count != Some(0)
                                && self.terminal_focused
                            {
                                stash_follow_up = true;
                            }
                        }
                    }
                    if branch_label_changed || upstream_changed || head_changed {
                        self.git_history_dirty = true;
                        self.git_history_checked_at = None;
                        self.repository_index_dirty = true;
                        self.explorer_index_dirty = true;
                    }
                    if had_branch && (branch_label_changed || head_changed) {
                        self.reload_branch_tabs(self.runtime_tx.clone().as_ref());
                    }
                    if branch_label_changed
                        && self.branch_picker.is_some()
                        && let Some(tx) = self.runtime_tx.clone()
                    {
                        self.invalidate_repository_branch_candidates(Some(&tx));
                    }
                    self.publish_git_status(status);
                    if groups_changed {
                        self.update_mention_changed_flags();
                        self.repository_index_dirty = true;
                        self.explorer_index_dirty = true;
                    }
                    if groups_changed || branch_label_changed || head_changed {
                        self.chat_mention_status_dirty = true;
                    }
                    if (groups_changed || branch_label_changed || head_changed)
                        && file_mention_token_at(&self.composer.prompt, self.composer.cursor)
                            .is_some()
                        && let Some(tx) = self.runtime_tx.clone()
                    {
                        self.invalidate_repository_mention_candidates(Some(&tx));
                    }
                }
                Err(error) => {
                    self.fail_git_status(error.clone());
                    warnings.push(format!("Git status refresh failed: {error}"));
                }
            }
        }
        if let Some(stashes) = new_stashes
            && !status_loaded_ok
        {
            match stashes {
                Ok(stashes) => {
                    self.git_status.stashes = stashes;
                    self.git_stashes_loaded = true;
                    self.git_stashes_dirty = false;
                    self.rebuild_git_rows();
                }
                Err(error) => {
                    self.git_stashes_dirty = true;
                    warnings.push(format!("Git stash refresh failed: {error}"));
                }
            }
        }
        if let Some(git_history) = snapshot.git_history {
            self.git_history_checked_at = Some(now);
            self.git_history_dirty = false;
            match git_history {
                Ok(history) => self.apply_git_history_refresh(history),
                Err(error) => {
                    if !self.history_loaded {
                        self.git_history = GitHistorySnapshot::unavailable(error.clone());
                    }
                    warnings.push(format!("Git history refresh failed: {error}"));
                }
            }
        }
        if snapshot.skills_checked {
            self.skills_checked_at = Some(now);
            self.skills_dirty = false;
        }
        if let Some(claude_skills) = snapshot.claude_skills {
            self.cached_claude_skills = claude_skills;
        }
        if let Some(skill_names) = snapshot.skill_names {
            match skill_names {
                Ok(names) => self.cached_skill_names = names,
                Err(error) => warnings.push(format!("Skill refresh failed: {error}")),
            }
        }
        if let Some(fingerprint) = snapshot.skills_fingerprint {
            self.skills_fingerprint = Some(fingerprint);
        }
        let worktree_sizes_included = snapshot.worktree_sizes_included;
        if worktree_sizes_included {
            self.worktree_sizes_checked_at = Some(now);
        }
        match snapshot.worktrees {
            Ok(mut snapshot) => {
                if !worktree_sizes_included && snapshot.idle_reclaimable_bytes.is_none() {
                    // Retain last measured sizes while the worktree view is
                    // closed; counts are always fresh.
                    snapshot.idle_reclaimable_bytes = self.worktree_snapshot.idle_reclaimable_bytes;
                }
                self.worktree_snapshot = snapshot;
                self.worktree_warning = None;
            }
            Err(error) => {
                self.worktree_warning = Some(format!("Worktree refresh failed: {error}"));
                warnings.push(format!("Worktree refresh failed: {error}"));
            }
        }
        match snapshot.backlog_items {
            Ok(items) => {
                self.backlog_items = items;
                self.backlog_warning = None;
                self.clamp_backlog_selection();
            }
            Err(error) => {
                self.backlog_warning = Some(format!("Backlog load failed: {error}"));
                warnings.push(format!("Backlog load failed: {error}"));
            }
        }
        if snapshot.config_checked {
            self.config_checked_at = Some(now);
            self.config_dirty = false;
            let was_stale = self.permission_previews_stale;
            if snapshot.config_unreadable
                || (snapshot.config_input_changed && snapshot.config_fingerprint.is_none())
            {
                self.permission_previews_stale = true;
            } else if snapshot.config_input_changed {
                self.permission_previews_stale = false;
                self.permission_previews.invalidate();
            } else {
                // Confirming the previously evaluated digest clears a stale
                // marker without reloading the preview.
                self.permission_previews_stale = false;
                if was_stale {
                    self.permission_previews.clear_failure_warnings();
                }
            }
        }
        if let Some(fingerprint) = snapshot.config_fingerprint {
            self.config_fingerprint = Some(fingerprint);
        }
        if let Some(repo_context) = snapshot.repo_context {
            self.repo_context = Some(repo_context);
        }
        if let Some(config) = snapshot.forgra_config {
            let changed = self.forgra_config != config;
            let picker = match self.settings.popover {
                Some(SettingsPopover::Harness { selected }) if changed => {
                    let role = self.selected_settings_role();
                    Some((role, selected, self.settings_harness_choices(role)))
                }
                _ => None,
            };
            self.forgra_config = config;
            if let Some((role, selected, before)) = picker {
                let after = self.settings_harness_choices(role);
                if before != after {
                    self.layout.popover_hits.clear();
                    self.settings.popover = before
                        .get(selected)
                        .and_then(|choice| after.iter().position(|entry| entry == choice))
                        .map(|selected| SettingsPopover::Harness { selected });
                }
            }
            if changed {
                self.invalidate_opencode_limits();
            }
        }
        if let Some((config, warning)) = snapshot.tui_config {
            self.apply_tui_config(config, warning);
        }
        if let Some(cached) = snapshot.workflow_target_settings
            && self.workflow_target_git_root.as_deref() == Some(cached.root.as_path())
            && cached.root != self.state_dir
        {
            self.workflow_target_settings_cache = Some(cached);
        }
        self.project_warning = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        };
        stash_follow_up
    }

    fn update_mention_changed_flags(&mut self) {
        let mut changed = BTreeSet::new();
        for (_, entries) in self.git_status.groups.groups() {
            for entry in entries {
                changed.insert(entry.path.clone());
                if let Some(old) = &entry.old_path {
                    changed.insert(old.clone());
                }
            }
        }
        for candidate in &mut self.file_mention_candidates {
            candidate.changed = changed.contains(&candidate.path);
        }
    }

    pub(in crate::tui) fn persist_tui_state(&mut self) {
        self.tui_state_dirty = TuiStateDirty::Clean;
        self.persist_tui_state_snapshot(capture_tui_state(self));
    }

    pub(in crate::tui) fn persist_tui_state_if_changed(&mut self) {
        self.tui_state_dirty = TuiStateDirty::Clean;
        let state = capture_tui_state(self);
        if self.latest_layout() == Some(&state) {
            return;
        }
        self.persist_tui_state_snapshot(state);
    }

    fn persist_tui_state_snapshot(&mut self, state: TuiState) {
        if !self.owns_workspace() {
            return;
        }
        if let Some(writer) = &mut self.writer {
            writer.submit(state);
            return;
        }
        match save_tui_state(&self.state_dir, state.clone()) {
            Ok(()) => self.ui_state_warning = None,
            Err(error) => self.ui_state_warning = Some(format!("TUI state save failed: {error:#}")),
        }
        if self.ui_state_warning.is_none() {
            self.last_tui_state_snapshot = Some(state);
        }
    }
}

fn worktree_prune_status_message(report: &WorktreePruneReport) -> String {
    let reclaimed = format_byte_size(report.reclaimed_bytes);
    if report.failed_count > 0 {
        return format!(
            "pruned {} idle pooled worktree slot(s), reclaimed {}; {} blocked",
            report.slot_count, reclaimed, report.failed_count
        );
    }
    format!(
        "pruned {} idle pooled worktree slot(s), reclaimed {}",
        report.slot_count, reclaimed
    )
}

fn worktree_prune_warning(report: &WorktreePruneReport) -> Option<String> {
    if report.failed_count == 0 {
        return None;
    }
    let details = report
        .failures
        .iter()
        .take(3)
        .map(|failure| format!("{} at {}: {}", failure.slot_id, failure.path, failure.error))
        .collect::<Vec<_>>()
        .join("; ");
    let suffix = if report.failed_count > 3 {
        format!("; {} more", report.failed_count - 3)
    } else {
        String::new()
    };
    Some(format!(
        "Worktree prune blocked {} slot(s): {details}{suffix}",
        report.failed_count
    ))
}

#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn load_project_refresh_snapshot(
    base_dir: &Utf8Path,
    state_dir: &Utf8Path,
    git_base_dir: &Utf8Path,
    explorer_root: &Utf8Path,
    explorer_expanded: &BTreeSet<Utf8PathBuf>,
    workflow_target_git_root: Option<&Utf8Path>,
    needs: ProjectRefreshNeeds,
    fingerprints: &ProjectRefreshFingerprints,
) -> ProjectRefreshSnapshot {
    load_project_refresh_snapshot_with_context(
        base_dir,
        state_dir,
        git_base_dir,
        explorer_root,
        explorer_expanded,
        workflow_target_git_root,
        needs,
        fingerprints,
        None,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn load_project_refresh_snapshot_with_context(
    base_dir: &Utf8Path,
    state_dir: &Utf8Path,
    git_base_dir: &Utf8Path,
    explorer_root: &Utf8Path,
    explorer_expanded: &BTreeSet<Utf8PathBuf>,
    workflow_target_git_root: Option<&Utf8Path>,
    needs: ProjectRefreshNeeds,
    fingerprints: &ProjectRefreshFingerprints,
    supplied_repo_context: Option<crate::git::RepoContext>,
    history_hint: Option<(Option<String>, Option<String>)>,
    reload_tui_config: bool,
) -> ProjectRefreshSnapshot {
    crate::tui::projections::record_projection_load();
    // Legacy cadence (explorer, backlog, workflow settings, worktree counts)
    // runs every tick. Git/config/skills domains load only when due.
    // Config/trust and skills probes fingerprint their exact inputs first:
    // unchanged digests skip evaluation and parsing entirely.
    let context_needed = needs.config || needs.skills;
    let (repo_context, context_error, context_attempted) =
        if let Some(context) = supplied_repo_context {
            (Some(context), false, true)
        } else if context_needed {
            match crate::git::RepoContext::resolve(git_base_dir) {
                Ok(Some(context)) => (Some(context), false, true),
                Ok(None) => (None, false, true),
                Err(_) => (None, true, true),
            }
        } else {
            (None, false, false)
        };
    let config_probe = needs.config.then(|| {
        config_input_fingerprint(
            state_dir,
            repo_context.as_ref(),
            context_error,
            context_attempted,
        )
    });
    let config_inputs_changed = config_probe.as_ref().is_some_and(|probe| {
        probe.unreadable || Some(probe.digest.as_str()) != fingerprints.config.as_deref()
    });
    let config_changed = needs.config && config_inputs_changed;
    let mut config_unreadable =
        needs.config && config_probe.as_ref().is_some_and(|probe| probe.unreadable);
    let mut forgra_config = if config_changed && !config_unreadable {
        crate::runtime_config::load_validated_forgra_config(state_dir).ok()
    } else {
        None
    };
    // Recheck the content digest after evaluation. A published fingerprint
    // must describe the exact inputs that produced the evaluated preview.
    let mut config_fingerprint = None;
    if needs.config
        && !config_unreadable
        && (!config_changed || forgra_config.is_some())
        && let Some(probe) = &config_probe
    {
        let after = config_input_fingerprint(
            state_dir,
            repo_context.as_ref(),
            context_error,
            context_attempted,
        );
        if after.unreadable {
            config_unreadable = true;
            forgra_config = None;
        } else if after.digest == probe.digest {
            config_fingerprint = Some(probe.digest.clone());
        }
    }
    let git_root = repo_context.as_ref().map(|context| context.root.as_path());
    let skills_inputs = needs
        .skills
        .then(|| skills_input_fingerprint(base_dir, git_root))
        .flatten();
    let skills_parse = needs.skills
        && (skills_inputs.is_none() || skills_inputs.as_ref() != fingerprints.skills.as_ref());
    let mut skill_names = skills_parse.then(|| {
        try_load_discovered_skill_names_with_git_root(base_dir, git_root)
            .map_err(|error| format!("{error:#}"))
    });
    let mut claude_skills = skills_parse.then(|| {
        crate::skills::SkillRegistry::claude_with_git_root(base_dir, git_root)
            .map(|registry| registry.names().map(str::to_owned).collect())
            .unwrap_or_default()
    });
    let mut skills_fingerprint = None;
    if skills_parse && skill_names.as_ref().is_some_and(Result::is_ok) {
        // Publish a manifest digest only when a fresh check still
        // matches the inputs that the parse read.
        let after = skills_input_fingerprint(base_dir, git_root);
        if after.is_some() && after == skills_inputs {
            skills_fingerprint = skills_inputs;
        } else {
            skill_names = None;
            claude_skills = None;
        }
    }
    let git_status = needs
        .status
        .then(|| try_load_git_status(git_base_dir).map_err(|error| format!("{error:#}")));
    let loaded_status = git_status.as_ref().and_then(|result| result.as_ref().ok());
    let status_counts = loaded_status.map(|snapshot| (snapshot.ahead, snapshot.behind));
    let (status_head_oid, status_upstream) = if let Some(snapshot) = loaded_status {
        (snapshot.head_oid.clone(), snapshot.upstream.clone())
    } else if let Some((head, upstream)) = history_hint {
        (head, upstream)
    } else {
        (None, None)
    };
    let git_stashes = if needs.stashes {
        match &git_status {
            Some(Ok(status)) if status.stash_count == Some(0) => None,
            Some(Err(_)) => None,
            _ => Some(try_load_git_stashes(git_base_dir).map_err(|error| format!("{error:#}"))),
        }
    } else {
        None
    };
    ProjectRefreshSnapshot {
        explorer_rows: load_explorer_rows(explorer_root, explorer_expanded)
            .map_err(|error| format!("{error:#}")),
        git_status,
        git_stashes,
        git_history: needs.history.then(|| {
            match status_counts {
                Some((ahead, behind)) => try_load_git_history_with_status(
                    git_base_dir,
                    status_upstream.as_deref(),
                    status_head_oid.as_deref(),
                    ahead,
                    behind,
                ),
                None => try_load_git_history_with_upstream(
                    git_base_dir,
                    status_upstream.as_deref(),
                    status_head_oid.as_deref(),
                ),
            }
            .map_err(|error| format!("{error:#}"))
        }),
        backlog_items: load_backlog_items(state_dir).map_err(|error| format!("{error:#}")),
        claude_skills,
        skill_names,
        skills_checked: needs.skills,
        worktrees: crate::git::worktree_inventory(state_dir, needs.worktree_sizes)
            .map(WorktreeSnapshot::from)
            .map_err(|error| format!("{error:#}")),
        worktree_sizes_included: needs.worktree_sizes,
        forgra_config,
        config_checked: needs.config,
        config_input_changed: config_changed,
        config_unreadable,
        config_fingerprint,
        skills_fingerprint,
        repo_context: repo_context.filter(|_| context_attempted),
        tui_config: reload_tui_config.then(|| load_tui_config(state_dir)),
        workflow_target_settings: load_workflow_target_settings(
            state_dir,
            workflow_target_git_root,
        ),
    }
}

fn skills_input_fingerprint(base_dir: &Utf8Path, git_root: Option<&Utf8Path>) -> Option<String> {
    crate::skills::SkillRegistry::manifest_fingerprint_with_git_root(base_dir, git_root).ok()
}

struct ConfigInputProbe {
    digest: String,
    unreadable: bool,
}

fn hash_input_file(hasher: &mut sha2::Sha256, unreadable: &mut bool, path: &Utf8Path) {
    use sha2::Digest;
    hasher.update(path.as_str().as_bytes());
    hasher.update(b"\0");
    match std::fs::read(path) {
        Ok(bytes) => {
            hasher.update(bytes.len().to_le_bytes());
            hasher.update(&bytes);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            hasher.update(b"absent");
        }
        Err(error) => {
            *unreadable = true;
            hasher.update(format!("unreadable:{:?}", error.kind()).as_bytes());
        }
    }
}

/// Content digest of every config input the display evaluation reads:
/// the Forgra config, the TUI document, and the repository identity.
/// Missing files are an ordinary input state; unreadable files mark the
/// probe unreadable so display state can show stale and retry. Uses the
/// supplied repository context and never spawns Git.
fn config_input_fingerprint(
    state_dir: &Utf8Path,
    repo_context: Option<&crate::git::RepoContext>,
    context_error: bool,
    context_attempted: bool,
) -> ConfigInputProbe {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let mut unreadable = false;
    hash_input_file(
        &mut hasher,
        &mut unreadable,
        &crate::harness_config::config_path(state_dir),
    );
    hash_input_file(
        &mut hasher,
        &mut unreadable,
        &crate::runtime_config::tui_document::tui_config_path(state_dir),
    );
    if let Some(context) = repo_context {
        hasher.update(b"repository:");
        hasher.update(context.identity().as_str().as_bytes());
        hasher.update(b"\0");
    } else if context_error {
        unreadable = true;
        hasher.update(b"unresolved");
    } else if context_attempted {
        hasher.update(b"not-a-repository");
    } else {
        hasher.update(b"not-probed");
    }
    ConfigInputProbe {
        digest: format!("{:x}", hasher.finalize()),
        unreadable,
    }
}
