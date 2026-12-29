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
                        self.refresh_project_state();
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
                if let Some(worker) = worker {
                    crate::tui::codex_session::spawn_muse_clear_after_shutdown(
                        worker,
                        tab_id,
                        app_tx.clone(),
                    );
                } else {
                    self.clear_chat_in_place();
                }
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
                self.refresh_project_state();
            }
            Err(error) => {
                self.error_message = Some(format!("{error:#}"));
                self.refresh_project_state();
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
        self.refresh_project_state();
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

    fn stop_waiting_active_task(&mut self, task_key: TaskKey) -> Result<bool> {
        let Some(active) = self.active_tasks.get(&task_key) else {
            return Ok(false);
        };
        if active.phase == ActiveTaskPhase::Queued {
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
        self.refresh_project_state();
        Ok(true)
    }

    pub(in crate::tui) fn reload_tui_config(&mut self) {
        let (config, warning) = load_tui_config(&self.state_dir);
        self.footer_config = config.footer;
        self.icon_mode = config.icon_mode;
        self.images.mode = config.model_images;
        self.theme_id = config.theme_id;
        self.palette = config.theme;
        self.max_auto_open_panes = config.panes.max_auto_open;
        self.remote_push_after_task_delivery = config.git.remote_push_after_task_delivery;
        self.max_active_tasks_config = config.tasks.max_active;
        self.max_active_tasks = effective_max_active_tasks(config.tasks.max_active);
        self.dashboard_max_age_hours_config = config.tasks.dashboard_max_age_hours;
        self.dashboard_max_age_hours =
            effective_dashboard_max_age_hours(config.tasks.dashboard_max_age_hours);
        self.label_definitions = config.labels;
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
        self.muse_discovery = None;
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
            let refresh = crate::harness_catalog::refresh_progressively(
                base,
                cached,
                priority,
                unchanged,
                |partial| {
                    let _ = tx.send(TuiMessage::CatalogPartial(
                        partial.catalog.clone(),
                        partial.fresh.clone(),
                        partial.muse,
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
            || self
                .harness_limits_overlay
                .as_ref()
                .is_some_and(|overlay| overlay.view == LimitsView::Overview);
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
                result,
            }));
        });
        true
    }

    pub(in crate::tui) fn handle_terminal_focus_gained(&mut self) {
        self.terminal_focused = true;
        self.composer.reset_caret_blink();
    }

    pub(in crate::tui) fn handle_terminal_focus_lost(&mut self) {
        self.terminal_focused = false;
    }

    pub(in crate::tui) fn invalidate_pending_project_refresh(&mut self) {
        self.permission_previews.invalidate();
        if let Some(pending) = self.project_refresh_pending.as_mut() {
            pending.invalidated = true;
        }
    }

    pub(in crate::tui) fn refresh_project_state(&mut self) {
        self.invalidate_pending_project_refresh();
        let snapshot = load_project_refresh_snapshot(
            &self.base_dir,
            &self.state_dir,
            self.git_base_dir(),
            &self.explorer.root,
            &self.explorer.expanded,
            self.workflow_target_git_root.as_deref(),
        );
        self.apply_project_refresh_snapshot(snapshot);
    }

    pub(in crate::tui) fn start_project_refresh_worker_if_needed(
        &mut self,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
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
        });
        let base_dir = self.base_dir.clone();
        let state_dir = self.state_dir.clone();
        let git_base_dir = self.git_base_dir().to_path_buf();
        let explorer_root = self.explorer.root.clone();
        let explorer_expanded = self.explorer.expanded.clone();
        let workflow_target_git_root = self.workflow_target_git_root.clone();
        let tx = app_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                load_project_refresh_snapshot(
                    &base_dir,
                    &state_dir,
                    &git_base_dir,
                    &explorer_root,
                    &explorer_expanded,
                    workflow_target_git_root.as_deref(),
                )
            })
            .await
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::Project {
                request_id,
                result: Box::new(result),
            }));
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
        self.project_refresh_pending = None;
        if invalidated {
            if let Some(tx) = self.runtime_tx.clone() {
                self.start_project_refresh_worker_if_needed(&tx, Instant::now());
            }
            return;
        }
        match result {
            Ok(snapshot) => self.apply_project_refresh_snapshot(snapshot),
            Err(error) => {
                self.fail_git_status(error.clone());
                self.project_warning = Some(format!("Project refresh failed: {error}"));
            }
        }
    }

    fn apply_project_refresh_snapshot(&mut self, snapshot: ProjectRefreshSnapshot) {
        self.permission_previews.invalidate();
        let mut warnings = Vec::new();
        match snapshot.explorer_rows {
            Ok(rows) => self.explorer.replace_rows(rows),
            Err(error) => warnings.push(format!("Explorer refresh failed: {error}")),
        }
        match snapshot.git_status {
            Ok(status) => {
                if self.git_status.branch.is_some() && self.git_status.branch != status.branch {
                    self.reload_branch_tabs(self.runtime_tx.clone().as_ref());
                }
                self.publish_git_status(status);
            }
            Err(error) => {
                self.fail_git_status(error.clone());
                warnings.push(format!("Git status refresh failed: {error}"));
            }
        }
        match snapshot.git_history {
            Ok(history) => self.apply_git_history_refresh(history),
            Err(error) => {
                if !self.history_loaded {
                    self.git_history = GitHistorySnapshot::unavailable(error.clone());
                }
                warnings.push(format!("Git history refresh failed: {error}"));
            }
        }
        self.cached_claude_skills = snapshot.claude_skills;
        match snapshot.skill_names {
            Ok(names) => self.cached_skill_names = names,
            Err(error) => warnings.push(format!("Skill refresh failed: {error}")),
        }
        match snapshot.worktrees {
            Ok(snapshot) => {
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
        if let Some((config, trust, opencode_trust, ask_trusted)) = snapshot.forgra_config {
            let changed =
                self.forgra_config != config || self.opencode_trust_evaluation != opencode_trust;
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
                    self.settings.rendered_full_access = None;
                    self.layout.popover_hits.clear();
                    self.settings.popover = before
                        .get(selected)
                        .and_then(|choice| after.iter().position(|entry| entry == choice))
                        .map(|selected| SettingsPopover::Harness { selected });
                }
            }
            self.codex_trust_evaluation = trust;
            self.opencode_trust_evaluation = opencode_trust;
            self.opencode_ask_trusted = ask_trusted;
            if changed {
                self.invalidate_opencode_limits();
            }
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
    }

    pub(in crate::tui) fn persist_tui_state(&mut self) {
        self.persist_tui_state_snapshot(capture_tui_state(self));
    }

    pub(in crate::tui) fn persist_tui_state_if_changed(&mut self) {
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

fn load_project_refresh_snapshot(
    base_dir: &Utf8Path,
    state_dir: &Utf8Path,
    git_base_dir: &Utf8Path,
    explorer_root: &Utf8Path,
    explorer_expanded: &BTreeSet<Utf8PathBuf>,
    workflow_target_git_root: Option<&Utf8Path>,
) -> ProjectRefreshSnapshot {
    crate::tui::projections::record_projection_load();
    let forgra_config = crate::runtime_config::load_validated_forgra_config(state_dir)
        .ok()
        .map(|config| {
            let trust = evaluate_codex_trust(state_dir, &config).ok();
            let opencode_trust =
                crate::opencode_trust::evaluate_opencode_trust(state_dir, &config).ok();
            let ask_trusted = crate::opencode_trust::ask::workflow_trusted(state_dir, &config);
            (config, trust, opencode_trust, ask_trusted)
        });
    ProjectRefreshSnapshot {
        explorer_rows: load_explorer_rows(explorer_root, explorer_expanded)
            .map_err(|error| format!("{error:#}")),
        git_status: try_load_git_status(git_base_dir).map_err(|error| format!("{error:#}")),
        git_history: try_load_git_history(git_base_dir).map_err(|error| format!("{error:#}")),
        backlog_items: load_backlog_items(state_dir).map_err(|error| format!("{error:#}")),
        claude_skills: crate::skills::SkillRegistry::claude(base_dir)
            .map(|r| r.names().map(str::to_owned).collect())
            .unwrap_or_default(),
        skill_names: try_load_discovered_skill_names(base_dir)
            .map_err(|error| format!("{error:#}")),
        worktrees: crate::git::worktree_inventory(state_dir, true)
            .map(WorktreeSnapshot::from)
            .map_err(|error| format!("{error:#}")),
        forgra_config,
        workflow_target_settings: load_workflow_target_settings(
            state_dir,
            workflow_target_git_root,
        ),
    }
}
