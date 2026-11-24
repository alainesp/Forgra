use super::*;

pub(super) enum TuiMessage {
    DoctorFinished(DoctorReport),
    Task(TuiTaskMessage),
    QueueFinished {
        result: Result<QueueDrainReport, String>,
    },
    Session(TuiSessionMessage),
    InteractiveUsage {
        session_id: Uuid,
        usage: StepUsageMetrics,
        request_usage: Vec<RequestUsageRecord>,
    },
    InteractiveExited {
        tab_id: u64,
        result: Result<PtyExit, String>,
    },
    InteractivePtyReaderFinished {
        tab_id: u64,
        result: Result<(), String>,
    },
    ProcessExited {
        tab_id: u64,
        result: Result<PtyExit, String>,
    },
    ProcessPtyReaderFinished {
        tab_id: u64,
        result: Result<(), String>,
    },
    Refresh(TuiRefreshMessage),
    Projection(TuiProjectionMessage),
    Backlog(TuiBacklogMessage),
    GeneratedCommitMessage {
        result: Result<GeneratedGitCommitPrefill, String>,
    },
    #[allow(dead_code)]
    FileMentionCandidatesLoaded {
        request_id: u64,
        candidates: Vec<FileMentionCandidate>,
    },
    WorktreePruneFinished {
        result: Result<WorktreePruneReport, String>,
    },
    Onboarding(TuiOnboardingMessage),
}

pub(super) enum TuiProjectionMessage {
    TaskDashboard {
        generation: u64,
        result: std::result::Result<Box<TaskDashboardSnapshot>, String>,
    },
    Queue {
        generation: u64,
        result: std::result::Result<QueueProjectionSnapshot, String>,
    },
    ConnectorConfig {
        generation: u64,
        result: std::result::Result<ConnectorConfigProjection, String>,
    },
    RepositoryIndex {
        generation: u64,
        result: std::result::Result<RepositoryIndexProjection, String>,
    },
    RepositoryTabs {
        generation: u64,
        files: Vec<(u64, FileContent)>,
        diffs: Vec<(u64, GitDiffTab)>,
    },
}

pub(super) enum TuiTaskMessage {
    Event {
        task_key: TaskKey,
        event: TaskEvent,
    },
    Events {
        task_key: TaskKey,
        events: Vec<TaskEvent>,
    },
    Finished {
        task_key: TaskKey,
        result: Result<TaskOutcome, String>,
    },
}

pub(super) enum TuiSessionMessage {
    OutputReady(TuiSessionOutputTarget),
    CodexEvent {
        tab_id: u64,
        turn_generation: u64,
        event: CodexSessionEvent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TuiSessionOutputTarget {
    Interactive { tab_id: u64 },
    Process { tab_id: u64 },
    Codex { tab_id: u64 },
}

pub(super) enum TuiRefreshMessage {
    ModelCatalog(CatalogRefresh),
    HarnessLimits(u64, HarnessLimitsRefresh),
    AntigravityLimits(Result<crate::antigravity_limits::Snapshot, String>),
    BankedResetOutcome(String),
    Project {
        request_id: u64,
        result: Box<ProjectRefreshResult>,
    },
}

pub(super) enum TuiBacklogMessage {
    GitHubSync {
        result: Result<crate::connectors::ConnectorsSyncReport, String>,
    },
}

pub(super) enum TuiOnboardingMessage {
    DetectionFinished {
        request_id: u64,
        result: ProjectDetectionResult,
    },
    VerificationProgress {
        request_id: u64,
        progress: OnboardingVerificationProgress,
    },
    VerificationFinished {
        request_id: u64,
        outcome: OnboardingVerificationOutcome,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TuiMessageEffects {
    pub(super) redraw: bool,
    pub(super) deferred_redraw: bool,
    pub(super) check_work_queues: bool,
}

impl TuiMessageEffects {
    pub(super) fn redraw() -> Self {
        Self {
            redraw: true,
            deferred_redraw: false,
            check_work_queues: false,
        }
    }

    pub(super) fn deferred_redraw() -> Self {
        Self {
            redraw: false,
            deferred_redraw: true,
            check_work_queues: false,
        }
    }

    pub(super) fn redraw_and_check_work_queues() -> Self {
        Self {
            redraw: true,
            deferred_redraw: false,
            check_work_queues: true,
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.redraw |= other.redraw;
        self.deferred_redraw |= other.deferred_redraw;
        self.check_work_queues |= other.check_work_queues;
    }
}

impl TuiMessage {
    pub(super) fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::QueueFinished { result: Ok(report) } if report.busy.is_some() => {
                TuiMessageEffects::redraw()
            }
            Self::Task(message) => message.effects(),
            Self::Backlog(message) => message.effects(),
            Self::QueueFinished { .. } => TuiMessageEffects::redraw_and_check_work_queues(),
            Self::InteractiveUsage { .. }
            | Self::InteractiveExited { .. }
            | Self::InteractivePtyReaderFinished { .. }
            | Self::ProcessExited { .. }
            | Self::ProcessPtyReaderFinished { .. } => TuiMessageEffects::redraw(),
            Self::Session(message) => message.effects(),
            Self::Projection(TuiProjectionMessage::Queue { .. }) => {
                TuiMessageEffects::redraw_and_check_work_queues()
            }
            Self::DoctorFinished(_)
            | Self::Refresh(_)
            | Self::Projection(_)
            | Self::GeneratedCommitMessage { .. }
            | Self::FileMentionCandidatesLoaded { .. }
            | Self::WorktreePruneFinished { .. }
            | Self::Onboarding(_) => TuiMessageEffects::redraw(),
        }
    }
}

impl TuiTaskMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::Finished { .. } => TuiMessageEffects::redraw_and_check_work_queues(),
            Self::Event { event, .. } => task_event_message_effects(event),
            Self::Events { events, .. } => {
                events
                    .iter()
                    .fold(TuiMessageEffects::default(), |mut effects, event| {
                        effects.merge(task_event_message_effects(event));
                        effects
                    })
            }
        }
    }
}

impl TuiSessionMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::OutputReady(_) | Self::CodexEvent { .. } => TuiMessageEffects::redraw(),
        }
    }
}

impl TuiBacklogMessage {
    fn effects(&self) -> TuiMessageEffects {
        match self {
            Self::GitHubSync { .. } => TuiMessageEffects::redraw_and_check_work_queues(),
        }
    }
}

fn task_event_message_effects(event: &TaskEvent) -> TuiMessageEffects {
    match event {
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout { .. }
            | crate::harness_adapters::HarnessStreamEvent::Stderr { .. }
            | crate::harness_adapters::HarnessStreamEvent::SemanticTranscript { .. }
            | crate::harness_adapters::HarnessStreamEvent::Usage { .. },
        ) => TuiMessageEffects::deferred_redraw(),
        TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::UserQuestion {
            ..
        })
        | TaskEvent::Started { .. }
        | TaskEvent::StepStarted { .. } => TuiMessageEffects::redraw(),
    }
}

pub(super) fn quiet_audit_codebase_group_child(metadata: &TaskMetadata) -> bool {
    matches!(
        metadata
            .input
            .as_ref()
            .and_then(|input| input.input.as_ref())
            .and_then(|input| input.get("audit_codebase"))
            .and_then(|audit| audit.get("kind"))
            .and_then(serde_json::Value::as_str),
        Some("inventory" | "prompt_refinement" | "audit")
    )
}

#[derive(Debug, Clone, Copy)]
enum PtyTabTarget {
    Interactive,
    Process,
}

impl TuiApp {
    #[cfg(test)]
    pub(super) fn handle_tui_message(&mut self, message: TuiMessage) {
        self.handle_tui_message_inner(message, None);
    }

    pub(super) fn handle_tui_message_with_sender(
        &mut self,
        message: TuiMessage,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        self.handle_tui_message_inner(message, Some(app_tx));
    }

    fn handle_tui_message_inner(
        &mut self,
        message: TuiMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiMessage::DoctorFinished(report) => {
                self.doctor_report = Some(report);
                self.doctor_pending = false;
                self.sync_onboarding_harnesses_from_doctor();
            }
            TuiMessage::Task(message) => self.handle_task_message(message, app_tx),
            TuiMessage::QueueFinished { result } => {
                self.queue_worker_active = false;
                match result {
                    Ok(report) => {
                        if let Some(app_tx) = app_tx {
                            self.invalidate_queue_projection(Some(app_tx));
                        } else {
                            self.refresh_queue();
                        }
                        let reworked_count =
                            self.enqueue_queue_reworked_tasks(&report.reworked_task_ids);
                        if let Some(busy) = report.busy {
                            self.status_message = Some(busy.status_text());
                        } else if let Some(blocked) = report.blocked {
                            self.queue_warning =
                                Some(queue_blocker_warning(&blocked, self.icon_mode));
                            self.status_message = Some("queue blocked".to_owned());
                        } else if reworked_count > 0 {
                            self.status_message =
                                Some(format!("queue reworked {reworked_count} task(s)"));
                        } else {
                            self.status_message = Some("queue drained".to_owned());
                        }
                    }
                    Err(error) => {
                        self.error_message = Some(error);
                        if let Some(app_tx) = app_tx {
                            self.invalidate_queue_projection(Some(app_tx));
                        } else {
                            self.refresh_queue();
                        }
                    }
                }
                self.refresh_tasks();
                self.refresh_project_state();
                self.refresh_workflows();
            }
            TuiMessage::Session(message) => self.handle_session_message(message, app_tx),
            TuiMessage::InteractiveUsage {
                session_id,
                usage,
                request_usage,
            } => {
                let _ = self.mark_interactive_session_turn_usage(
                    session_id,
                    Some(1),
                    usage,
                    request_usage,
                );
            }
            TuiMessage::InteractiveExited { tab_id, result } => {
                self.handle_interactive_session_exited(tab_id, result);
            }
            TuiMessage::InteractivePtyReaderFinished { tab_id, result } => {
                self.handle_interactive_pty_reader_finished(tab_id, result);
            }
            TuiMessage::ProcessExited { tab_id, result } => {
                self.handle_process_session_exited(tab_id, result);
            }
            TuiMessage::ProcessPtyReaderFinished { tab_id, result } => {
                self.handle_process_pty_reader_finished(tab_id, result);
            }
            TuiMessage::Refresh(message) => self.handle_refresh_message(message),
            TuiMessage::Projection(message) => {
                self.handle_projection_message(message, app_tx);
            }
            TuiMessage::Backlog(message) => self.handle_backlog_message(message),
            TuiMessage::GeneratedCommitMessage { result } => {
                self.generated_commit_message_pending = false;
                match result {
                    Ok(prefill) => self.apply_generated_commit_prefill(prefill),
                    Err(error) => {
                        self.status_message = None;
                        self.error_message = Some(error);
                    }
                }
            }
            TuiMessage::FileMentionCandidatesLoaded {
                request_id,
                candidates,
            } => {
                self.handle_file_mention_candidates_loaded(request_id, candidates);
            }
            TuiMessage::WorktreePruneFinished { result } => {
                self.handle_worktree_prune_finished(result);
            }
            TuiMessage::Onboarding(message) => self.handle_onboarding_message(message),
        }
    }

    fn handle_task_message(
        &mut self,
        message: TuiTaskMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        self.dashboard_frame_cache.clear();
        match message {
            TuiTaskMessage::Event { task_key, event } => {
                self.handle_task_event(task_key, event);
            }
            TuiTaskMessage::Events { task_key, events } => {
                for event in events {
                    self.handle_task_event(task_key, event);
                }
            }
            TuiTaskMessage::Finished {
                task_key,
                result: Ok(outcome),
            } => {
                if outcome.status == TaskStatus::WaitingForUser {
                    if let Some(active) = self.active_tasks.get_mut(&task_key) {
                        active.worker_exited = true;
                        active.task_id = Some(outcome.task_id);
                        active.task_dir = Some(outcome.task_dir.clone());
                        active.last_activity_at = Some(OffsetDateTime::now_utc());
                        active.terminal.clear_resize_sender();
                        active.live_answer_sender = None;
                    }
                    self.status_message =
                        Some(format!("task {} waiting for user", outcome.task_id));
                    self.refresh_tasks();
                    self.refresh_project_state();
                    self.selected_task_card = Some(TaskCardSelection::Active(task_key));
                    return;
                }
                let suppress_step_failure_dialog = self
                    .active_tasks
                    .get(&task_key)
                    .is_some_and(|active| active.suppress_step_failure_dialog_on_finish);
                self.replace_active_task_tab(task_key, outcome.task_id);
                self.active_tasks.remove(&task_key);
                self.status_message =
                    Some(format!("task {} {:?}", outcome.task_id, outcome.status));
                self.refresh_tasks();
                let handled_feature_suggestions = match self
                    .handle_feature_suggestions_terminal_run(outcome.task_id, outcome.status)
                {
                    Ok(handled) => handled,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        true
                    }
                };
                let handled_audit_codebase = match self.handle_audit_codebase_modules_terminal_run(
                    outcome.task_id,
                    outcome.status,
                    app_tx,
                ) {
                    Ok(handled) => handled,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        true
                    }
                };
                let handled_audit_codebase_summary = match self
                    .handle_audit_codebase_summary_terminal_run(
                        outcome.task_id,
                        outcome.status,
                        app_tx,
                    ) {
                    Ok(handled) => handled,
                    Err(error) => {
                        self.error_message = Some(format!("{error:#}"));
                        true
                    }
                };
                let quiet_audit_codebase_child = self
                    .recent_task(outcome.task_id)
                    .is_some_and(|run| quiet_audit_codebase_group_child(&run.metadata));
                if outcome.status == TaskStatus::Completed
                    && !handled_feature_suggestions
                    && !handled_audit_codebase
                    && !handled_audit_codebase_summary
                    && !quiet_audit_codebase_child
                {
                    self.enqueue_completion_result_dialog_for_task(outcome.task_id);
                }
                if outcome.status == TaskStatus::Failed
                    && !suppress_step_failure_dialog
                    && !handled_feature_suggestions
                    && !handled_audit_codebase
                    && !handled_audit_codebase_summary
                    && !quiet_audit_codebase_child
                {
                    self.enqueue_step_failure_dialog_for_task(outcome.task_id);
                }
                self.refresh_project_state();
                self.harness_limits_refresh_due = true;
                if let Err(error) =
                    self.handle_for_each_terminal_run(outcome.task_id, outcome.status)
                {
                    self.error_message = Some(format!("{error:#}"));
                }
                if outcome.status != TaskStatus::Blocked
                    || self.selected_task_card == Some(TaskCardSelection::Active(task_key))
                {
                    self.selected_task_card = Some(TaskCardSelection::Recent(outcome.task_id));
                }
            }
            TuiTaskMessage::Finished {
                task_key,
                result: Err(error),
            } => {
                let (failed_task_id, suppress_step_failure_dialog) = self
                    .active_tasks
                    .get(&task_key)
                    .map(|active| {
                        (
                            active.task_id,
                            active.suppress_step_failure_dialog_on_finish,
                        )
                    })
                    .unwrap_or((None, false));
                if let Some(task_id) = failed_task_id {
                    self.replace_active_task_tab(task_key, task_id);
                    self.run_action_errors.insert(task_id, error.clone());
                    self.selected_task_card = Some(TaskCardSelection::Recent(task_id));
                }
                if let Some(active) = self.active_tasks.get_mut(&task_key) {
                    active.error = Some(error.clone());
                }
                self.active_tasks.remove(&task_key);
                self.error_message = Some(error);
                self.refresh_tasks();
                if let Some(task_id) = failed_task_id {
                    let handled_feature_suggestions =
                        self.pending_feature_suggestions.remove(&task_id);
                    let handled_audit_codebase =
                        self.pending_audit_codebase_extractors.remove(&task_id);
                    let quiet_audit_codebase_child = self
                        .recent_task(task_id)
                        .is_some_and(|run| quiet_audit_codebase_group_child(&run.metadata));
                    if !suppress_step_failure_dialog
                        && !handled_feature_suggestions
                        && handled_audit_codebase.is_none()
                        && !quiet_audit_codebase_child
                    {
                        self.enqueue_step_failure_dialog_for_task(task_id);
                    }
                    self.pending_for_each_extractors.remove(&task_id);
                }
                self.refresh_project_state();
                self.harness_limits_refresh_due = true;
            }
        }
    }

    fn handle_session_message(
        &mut self,
        message: TuiSessionMessage,
        app_tx: Option<&mpsc::UnboundedSender<TuiMessage>>,
    ) {
        match message {
            TuiSessionMessage::OutputReady(target) => match target {
                TuiSessionOutputTarget::Interactive { tab_id } => {
                    self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Interactive);
                }
                TuiSessionOutputTarget::Process { tab_id } => {
                    self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Process);
                }
                TuiSessionOutputTarget::Codex { tab_id } => {
                    self.drain_codex_session_output_buffer(tab_id);
                }
            },
            TuiSessionMessage::CodexEvent {
                tab_id,
                turn_generation,
                event,
            } => {
                self.handle_codex_session_event_with_sender(tab_id, turn_generation, event, app_tx);
            }
        }
    }

    fn handle_interactive_session_exited(&mut self, tab_id: u64, result: Result<PtyExit, String>) {
        self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Interactive);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(exit) if exit.success => {
                self.handle_interactive_success_exit(index, exit);
            }
            Ok(exit) => {
                self.handle_interactive_unsuccessful_exit(index, exit);
            }
            Err(error) => {
                self.handle_interactive_wait_error(index, error);
            }
        }
    }

    fn handle_interactive_pty_reader_finished(&mut self, tab_id: u64, result: Result<(), String>) {
        self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Interactive);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(()) => self.handle_interactive_reader_finished_ok(index),
            Err(error) => self.handle_interactive_reader_error(index, error),
        }
    }

    fn handle_interactive_success_exit(&mut self, index: usize, exit: PtyExit) {
        let finalize_now = match &mut self.tabs[index].kind {
            MainTabKind::Interactive(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                let finalize_now = if tab.drain_state.reader_finished {
                    true
                } else {
                    tab.drain_state.pending_success = Some(exit);
                    false
                };
                clear_interactive_process_handles(tab);
                finalize_now
            }
            _ => return,
        };
        if finalize_now {
            self.finalize_interactive_success_exit(index);
        }
    }

    fn handle_interactive_unsuccessful_exit(&mut self, index: usize, exit: PtyExit) {
        let session_id = match &mut self.tabs[index].kind {
            MainTabKind::Interactive(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.session_id
            }
            _ => return,
        };
        let label = exit_status_label(&exit);
        self.set_pty_tab_status(index, PtyTabTarget::Interactive, PtyStatus::Exited(exit));
        self.mark_interactive_session_failed(session_id);
        self.error_message = Some(format!("interactive session exited {label}"));
    }

    fn handle_interactive_wait_error(&mut self, index: usize, error: String) {
        let session_id = match &mut self.tabs[index].kind {
            MainTabKind::Interactive(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.session_id
            }
            _ => return,
        };
        self.set_pty_tab_status(
            index,
            PtyTabTarget::Interactive,
            PtyStatus::Failed(error.clone()),
        );
        self.mark_interactive_session_failed(session_id);
        self.error_message = Some(error);
    }

    fn handle_interactive_reader_finished_ok(&mut self, index: usize) {
        let pending_success = match &mut self.tabs[index].kind {
            MainTabKind::Interactive(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                if tab.status.is_running() {
                    tab.drain_state.pending_success.take()
                } else {
                    tab.drain_state.pending_success = None;
                    None
                }
            }
            _ => return,
        };
        if pending_success.is_some() {
            self.finalize_interactive_success_exit(index);
        }
    }

    fn handle_interactive_reader_error(&mut self, index: usize, error: String) {
        let session_id = match &mut self.tabs[index].kind {
            MainTabKind::Interactive(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                tab.drain_state.pending_success = None;
                if tab.status.is_running() {
                    Some(tab.session_id)
                } else {
                    None
                }
            }
            _ => return,
        };
        if let Some(session_id) = session_id {
            self.set_pty_tab_status(
                index,
                PtyTabTarget::Interactive,
                PtyStatus::Failed(error.clone()),
            );
            self.mark_interactive_session_failed(session_id);
            self.error_message = Some(error);
        }
    }

    fn finalize_interactive_success_exit(&mut self, index: usize) {
        let (session_id, harness) = match &self.tabs[index].kind {
            MainTabKind::Interactive(tab) => (tab.session_id, tab.harness.label().to_owned()),
            _ => return,
        };
        self.mark_interactive_session_completed(session_id);
        self.remove_tab_by_index(index);
        self.status_message = Some(format!("{harness} session exited successfully"));
    }

    fn handle_process_session_exited(&mut self, tab_id: u64, result: Result<PtyExit, String>) {
        self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Process);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(exit) if exit.success => {
                self.handle_process_success_exit(index, exit);
            }
            Ok(exit) => {
                self.handle_process_unsuccessful_exit(index, exit);
            }
            Err(error) => {
                self.handle_process_wait_error(index, error);
            }
        }
    }

    fn handle_process_pty_reader_finished(&mut self, tab_id: u64, result: Result<(), String>) {
        self.drain_pty_output_buffer_for_tab(tab_id, PtyTabTarget::Process);
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        match result {
            Ok(()) => self.handle_process_reader_finished_ok(index),
            Err(error) => self.handle_process_reader_error(index, error),
        }
    }

    fn handle_process_success_exit(&mut self, index: usize, exit: PtyExit) {
        let finalize_now = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                let finalize_now = if tab.drain_state.reader_finished {
                    true
                } else {
                    tab.drain_state.pending_success = Some(exit);
                    false
                };
                clear_process_handles(tab);
                finalize_now
            }
            _ => return,
        };
        if finalize_now {
            self.finalize_process_success_exit(index);
        }
    }

    fn handle_process_unsuccessful_exit(&mut self, index: usize, exit: PtyExit) {
        let refresh_git = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.refresh_git_on_exit
            }
            _ => return,
        };
        let label = exit_status_label(&exit);
        self.set_pty_tab_status(index, PtyTabTarget::Process, PtyStatus::Exited(exit));
        self.error_message = Some(format!("terminal exited {label}"));
        if refresh_git {
            self.refresh_project_state();
        }
    }

    fn handle_process_wait_error(&mut self, index: usize, error: String) {
        let refresh_git = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() || !tab.status.is_running() {
                    return;
                }
                tab.drain_state.pending_success = None;
                tab.refresh_git_on_exit
            }
            _ => return,
        };
        self.set_pty_tab_status(
            index,
            PtyTabTarget::Process,
            PtyStatus::Failed(error.clone()),
        );
        self.error_message = Some(error);
        if refresh_git {
            self.refresh_project_state();
        }
    }

    fn handle_process_reader_finished_ok(&mut self, index: usize) {
        let pending_success = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                if tab.status.is_running() {
                    tab.drain_state.pending_success.take()
                } else {
                    tab.drain_state.pending_success = None;
                    None
                }
            }
            _ => return,
        };
        if pending_success.is_some() {
            self.finalize_process_success_exit(index);
        }
    }

    fn handle_process_reader_error(&mut self, index: usize, error: String) {
        let should_fail = match &mut self.tabs[index].kind {
            MainTabKind::Process(tab) => {
                if tab.status.is_killed() {
                    return;
                }
                tab.drain_state.reader_finished = true;
                tab.drain_state.pending_success = None;
                tab.status.is_running()
            }
            _ => return,
        };
        if should_fail {
            self.set_pty_tab_status(
                index,
                PtyTabTarget::Process,
                PtyStatus::Failed(error.clone()),
            );
            self.error_message = Some(error);
        }
    }

    fn finalize_process_success_exit(&mut self, index: usize) {
        let (title, refresh_git) = match &self.tabs[index].kind {
            MainTabKind::Process(tab) => (tab.title.clone(), tab.refresh_git_on_exit),
            _ => return,
        };
        self.remove_tab_by_index(index);
        self.status_message = Some(format!("{title} exited successfully"));
        if refresh_git {
            self.refresh_project_state();
        }
    }

    fn handle_refresh_message(&mut self, message: TuiRefreshMessage) {
        match message {
            TuiRefreshMessage::ModelCatalog(refresh) => {
                self.model_catalog = refresh.catalog;
                self.model_catalog_pending = false;
                self.model_catalog_warning = if refresh.warnings.is_empty() {
                    None
                } else {
                    Some(refresh.warnings.join("; "))
                };
                if self.model_catalog_warning.is_none() {
                    self.status_message = Some("model catalog refreshed".to_owned());
                }
            }
            TuiRefreshMessage::AntigravityLimits(result) => self
                .agy_limits
                .finish(result, OffsetDateTime::now_utc().unix_timestamp()),
            TuiRefreshMessage::BankedResetOutcome(message) => {
                self.banked_reset_message = Some(message)
            }
            TuiRefreshMessage::HarnessLimits(generation, refresh) => {
                if generation != self.harness_limits_generation {
                    return;
                }
                self.harness_limits_pending = false;
                let Some(entries) = refresh.entries else {
                    return;
                };
                self.harness_limits = entries;
                self.harness_limits_last_refresh = Some(Instant::now());
                self.harness_limits_warning = refresh.warning;
                match persist_fresh_usage_limit_estimates(
                    &self.state_dir,
                    &self.recent_tasks,
                    &self.interactive_sessions,
                    &self.harness_limits,
                    OffsetDateTime::now_utc(),
                ) {
                    Ok(Some(snapshot)) => {
                        self.usage_limit_estimate_snapshot = Some(snapshot);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let message = format!("Usage-limit estimate cache save failed: {error:#}");
                        if let Some(warning) = &mut self.harness_limits_warning {
                            warning.push_str(&format!("; {message}"));
                        } else {
                            self.harness_limits_warning = Some(message);
                        }
                    }
                }
            }
            TuiRefreshMessage::Project { request_id, result } => {
                self.handle_project_refresh_finished(request_id, *result);
            }
        }
    }

    fn handle_backlog_message(&mut self, message: TuiBacklogMessage) {
        match message {
            TuiBacklogMessage::GitHubSync { result } => {
                self.github_sync_pending = false;
                match result {
                    Ok(report) => {
                        self.enqueue_connector_auto_started_tasks(&report.auto_started_tasks());
                        let totals = report.totals();
                        self.github_sync_warning = if report.warnings.is_empty() {
                            None
                        } else {
                            Some(report.warnings.join("; "))
                        };
                        self.status_message = Some(format!(
                            "tracker sync: {} imported, {} updated, {} auto-started, {} failed",
                            totals.imported, totals.updated, totals.auto_started, totals.failed
                        ));
                        self.refresh_backlog();
                        self.refresh_tasks();
                    }
                    Err(error) => {
                        self.github_sync_warning = Some(error.clone());
                        self.error_message = Some(format!("tracker sync failed: {error}"));
                    }
                }
            }
        }
    }

    fn handle_onboarding_message(&mut self, message: TuiOnboardingMessage) {
        match message {
            TuiOnboardingMessage::DetectionFinished { request_id, result } => {
                self.handle_onboarding_detection_finished(request_id, result);
            }
            TuiOnboardingMessage::VerificationProgress {
                request_id,
                progress,
            } => {
                self.handle_onboarding_verification_progress(request_id, progress);
            }
            TuiOnboardingMessage::VerificationFinished {
                request_id,
                outcome,
            } => {
                self.handle_onboarding_verification_finished(request_id, outcome);
            }
        }
    }

    fn drain_pty_output_buffer_for_tab(&mut self, tab_id: u64, target: PtyTabTarget) {
        let drain_result =
            self.tab_mut_by_id(tab_id)
                .and_then(|tab| match (&mut tab.kind, target) {
                    (MainTabKind::Interactive(term), PtyTabTarget::Interactive) => {
                        Some(drain_pty_output_buffer(
                            &term.output_buffer,
                            &mut term.parser,
                            term.writer.as_ref(),
                            term.scrollback,
                        ))
                    }
                    (MainTabKind::Process(term), PtyTabTarget::Process) => {
                        Some(drain_pty_output_buffer(
                            &term.output_buffer,
                            &mut term.parser,
                            term.writer.as_ref(),
                            term.scrollback,
                        ))
                    }
                    _ => None,
                });
        if let Some(Err(error)) = drain_result {
            self.error_message = Some(error);
        }
    }

    fn enqueue_queue_reworked_tasks(&mut self, task_ids: &[Uuid]) -> usize {
        if !self.ensure_workspace_owner("enqueue reworked queue tasks") {
            return 0;
        }
        let mut queued = 0;
        for task_id in task_ids {
            match self.enqueue_queue_reworked_run(*task_id) {
                Ok(true) => queued += 1,
                Ok(false) => {}
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
        }
        queued
    }

    fn enqueue_queue_reworked_run(&mut self, task_id: Uuid) -> Result<bool> {
        if self
            .active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
        {
            return Ok(false);
        }
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let metadata = store.read_metadata()?;
        if metadata.status != TaskStatus::Queued {
            bail!("reworked task {task_id} is not queued");
        }
        let workflow_id = metadata.workflow_id.clone();
        let prompt = metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.clone());
        let outcome = TaskOutcome::from_store(&store, &metadata);
        let manifest = if tui_launch_manifest_path(store.root()).is_file() {
            read_tui_launch_manifest(store.root())?
        } else {
            TuiLaunchManifest::resume_workflow(self.workflow_options_for_metadata(&metadata))
        };
        self.enqueue_prepared_task_pending(
            outcome,
            workflow_id,
            prompt,
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(true)
    }

    pub(in crate::tui) fn enqueue_connector_auto_started_tasks(
        &mut self,
        tasks: &[crate::connectors::ConnectorAutoStartedTask],
    ) -> usize {
        if !self.ensure_workspace_owner("enqueue auto-started tasks") {
            return 0;
        }
        let mut queued = 0;
        for task in tasks {
            match self.enqueue_auto_started_run(task.task_id, "tracker") {
                Ok(true) => queued += 1,
                Ok(false) => {}
                Err(error) => {
                    self.error_message = Some(format!("{error:#}"));
                }
            }
        }
        if queued > 0 {
            self.refresh_tasks();
        }
        queued
    }

    fn enqueue_auto_started_run(&mut self, task_id: Uuid, label: &str) -> Result<bool> {
        if self
            .active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
        {
            return Ok(false);
        }
        let store = ArtifactStore::find_from(&self.state_dir, task_id)?;
        let metadata = store.read_metadata()?;
        if !matches!(
            metadata.status,
            TaskStatus::Queued | TaskStatus::WaitingForDependencies
        ) {
            return Ok(false);
        }
        let workflow_id = metadata.workflow_id.clone();
        let input = metadata
            .input
            .clone()
            .ok_or_else(|| anyhow!("{label} auto-started task {task_id} has no input"))?;
        let prompt = input.user_prompt.clone();
        let mut options = self
            .workflow_options_for_metadata(&metadata)
            .with_depends_on(metadata.depends_on.clone())
            .with_labels(metadata.labels.clone())
            .with_serial(metadata.serial);
        if let Some(source) = metadata.tracker_source() {
            options = options.with_tracker_source(source);
        }
        if let Some(source) = metadata.github_source.clone() {
            options = options.with_github_source(source);
        }
        if let Some(source) = metadata.automation_source.clone() {
            options = options.with_automation_source(source);
        }
        let outcome = TaskOutcome::from_store(&store, &metadata);
        let manifest =
            TuiLaunchManifest::start_workflow(workflow_id.clone(), input, metadata.jobs, options);
        self.enqueue_prepared_task_pending(
            outcome,
            workflow_id,
            Some(prompt),
            None,
            false,
            true,
            &manifest,
        )?;
        Ok(true)
    }

    pub(super) fn replace_active_task_tab(&mut self, task_key: TaskKey, task_id: Uuid) {
        let Some(tab_id) = self
            .active_tasks
            .get(&task_key)
            .and_then(|active| active.tab_id)
        else {
            return;
        };
        if let Some(tab) = self.tab_mut_by_id(tab_id) {
            let replacement = match &tab.kind {
                MainTabKind::ActiveTask(active) => {
                    let mut run = TaskTab::output(task_id);
                    run.output = active.output.clone();
                    run
                }
                _ => TaskTab::output(task_id),
            };
            tab.kind = MainTabKind::Task(replacement);
        }
    }

    fn set_pty_tab_status(&mut self, index: usize, target: PtyTabTarget, status: PtyStatus) {
        let terminal = !status.is_running();
        match (self.tabs.get_mut(index).map(|tab| &mut tab.kind), target) {
            (Some(MainTabKind::Interactive(tab)), PtyTabTarget::Interactive) => {
                if terminal {
                    tab.drain_state.pending_success = None;
                }
                tab.status = status;
                clear_interactive_process_handles(tab);
            }
            (Some(MainTabKind::Process(tab)), PtyTabTarget::Process) => {
                if terminal {
                    tab.drain_state.pending_success = None;
                }
                tab.status = status;
                clear_process_handles(tab);
            }
            _ => {}
        }
        self.sync_context_from_active_tab();
    }
}
