use super::*;

#[cfg(any(windows, test))]
mod redraw_recovery;

const TERMINAL_WAIT_SAFETY_CEILING: Duration = Duration::from_secs(60);
pub(in crate::tui) const COMPOSER_PASTE_ENTER_GUARD: Duration = Duration::from_millis(150);
const RUNNING_ANIMATION_REDRAW_INTERVAL: Duration = Duration::from_millis(250);
const STREAM_REDRAW_INTERVAL: Duration = Duration::from_millis(50);
const SESSION_BURST_REDRAW_INTERVAL: Duration = Duration::from_millis(16);
const MAX_APP_MESSAGES_PER_LOOP: usize = 64;
#[cfg(any(unix, test))]
const SIGNAL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

impl TuiApp {
    pub(super) fn next_animation_redraw_at(&self, now: Instant) -> Option<Instant> {
        let mut deadline = self.next_limit_reset(now);
        if let Some(end) = self.notifications.deadline() {
            merge_deadline(&mut deadline, end);
        }
        if self.loading_diffs()
            || self.layouts_loading()
            || self.dashboard_composer_busy()
            || self.explanations.values().any(explain::Panel::loading)
            || !self.ui_preview_jobs.is_empty()
            || self
                .plan_visuals
                .values()
                .any(plan_visual::PlanVisualState::is_loading)
            || self.has_running_dashboard_animation()
            || self.has_backlog_sync_animation()
            || (self.dashboard_empty_wordmark_animating && self.dashboard_pane_visible())
        {
            merge_deadline(
                &mut deadline,
                now.checked_add(RUNNING_ANIMATION_REDRAW_INTERVAL)
                    .unwrap_or(now),
            );
        }
        if self.has_working_agent_session_animation() {
            merge_deadline(
                &mut deadline,
                now.checked_add(RUNNING_ANIMATION_REDRAW_INTERVAL)
                    .unwrap_or(now),
            );
        }
        if self.has_visible_running_command_animation() {
            merge_deadline(
                &mut deadline,
                now.checked_add(RUNNING_ANIMATION_REDRAW_INTERVAL)
                    .unwrap_or(now),
            );
        }
        if self.has_pending_onboarding_animation() {
            merge_deadline(
                &mut deadline,
                now.checked_add(RUNNING_ANIMATION_REDRAW_INTERVAL)
                    .unwrap_or(now),
            );
        }
        if self.composer_caret_animation_visible() {
            merge_deadline(
                &mut deadline,
                next_interval_after(
                    self.composer.caret_epoch,
                    COMPOSER_CARET_BLINK_INTERVAL,
                    now,
                ),
            );
        }
        if self.modal_dialog_notice().is_some() {
            merge_deadline(
                &mut deadline,
                next_interval_after(
                    self.composer.caret_epoch,
                    COMPOSER_CARET_BLINK_INTERVAL,
                    now,
                ),
            );
        }
        if let Some(caret_epoch) = self.dialog_caret_animation_epoch() {
            merge_deadline(
                &mut deadline,
                next_interval_after(caret_epoch, COMPOSER_CARET_BLINK_INTERVAL, now),
            );
        }
        deadline
    }

    fn has_backlog_sync_animation(&self) -> bool {
        self.github_sync_pending
            && self.side_panel_visible
            && self.active_side_panel == SidePanel::Backlog
    }

    fn has_running_dashboard_animation(&self) -> bool {
        self.dashboard_pane_visible()
            && (self.queue_worker_active
                || !self.active_tasks.is_empty()
                || self
                    .recent_tasks
                    .iter()
                    .any(|run| run.metadata.status == TaskStatus::Running)
                || self.has_running_task_delivery_queue_animation())
    }

    fn dashboard_pane_visible(&self) -> bool {
        self.pane_tree.active_tab_ids().into_iter().any(|tab_id| {
            self.tab_by_id(tab_id)
                .is_some_and(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        })
    }

    fn has_running_task_delivery_queue_animation(&self) -> bool {
        self.queue_items.iter().any(|item| {
            item.status == QueueItemStatus::Running
                && matches!(item.kind, QueueItemKind::TaskDelivery { .. })
        })
    }

    pub(super) fn has_working_agent_session_animation(&self) -> bool {
        let restrict_to_visible =
            !self.layout.tab_hits.is_empty() && !self.dashboard_visible_in_any_pane();
        let active_tabs = restrict_to_visible.then(|| self.pane_tree.active_tab_ids());
        self.tabs.iter().any(|tab| {
            if restrict_to_visible
                && !self.layout.tab_hits.iter().any(|hit| hit.id == tab.id)
                && !active_tabs
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&tab.id))
            {
                return false;
            }
            match &tab.kind {
                MainTabKind::CodexSession(session) => {
                    codex_session_agent_state(session) == AgentSessionState::Working
                }
                _ => false,
            }
        })
    }

    pub(super) fn has_visible_running_command_animation(&self) -> bool {
        self.pane_tree.active_tab_ids().into_iter().any(|tab_id| {
            let cached_artifact_or_replay = self
                .task_artifact_preview_cache
                .get(&tab_id)
                .is_some_and(|cache| cache.has_running_commands)
                || self
                    .task_transcript_replay_cache
                    .get(&tab_id)
                    .is_some_and(|cache| cache.has_running_commands);
            self.tab_by_id(tab_id).is_some_and(|tab| match &tab.kind {
                MainTabKind::Task(_) => cached_artifact_or_replay,
                MainTabKind::ActiveTask(run) => {
                    cached_artifact_or_replay
                        || run.task_key.is_some_and(|task_key| {
                            self.active_tasks
                                .get(&task_key)
                                .and_then(|active| active.semantic_transcript.render_cache())
                                .is_some_and(|cache| cache.has_running_commands)
                        })
                }
                MainTabKind::CodexSession(session) => session
                    .render_cache
                    .as_ref()
                    .is_some_and(|cache| cache.has_running_commands),
                _ => false,
            })
        })
    }

    fn has_pending_onboarding_animation(&self) -> bool {
        self.onboarding
            .as_ref()
            .is_some_and(OnboardingWizard::animation_visible)
    }

    fn composer_caret_animation_visible(&self) -> bool {
        self.terminal_focused
            && !self.dashboard_composer_busy()
            && self.focus_pane == FocusPane::Composer
            && self.composer.focus == ComposerFocus::Prompt
            && self.composer.popover.is_none()
    }

    fn dialog_caret_animation_epoch(&self) -> Option<Instant> {
        self.plan_approval_feedback
            .as_ref()
            .map(|feedback| feedback.edit.caret_epoch)
            .or_else(|| {
                self.task_label_editor
                    .as_ref()
                    .map(|editor| editor.edit.caret_epoch)
            })
            .or_else(|| {
                self.user_question_state
                    .as_ref()
                    .filter(|state| state.editing_notes)
                    .map(|state| state.notes.caret_epoch)
            })
            .or_else(|| self.steering_caret())
    }

    fn pending_quit_deadline(&self) -> Option<Instant> {
        self.pending_quit
            .filter(|_| !self.active_tasks.is_empty() || !self.opencode_quit_receipts.is_empty())
            .map(|pending| pending.deadline)
    }

    pub(super) fn pending_quit_should_exit(&self, now: Instant) -> bool {
        self.pending_quit.is_some_and(|pending| {
            (self.active_tasks.is_empty() && self.opencode_quit_receipts.is_empty())
                || now >= pending.deadline
        })
    }

    pub(super) fn poll_opencode_quit_receipts(&mut self) {
        let mut pending = Vec::new();
        for mut receiver in self.opencode_quit_receipts.drain(..) {
            use tokio::sync::oneshot::error::TryRecvError;
            match receiver.try_recv() {
                Ok(()) | Err(TryRecvError::Closed) => {}
                Err(TryRecvError::Empty) => pending.push(receiver),
            }
        }
        self.opencode_quit_receipts = pending;
    }

    #[cfg(any(unix, test))]
    pub(super) fn begin_signal_shutdown(&mut self, now: Instant, force_if_pending: bool) -> bool {
        self.pending_plan_choice = None;
        if let Some(pending) = &mut self.pending_quit {
            if force_if_pending
                || (self.active_tasks.is_empty() && self.opencode_quit_receipts.is_empty())
            {
                return true;
            }
            pending.deadline = pending.deadline.min(now + SIGNAL_SHUTDOWN_TIMEOUT);
            return false;
        }
        // A signal interrupts workers without withdrawing queued resumes or
        // treating an unanswered approval as a deliberate stop.
        for active in self.active_tasks.values_mut() {
            active.cancel();
        }
        let receipts = self.shutdown_all_opencode_hosts();
        self.opencode_quit_receipts.extend(receipts);
        self.kill_all_codex_session_tabs();
        self.kill_all_process_tabs();
        self.flush_pending_tui_state();
        self.persist_tui_state_if_changed();
        if self.active_tasks.is_empty() && self.opencode_quit_receipts.is_empty() {
            return true;
        }
        self.pending_quit = Some(PendingQuit {
            deadline: now + SIGNAL_SHUTDOWN_TIMEOUT,
        });
        false
    }
}

#[derive(Debug, Default)]
pub(in crate::tui) struct ComposerPlainEnterPasteGuard {
    pending_enter: Option<PendingPlainEnter>,
    last_text_at: Option<Instant>,
    burst: bool,
    first_key: bool,
}

#[derive(Debug, Clone, Copy)]
struct PendingPlainEnter {
    key: Option<KeyEvent>,
    deadline: Instant,
}

impl PendingPlainEnter {
    fn new(app: &mut TuiApp, key: KeyEvent, now: Instant) -> Self {
        // Keep the newline for a continuing paste, but never submit an Enter
        // that arrived while the preceding prompt was unconfirmed.
        let blocked = (app.composer.slash_completion.is_none() || app.slash_enter_submits_prompt())
            && app.composer.file_completion.is_none()
            && app
                .focused_chat()
                .is_some_and(|tab| tab.pending_first_send.is_some());
        if blocked {
            app.status_message = Some("Still sending".into());
        }
        Self {
            key: (!blocked).then_some(key),
            deadline: now + COMPOSER_PASTE_ENTER_GUARD,
        }
    }
}

impl ComposerPlainEnterPasteGuard {
    pub(in crate::tui) fn push_event(
        &mut self,
        app: &mut TuiApp,
        event: Event,
        now: Instant,
    ) -> Vec<Event> {
        let mut events = self.flush_due_events(now);
        if !composer_plain_enter_guard_scope(app) {
            events.extend(self.take_pending_events());
            self.last_text_at = None;
            events.push(event);
            return events;
        }

        let continuing_paste = self.pending_enter.is_some();
        if continuing_paste {
            if composer_guard_text_key(&event) {
                events.push(guarded_composer_newline_event());
                self.pending_enter = None;
            } else if let Some(key) = composer_guard_plain_enter_key(&event) {
                events.push(guarded_composer_newline_event());
                self.pending_enter = Some(PendingPlainEnter::new(app, key, now));
                self.last_text_at = Some(now);
                return events;
            } else {
                events.extend(self.take_pending_events());
            }
        }

        if composer_guard_text_key(&event) {
            self.first_key = self.last_text_at.is_none_or(|last| {
                now.saturating_duration_since(last) > COMPOSER_PASTE_ENTER_GUARD
            });
            self.burst = continuing_paste
                || self.last_text_at.is_some_and(|last| {
                    now.saturating_duration_since(last) <= Duration::from_millis(10)
                });
            self.last_text_at = Some(now);
            events.push(event);
            return events;
        }

        if let Some(key) = composer_guard_plain_enter_key(&event)
            && ((app.composer.mode != ComposerMode::Interactive && !app.steering_editor_focused())
                || self.burst
                || (self.first_key
                    && self.last_text_at.is_some_and(|last| {
                        now.saturating_duration_since(last) <= Duration::from_millis(10)
                    })))
            && self
                .last_text_at
                .and_then(|last_text_at| now.checked_duration_since(last_text_at))
                .is_some_and(|elapsed| elapsed <= COMPOSER_PASTE_ENTER_GUARD)
        {
            self.pending_enter = Some(PendingPlainEnter::new(app, key, now));
            return events;
        }

        self.last_text_at = None;
        events.push(event);
        events
    }

    pub(in crate::tui) fn flush_due_events(&mut self, now: Instant) -> Vec<Event> {
        if self
            .pending_enter
            .is_some_and(|pending| now >= pending.deadline)
        {
            self.last_text_at = None;
            return self.take_pending_events();
        }
        Vec::new()
    }

    pub(in crate::tui) fn pending_deadline(&self) -> Option<Instant> {
        self.pending_enter.map(|pending| pending.deadline)
    }

    fn take_pending_events(&mut self) -> Vec<Event> {
        self.pending_enter
            .take()
            .and_then(|pending| pending.key.map(Event::Key))
            .into_iter()
            .collect()
    }
}

fn composer_plain_enter_guard_scope(app: &TuiApp) -> bool {
    !app.dashboard_composer_busy() && composer_prompt_has_input(app)
}

#[cfg(windows)]
pub(super) fn prepare_commit_completion(app: &TuiApp, converter: &mut WindowsVtInputConverter) {
    if app.dashboard_composer_busy()
        && composer_prompt_has_input(app)
        && app
            .commit_generation
            .as_ref()
            .is_some_and(|r| r.result.is_some())
    {
        converter.discard_partial_composer_input();
    }
}

fn composer_prompt_has_input(app: &TuiApp) -> bool {
    app.pending_quit.is_none()
        && (app.steering_editor_focused()
            || (app.focus_pane == FocusPane::Composer
                && app.composer_visible()
                && app.composer.focus == ComposerFocus::Prompt
                && app.composer.popover.is_none()))
        && !app.modal_dialogs_visible()
        && app.onboarding.is_none()
        && app.command_palette.is_none()
        && app.subtask_details.is_none()
        && app.dashboard_progress_dialog.is_none()
}

fn composer_guard_text_key(event: &Event) -> bool {
    matches!(
        event,
        Event::Key(key)
            if key.kind == KeyEventKind::Press
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && composer_text_char(*key).is_some()
    )
}

fn composer_guard_plain_enter_key(event: &Event) -> Option<KeyEvent> {
    let Event::Key(key) = event else {
        return None;
    };
    (key.kind == KeyEventKind::Press
        && key.code == KeyCode::Enter
        && key.modifiers == KeyModifiers::NONE)
        .then_some(*key)
}

fn guarded_composer_newline_event() -> Event {
    Event::Key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::SHIFT,
        KeyEventKind::Press,
    ))
}

pub(super) fn handle_terminal_event(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    event: Event,
) -> Result<bool> {
    if app.pending_quit.is_some() {
        return Ok(false);
    }
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key, app_tx, log_tx),
        Event::Resize(width, _) => {
            app.layout.reply_hit = None;
            app.layout.banked_reset_hits.clear();
            app.invalidate_subtask_details_geometry();
            app.invalidate_dashboard_progress_geometry();
            app.invalidate_progress_dialog_geometry();
            // Later shortcuts in this batch must see the new width before redraw.
            app.reconcile_side_panel(width);
            Ok(false)
        }
        Event::Paste(text) => {
            app.handle_paste(&text)?;
            app.request_file_mention_candidate_refresh_if_needed(app_tx);
            Ok(false)
        }
        Event::FocusGained => {
            app.handle_terminal_focus_gained();
            Ok(false)
        }
        Event::FocusLost => {
            app.handle_terminal_focus_lost();
            Ok(false)
        }
        Event::Mouse(mouse) => app.handle_mouse_event_with_channels(mouse, app_tx, log_tx),
        _ => Ok(false),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TerminalEventBatchEffects {
    should_quit: bool,
    redraw_request: Option<RedrawRequest>,
    check_work_queues: bool,
}

fn handle_terminal_event_batch(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    events: Vec<Event>,
    paste_guard: &mut ComposerPlainEnterPasteGuard,
    now: Instant,
) -> Result<TerminalEventBatchEffects> {
    handle_terminal_event_batch_with_guard(app, app_tx, log_tx, events, Some(paste_guard), now)
}

pub(super) fn handle_terminal_event_batch_direct(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    events: Vec<Event>,
    now: Instant,
) -> Result<TerminalEventBatchEffects> {
    handle_terminal_event_batch_with_guard(app, app_tx, log_tx, events, None, now)
}

fn handle_terminal_event_batch_with_guard(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    events: Vec<Event>,
    mut paste_guard: Option<&mut ComposerPlainEnterPasteGuard>,
    now: Instant,
) -> Result<TerminalEventBatchEffects> {
    if events.is_empty() {
        let mut effects = TerminalEventBatchEffects::default();
        if app.service_error_message_timeout(now) {
            effects.redraw_request = Some(RedrawRequest::StateRefresh);
        }
        return Ok(effects);
    }

    let mut effects = TerminalEventBatchEffects::default();
    if app.service_error_message_timeout(now) {
        effects.redraw_request = Some(RedrawRequest::StateRefresh);
    }
    let before = LoopMutationSnapshot::capture(app);
    let mut persist_tui_state = false;
    let mut debounce_tui_state = false;
    for event in events {
        let guarded_events = if let Some(guard) = paste_guard.as_deref_mut() {
            guard.push_event(app, event, now)
        } else {
            vec![event]
        };
        for event in guarded_events {
            if !terminal_event_is_transient_composer_prompt(app, &event)
                && !matches!(
                    &event,
                    Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Moved)
                )
            {
                if terminal_event_is_debounced_state_change(&event) {
                    debounce_tui_state = true;
                } else {
                    persist_tui_state = true;
                }
            }
            effects.redraw_request = effects
                .redraw_request
                .or_else(|| terminal_event_redraw_request(&event));
            if handle_terminal_event(app, app_tx, log_tx, event)? {
                effects.should_quit = true;
                break;
            }
        }
        if effects.should_quit {
            break;
        }
    }
    let after = LoopMutationSnapshot::capture(app);
    if persist_tui_state {
        app.tui_state_dirty = TuiStateDirty::Clean;
        app.persist_tui_state_if_changed();
    } else if debounce_tui_state {
        app.mark_tui_state_dirty_debounced(now);
    }
    effects.check_work_queues = terminal_event_should_check_work_queues(&before, &after);
    Ok(effects)
}

fn apply_terminal_event_batch_effects(
    effects: TerminalEventBatchEffects,
    redraw: &mut RedrawScheduler,
    check_work_queues: &mut bool,
) -> bool {
    if let Some(request) = effects.redraw_request {
        redraw.request(request);
    }
    if effects.check_work_queues {
        *check_work_queues = true;
    }
    effects.should_quit
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedrawRequest {
    Input,
    Resize,
    Focus,
    Mouse,
    TuiMessage,
    StateRefresh,
    AnimationTick,
    Stream,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TuiMessageDrain {
    message_count: usize,
    reached_limit: bool,
    effects: TuiMessageEffects,
}

impl TuiMessageDrain {
    fn received_messages(&self) -> bool {
        self.message_count > 0
    }
}

#[derive(Debug, Clone)]
struct RedrawScheduler {
    requested: bool,
    animation_deadline: Option<Instant>,
    stream_redraw_deadline: Option<Instant>,
    last_drawn_at: Option<Instant>,
}

impl RedrawScheduler {
    fn new(animation_deadline: Option<Instant>) -> Self {
        Self {
            requested: true,
            animation_deadline,
            stream_redraw_deadline: None,
            last_drawn_at: None,
        }
    }

    fn request(&mut self, _request: RedrawRequest) {
        self.requested = true;
    }

    fn requested(&self) -> bool {
        self.requested
    }

    fn take_request(&mut self) -> bool {
        let requested = self.requested;
        self.requested = false;
        requested
    }

    fn mark_drawn(&mut self, now: Instant) {
        self.stream_redraw_deadline = None;
        self.last_drawn_at = Some(now);
    }

    fn set_animation_deadline(&mut self, deadline: Option<Instant>) {
        self.animation_deadline = deadline;
    }

    fn request_due_animation(&mut self, now: Instant) -> bool {
        if self
            .animation_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.request(RedrawRequest::AnimationTick);
            return true;
        }
        false
    }

    fn request_deferred_stream(&mut self, now: Instant) {
        self.stream_redraw_deadline
            .get_or_insert(now + STREAM_REDRAW_INTERVAL);
    }

    fn request_session_output(&mut self, now: Instant) {
        if let Some(last_drawn) = self.last_drawn_at {
            let next_allowed = last_drawn + SESSION_BURST_REDRAW_INTERVAL;
            if now < next_allowed {
                self.stream_redraw_deadline = Some(
                    self.stream_redraw_deadline
                        .map_or(next_allowed, |existing| existing.min(next_allowed)),
                );
                return;
            }
        }
        self.request(RedrawRequest::TuiMessage);
    }

    fn request_due_stream(&mut self, now: Instant) -> bool {
        if self
            .stream_redraw_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.request(RedrawRequest::Stream);
            return true;
        }
        false
    }

    fn next_timeout(&self, now: Instant, next_deadline: Option<Instant>) -> Duration {
        next_deadline
            .map(|deadline| deadline.saturating_duration_since(now))
            .unwrap_or(TERMINAL_WAIT_SAFETY_CEILING)
            .min(TERMINAL_WAIT_SAFETY_CEILING)
    }

    fn next_deadline(&self, deadlines: RedrawDeadlines) -> Option<Instant> {
        let mut next = self.animation_deadline;
        if let Some(deadline) = self.stream_redraw_deadline {
            merge_deadline(&mut next, deadline);
        }
        deadlines.merge_into(&mut next);
        next
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct RedrawDeadlines {
    project_refresh: Option<Instant>,
    active_task_refresh: Option<Instant>,
    queue_refresh: Option<Instant>,
    harness_limits_refresh: Option<Instant>,
    opencode_limits_refresh: Option<Instant>,
    antigravity_limits_refresh: Option<Instant>,
    github_sync: Option<Instant>,
    pending_quit: Option<Instant>,
    composer_paste_enter_guard: Option<Instant>,
    user_question_submission: Option<Instant>,
    pending_plan_choice: Option<Instant>,
    error_message_timeout: Option<Instant>,
    plan_choice: Option<Instant>,
    plan_choice_activation: Option<Instant>,
    plan_activation: Option<Instant>,
    pending_plan_activation: Option<Instant>,
    tui_state_debounce: Option<Instant>,
    prompt_settings: Option<Instant>,
}

impl RedrawDeadlines {
    fn merge_into(self, next: &mut Option<Instant>) {
        for deadline in [
            self.project_refresh,
            self.active_task_refresh,
            self.queue_refresh,
            self.harness_limits_refresh,
            self.opencode_limits_refresh,
            self.antigravity_limits_refresh,
            self.github_sync,
            self.pending_quit,
            self.composer_paste_enter_guard,
            self.user_question_submission,
            self.pending_plan_choice,
            self.error_message_timeout,
            self.plan_choice,
            self.plan_choice_activation,
            self.plan_activation,
            self.pending_plan_activation,
            self.tui_state_debounce,
            self.prompt_settings,
        ]
        .into_iter()
        .flatten()
        {
            merge_deadline(next, deadline);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoopMutationSnapshot {
    active_task_count: usize,
    queue_worker_active: bool,
    queue_items_len: usize,
    queue_has_runnable_pending: bool,
    queue_has_eligible_work: bool,
    queue_paused: bool,
    tab_count: usize,
    next_tab_id: u64,
    status_message: Option<String>,
    error_message: Option<String>,
}

impl LoopMutationSnapshot {
    fn capture(app: &TuiApp) -> Self {
        Self {
            active_task_count: app.active_tasks.len(),
            queue_worker_active: app.queue_worker_active,
            queue_items_len: app.queue_items.len(),
            queue_has_runnable_pending: has_runnable_pending_item(&app.queue_items),
            queue_has_eligible_work: app.queue_projection.snapshot().eligible,
            queue_paused: app.queue_paused,
            tab_count: app.tabs.len(),
            next_tab_id: app.next_tab_id,
            status_message: app.status_message.clone(),
            error_message: app.error_message.clone(),
        }
    }
}

fn merge_deadline(next: &mut Option<Instant>, deadline: Instant) {
    if next.is_none_or(|current| deadline < current) {
        *next = Some(deadline);
    }
}

fn next_interval_after(epoch: Instant, interval: Duration, now: Instant) -> Instant {
    if interval.is_zero() {
        return now;
    }
    let elapsed = now.checked_duration_since(epoch).unwrap_or(Duration::ZERO);
    let interval_nanos = interval.as_nanos();
    let elapsed_nanos = elapsed.as_nanos();
    let next_tick = elapsed_nanos
        .checked_div(interval_nanos)
        .and_then(|ticks| ticks.checked_add(1))
        .and_then(|ticks| ticks.checked_mul(interval_nanos))
        .and_then(|nanos| u64::try_from(nanos).ok())
        .map(Duration::from_nanos)
        .unwrap_or(interval);
    epoch.checked_add(next_tick).unwrap_or(now + interval)
}

fn terminal_event_is_debounced_state_change(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse)
            if matches!(
                mouse.kind,
                MouseEventKind::ScrollUp
                    | MouseEventKind::ScrollDown
                    | MouseEventKind::ScrollLeft
                    | MouseEventKind::ScrollRight
                    | MouseEventKind::Drag(_)
            )
    )
}

fn terminal_event_redraw_request(event: &Event) -> Option<RedrawRequest> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some(RedrawRequest::Input),
        Event::Paste(_) => Some(RedrawRequest::Input),
        Event::Resize(_, _) => Some(RedrawRequest::Resize),
        Event::FocusGained | Event::FocusLost => Some(RedrawRequest::Focus),
        Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Moved) => None,
        Event::Mouse(_) => Some(RedrawRequest::Mouse),
        _ => None,
    }
}

fn terminal_event_is_transient_composer_prompt(app: &TuiApp, event: &Event) -> bool {
    if !transient_composer_prompt_scope(app) {
        return false;
    }
    match event {
        Event::Paste(_) => true,
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            transient_composer_prompt_key(app, *key)
        }
        _ => false,
    }
}

fn transient_composer_prompt_scope(app: &TuiApp) -> bool {
    composer_plain_enter_guard_scope(app)
}

fn transient_composer_prompt_key(app: &TuiApp, key: KeyEvent) -> bool {
    if app.composer.file_completion.is_some()
        && matches!(
            key.code,
            KeyCode::Esc | KeyCode::Up | KeyCode::Down | KeyCode::Tab
        )
    {
        return true;
    }
    if app.composer.file_completion.is_some()
        && key.code == KeyCode::Enter
        && !composer_newline_shortcut(key)
    {
        return true;
    }
    if app.composer.slash_completion.is_some()
        && matches!(
            key.code,
            KeyCode::Esc | KeyCode::Up | KeyCode::Down | KeyCode::Tab
        )
    {
        return true;
    }
    if composer_paste_shortcut(key) {
        return false;
    }
    match key.code {
        KeyCode::Backspace | KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => true,
        KeyCode::Up | KeyCode::Down => true,
        KeyCode::Enter => composer_newline_shortcut(key),
        KeyCode::Char(_) => {
            !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && composer_text_char(key).is_some()
        }
        _ => false,
    }
}

fn drain_tui_messages(
    app: &mut TuiApp,
    app_rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    max_messages: usize,
) -> TuiMessageDrain {
    let mut drain = TuiMessageDrain::default();
    for _ in 0..max_messages {
        let Ok(message) = app_rx.try_recv() else {
            return drain;
        };
        drain.message_count += 1;
        drain.effects.merge(message.effects());
        app.handle_tui_message_with_sender(message, app_tx);
    }
    drain.reached_limit = true;
    drain
}

fn loop_terminal_poll_timeout(redraw_requested: bool, idle_timeout: Duration) -> Duration {
    if redraw_requested {
        Duration::ZERO
    } else {
        idle_timeout
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AvailableTerminalInput {
    None,
    Handled,
    Quit,
}

fn handle_available_terminal_input<E>(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    terminal_events: &mut E,
    redraw: &mut RedrawScheduler,
    check_work_queues: &mut bool,
    paste_guard: &mut ComposerPlainEnterPasteGuard,
) -> Result<AvailableTerminalInput>
where
    E: TerminalEventSource,
{
    match terminal_events.poll(Duration::ZERO)? {
        TerminalPollOutcome::InputReady => {}
        TerminalPollOutcome::Woken | TerminalPollOutcome::Timeout => {
            return Ok(AvailableTerminalInput::None);
        }
    }
    let events = terminal_events.read_available()?;
    if events.is_empty() {
        return Ok(AvailableTerminalInput::None);
    }
    let should_quit = apply_terminal_event_batch_effects(
        handle_terminal_event_batch(app, app_tx, log_tx, events, paste_guard, Instant::now())?,
        redraw,
        check_work_queues,
    );
    Ok(if should_quit {
        AvailableTerminalInput::Quit
    } else {
        AvailableTerminalInput::Handled
    })
}

impl TuiApp {
    pub(in crate::tui) fn service_muse_limits(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
        shutdown: &tokio_util::sync::CancellationToken,
    ) -> bool {
        if !(self.limit_relevance.muse || self.muse_overlay_direct()) || !self.owns_workspace() {
            return false;
        }
        let temp_context = crate::repo_temp::ProbeTempContext::owning(self.state_dir.clone());
        self.muse_limits
            .service_with_temp_context(tx, now, shutdown, temp_context)
    }
}

pub(super) fn service_harness_limits_refresh(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    now: Instant,
    next_harness_limits_refresh: &mut Instant,
) -> bool {
    let scheduled_due = now >= *next_harness_limits_refresh;
    if !app.harness_limits_refresh_due
        && !scheduled_due
        && !app.limit_relevance.codex_read_due
        && !app
            .harness_limits_overlay
            .as_ref()
            .is_some_and(|overlay| overlay.codex_read_due)
    {
        return false;
    }
    if app.harness_limits_pending {
        if scheduled_due {
            *next_harness_limits_refresh = now + HARNESS_LIMITS_REFRESH_INTERVAL;
        }
        return false;
    }
    if app.start_harness_limits_refresh(app_tx) {
        *next_harness_limits_refresh = now + HARNESS_LIMITS_REFRESH_INTERVAL;
        return true;
    }
    false
}

fn terminal_event_should_check_work_queues(
    before: &LoopMutationSnapshot,
    after: &LoopMutationSnapshot,
) -> bool {
    before.active_task_count != after.active_task_count
        || before.queue_worker_active != after.queue_worker_active
        || before.queue_items_len != after.queue_items_len
        || before.queue_paused != after.queue_paused
        || before.queue_has_runnable_pending != after.queue_has_runnable_pending
        || before.queue_has_eligible_work != after.queue_has_eligible_work
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunLoopExit {
    Normal,
    #[cfg(unix)]
    Signal,
    #[cfg(unix)]
    Hangup,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObservedShutdownSignal {
    Terminate,
    Hangup,
}

#[cfg(unix)]
struct ShutdownSignalWatcher {
    terminate_count: Arc<std::sync::atomic::AtomicUsize>,
    hangup_count: Arc<std::sync::atomic::AtomicUsize>,
    seen_terminate: usize,
    seen_hangup: usize,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

#[cfg(unix)]
impl ShutdownSignalWatcher {
    fn install() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::signal::unix::{SignalKind, signal};

        let terminate_count = Arc::new(AtomicUsize::new(0));
        let hangup_count = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for (kind, counter) in [
            (SignalKind::terminate(), Arc::clone(&terminate_count)),
            (SignalKind::hangup(), Arc::clone(&hangup_count)),
        ] {
            if let Ok(mut stream) = signal(kind) {
                tasks.push(tokio::spawn(async move {
                    while stream.recv().await.is_some() {
                        counter.fetch_add(1, Ordering::Release);
                    }
                }));
            }
        }
        Self {
            terminate_count,
            hangup_count,
            seen_terminate: 0,
            seen_hangup: 0,
            tasks,
        }
    }

    fn take_signal(&mut self) -> Option<ObservedShutdownSignal> {
        use std::sync::atomic::Ordering;

        let terminate = self.terminate_count.load(Ordering::Acquire);
        if terminate > self.seen_terminate {
            self.seen_terminate = terminate;
            return Some(ObservedShutdownSignal::Terminate);
        }
        let hangup = self.hangup_count.load(Ordering::Acquire);
        if hangup > self.seen_hangup {
            self.seen_hangup = hangup;
            return Some(ObservedShutdownSignal::Hangup);
        }
        None
    }

    fn any_received(&self) -> bool {
        use std::sync::atomic::Ordering;

        self.seen_terminate > 0
            || self.seen_hangup > 0
            || self.terminate_count.load(Ordering::Acquire) > 0
            || self.hangup_count.load(Ordering::Acquire) > 0
    }
}

#[cfg(unix)]
impl Drop for ShutdownSignalWatcher {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[cfg(not(unix))]
struct ShutdownSignalWatcher;

#[cfg(not(unix))]
impl ShutdownSignalWatcher {
    fn install() -> Self {
        Self
    }

    fn take_signal(&mut self) -> Option<()> {
        None
    }

    fn any_received(&self) -> bool {
        false
    }
}

#[cfg(any(unix, test))]
fn is_terminal_hangup_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<io::Error>().is_some_and(|io_error| {
            matches!(
                io_error.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
            ) || {
                #[cfg(unix)]
                {
                    io_error.raw_os_error() == Some(libc::EIO)
                }
                #[cfg(not(unix))]
                {
                    false
                }
            }
        })
    })
}

pub async fn run() -> Result<()> {
    let mut shutdown_signals = ShutdownSignalWatcher::install();
    let current_dir = current_utf8_dir()?;
    let mut app = TuiApp::new(current_dir)?;
    app.update_crash_contexts();
    #[cfg(unix)]
    if shutdown_signals.any_received() {
        return Ok(());
    }
    let (terminal, restore_state) = setup_terminal()?;
    let mut terminal_guard = TerminalRestoreGuard::new(terminal, restore_state);
    let result = run_loop(
        terminal_guard.terminal_mut(),
        &mut app,
        &mut shutdown_signals,
    )
    .await;
    app.images.clear_native();
    let restore_result = terminal_guard.restore();
    let trace_result = app.save_explorer_trace();
    app.pending_plan_choice = None;
    if let Some(token) = app.opencode_read.take() {
        token.cancel();
    }
    let fork = app.drain_opencode_fork().await;
    let accounting = app.drain_explanations().await;
    app.shutdown_all_muse_workers().await;
    app.flush_workspace_writer()?;
    fork?;
    accounting?;
    match result {
        #[cfg(unix)]
        Ok(RunLoopExit::Hangup | RunLoopExit::Signal) => {
            if let Err(error) = restore_result
                && !is_terminal_hangup_error(&error)
            {
                return Err(error);
            }
            trace_result?;
            Ok(())
        }
        Ok(RunLoopExit::Normal) => {
            restore_result?;
            trace_result?;
            Ok(())
        }
        Err(error) => {
            let _ = restore_result;
            if let Err(trace_error) = trace_result {
                eprintln!("Failed to save Explorer trace: {trace_error:#}");
            }
            Err(error)
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ConnectorSyncDeadline {
    interval: Duration,
    due_at: Instant,
}

#[derive(Debug, Default)]
struct ConnectorSyncSchedule {
    config_generation: Option<u64>,
    last_manual_reset_epoch: u64,
    deadlines: BTreeMap<String, ConnectorSyncDeadline>,
}

impl ConnectorSyncSchedule {
    fn new(app: &TuiApp, now: Instant) -> Self {
        let mut schedule = Self {
            last_manual_reset_epoch: app.manual_tracker_sync_reset_epoch,
            ..Self::default()
        };
        schedule.refresh_from_config(app, now);
        schedule
    }

    fn refresh_from_config(&mut self, app: &TuiApp, now: Instant) {
        let generation = app.connector_config_projection.published_generation();
        if self.config_generation != Some(generation) {
            self.config_generation = Some(generation);
            let intervals = enabled_connector_sync_intervals(app);
            self.deadlines
                .retain(|connector_id, _| intervals.contains_key(connector_id));
            for (connector_id, interval) in intervals {
                match self.deadlines.get_mut(&connector_id) {
                    Some(deadline) if deadline.interval == interval => {}
                    Some(deadline) => {
                        deadline.interval = interval;
                        deadline.due_at = now + interval;
                    }
                    None => {
                        self.deadlines.insert(
                            connector_id,
                            ConnectorSyncDeadline {
                                interval,
                                due_at: now + interval,
                            },
                        );
                    }
                }
            }
        }
        if self.last_manual_reset_epoch != app.manual_tracker_sync_reset_epoch {
            self.last_manual_reset_epoch = app.manual_tracker_sync_reset_epoch;
            let reset_at = app.manual_tracker_sync_reset_at.unwrap_or(now);
            for deadline in self.deadlines.values_mut() {
                deadline.due_at = reset_at + deadline.interval;
            }
        }
    }

    fn due_connector_ids(&mut self, app: &TuiApp, now: Instant) -> Vec<String> {
        self.refresh_from_config(app, now);
        let mut due = Vec::new();
        for (connector_id, deadline) in &mut self.deadlines {
            if now >= deadline.due_at {
                due.push(connector_id.clone());
                deadline.due_at = now + deadline.interval;
            }
        }
        due
    }

    fn next_due(&mut self, app: &TuiApp, now: Instant) -> Option<Instant> {
        self.refresh_from_config(app, now);
        self.deadlines
            .values()
            .map(|deadline| deadline.due_at)
            .min()
    }
}

fn enabled_connector_sync_intervals(app: &TuiApp) -> BTreeMap<String, Duration> {
    app.connector_config_projection
        .snapshot()
        .config
        .trackers
        .clone()
        .into_iter()
        .filter_map(|(connector_id, tracker)| {
            tracker.enabled.then(|| {
                (
                    connector_id,
                    Duration::from_secs(tracker.sync_interval_minutes.max(1).saturating_mul(60)),
                )
            })
        })
        .collect()
}

fn sync_terminal_title<W: std::io::Write>(
    emitter: &mut TerminalTitleEmitter,
    app: &TuiApp,
    writer: &mut W,
) {
    let counts = app.current_terminal_title_counts();
    let _ = emitter.sync(counts, |title| write_terminal_title(writer, title));
}

/// Forwards live Muse `usage/changed` readings observed by any in-process host
/// to the owning TUI until shutdown.
fn forward_live_muse_usage(
    tx: mpsc::UnboundedSender<TuiMessage>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let mut live = crate::muse::usage::subscribe_live_usage();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => return,
                changed = live.changed() => if changed.is_err() {
                    return;
                },
            }
            let Some(broadcast) = live.borrow_and_update().clone() else {
                continue;
            };
            let message = TuiRefreshMessage::MuseLimitsObserved {
                allowance: broadcast.observed.allowance,
                live_msp: broadcast.from_live_msp,
            };
            if tx.send(TuiMessage::Refresh(message)).is_err() {
                return;
            }
        }
    });
}

async fn run_loop(
    terminal: &mut TuiTerminal,
    app: &mut TuiApp,
    shutdown_signals: &mut ShutdownSignalWatcher,
) -> Result<RunLoopExit> {
    let probe_shutdown = CancellationToken::new();
    let _cancel_probes_on_exit = probe_shutdown.drop_guard_ref();
    let event_waker = EventLoopWaker::new()?;
    let _waker_guard = register_event_loop_waker(event_waker.clone());
    let (app_tx, sender_rx) = mpsc::unbounded_channel();
    let (bridge_tx, mut app_rx) = mpsc::unbounded_channel();
    let bridge_waker = event_waker.clone();
    tokio::spawn(async move {
        let mut sender_rx = sender_rx;
        while let Some(message) = sender_rx.recv().await {
            if bridge_tx.send(message).is_err() {
                break;
            }
            bridge_waker.wake();
        }
    });
    app.tree.tx = Some(app_tx.clone());
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut next_project_refresh = Instant::now() + PROJECT_REFRESH_INTERVAL;
    let mut next_active_task_refresh = Instant::now() + ACTIVE_TASK_REFRESH_INTERVAL;
    let mut next_queue_refresh = Instant::now() + ACTIVE_TASK_REFRESH_INTERVAL;
    let mut next_catalog = Instant::now() + notifications::HOUR;
    let mut next_harness_limits_refresh = Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL;
    let mut connector_sync_schedule = ConnectorSyncSchedule::new(app, Instant::now());

    preview_layout::spawn_blocking(|| {
        let _ = crate::tui::syntax::syntax_set();
        let _ = crate::tui::syntax::syntax_theme(false);
        let _ = crate::tui::syntax::syntax_theme(true);
    });
    app.start_full_doctor(&app_tx);
    app.runtime_tx = Some(app_tx.clone());
    app.start_restored_histories();
    app.start_restored_ui_previews(&app_tx);
    if app.owns_workspace() {
        let cleanup_base = app.state_dir.clone();
        tokio::task::spawn_blocking(move || {
            let _ = crate::repo_temp::cleanup_stale_repo_temp(
                &cleanup_base,
                crate::repo_temp::STALE_TMP_GRACE_PERIOD,
            );
        });
    }
    app.start_plan_visual_maintenance();
    app.start_explain_visual_maintenance();
    app.start_project_registration(&app_tx);
    app.start_onboarding_git_check(&app_tx);
    app.start_onboarding_github_check(&app_tx);
    if app.owns_workspace() {
        app.writer = Some(WorkspaceWriter::start(app.state_dir.clone()));
        app.save_provider_health();
    }
    app.start_projection_hydration(&app_tx);
    app.start_project_refresh_worker_if_needed(&app_tx, Instant::now());
    if app.owns_workspace() {
        if app.onboarding.is_some() {
            app.refresh_provider_account(&app_tx, &probe_shutdown);
        }
        app.start_model_catalog_refresh(&app_tx);
        app.start_startup_tracker_label_sync(&app_tx);
        app.sync_limit_relevance();
        app.start_harness_limits_refresh(&app_tx);
        app.start_queue_worker_if_needed(&app_tx);
        app.restore_queued_tasks(&app_tx);
        app.try_start_queued_tasks(&app_tx);
        forward_live_muse_usage(app_tx.clone(), probe_shutdown.clone());
    }

    let mut redraw = RedrawScheduler::new(app.next_animation_redraw_at(Instant::now()));
    let mut terminal_events = TerminalEventReader::new_with_waker(event_waker.clone())?;
    terminal_events.detect_images(&mut app.images);
    let mut terminal_title = TerminalTitleEmitter::default();
    let mut composer_paste_enter_guard = ComposerPlainEnterPasteGuard::default();
    let mut check_work_queues = false;
    #[cfg(unix)]
    let mut terminal_hung_up = false;
    loop {
        if app.service_diffs() {
            redraw.request(RedrawRequest::AnimationTick);
        }
        app.service_charts(&app_tx);
        app.poll_workspace_writer();
        #[cfg(unix)]
        if let Some(signal) = shutdown_signals.take_signal() {
            probe_shutdown.cancel();
            match signal {
                ObservedShutdownSignal::Terminate => {
                    if app.begin_signal_shutdown(Instant::now(), true) {
                        return Ok(if terminal_hung_up {
                            RunLoopExit::Hangup
                        } else {
                            RunLoopExit::Signal
                        });
                    }
                    if !terminal_hung_up {
                        redraw.request(RedrawRequest::StateRefresh);
                    }
                }
                ObservedShutdownSignal::Hangup => {
                    terminal_hung_up = true;
                    if app.begin_signal_shutdown(Instant::now(), false) {
                        return Ok(RunLoopExit::Hangup);
                    }
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (
            shutdown_signals.take_signal(),
            shutdown_signals.any_received(),
        );

        app.update_crash_contexts();
        let skip_terminal_io = {
            #[cfg(unix)]
            {
                terminal_hung_up
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        if !skip_terminal_io && redraw.take_request() {
            #[cfg(windows)]
            prepare_commit_completion(app, terminal_events.converter());
            #[cfg(windows)]
            if let Err(error) = draw_windows_frame(terminal, app, false) {
                let outcome = redraw_recovery::recover(
                    error,
                    app,
                    &app_tx,
                    &mut app_rx,
                    &mut composer_paste_enter_guard,
                    |app| draw_windows_frame(terminal, app, true),
                    || terminal_events.discard_unseen_input(),
                )
                .await?;
                if outcome == redraw_recovery::Outcome::Quit {
                    return Ok(RunLoopExit::Normal);
                }
                terminal_events.repair_virtual_terminal_input()?;
                check_work_queues = true;
            }
            #[cfg(not(windows))]
            if let Err(error) = draw_tui_frame(terminal, app) {
                let error = anyhow::Error::from(error);
                #[cfg(unix)]
                if shutdown_signals.any_received() || is_terminal_hangup_error(&error) {
                    probe_shutdown.cancel();
                    terminal_hung_up = true;
                    if app.begin_signal_shutdown(Instant::now(), false) {
                        return Ok(RunLoopExit::Hangup);
                    }
                    continue;
                }
                return Err(error);
            }
            let drawn_at = Instant::now();
            sync_terminal_title(&mut terminal_title, app, terminal.backend_mut());
            redraw.mark_drawn(drawn_at);
            redraw.set_animation_deadline(app.next_animation_redraw_at(drawn_at));
        }

        let message_drain =
            drain_tui_messages(app, &mut app_rx, &app_tx, MAX_APP_MESSAGES_PER_LOOP);
        if app.service_explanations(false).await {
            redraw.request(RedrawRequest::TuiMessage);
            app.invalidate_task_dashboard_projection(Some(&app_tx));
        }
        if message_drain.received_messages() {
            let drained_at = Instant::now();
            if message_drain.effects.persist_state {
                app.mark_tui_state_dirty_immediate();
            }
            app.service_tui_state_persistence(drained_at);
            if message_drain.effects.redraw {
                if message_drain.effects.session_output_only {
                    redraw.request_session_output(drained_at);
                } else {
                    redraw.request(RedrawRequest::TuiMessage);
                }
            } else if message_drain.effects.deferred_redraw {
                redraw.request_deferred_stream(drained_at);
            }
            if message_drain.effects.check_work_queues {
                check_work_queues = true;
            }
        }
        let now = Instant::now();
        app.poll_opencode_quit_receipts();
        if app.tree.quit || app.pending_quit_should_exit(now) {
            #[cfg(unix)]
            if terminal_hung_up {
                return Ok(RunLoopExit::Hangup);
            }
            #[cfg(unix)]
            if shutdown_signals.any_received() {
                return Ok(RunLoopExit::Signal);
            }
            return Ok(RunLoopExit::Normal);
        }
        #[cfg(unix)]
        if terminal_hung_up {
            let wait = app
                .pending_quit_deadline()
                .map(|deadline| deadline.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::ZERO)
                .min(TERMINAL_WAIT_SAFETY_CEILING);
            if !wait.is_zero()
                && let Ok(Some(message)) = tokio::time::timeout(wait, app_rx.recv()).await
            {
                app.handle_tui_message_with_sender(message, &app_tx);
                app.persist_tui_state_if_changed();
            }
            continue;
        }
        if app.pending_quit.is_none() {
            match handle_available_terminal_input(
                app,
                &app_tx,
                &log_tx,
                &mut terminal_events,
                &mut redraw,
                &mut check_work_queues,
                &mut composer_paste_enter_guard,
            ) {
                Ok(AvailableTerminalInput::Quit) => return Ok(RunLoopExit::Normal),
                Ok(AvailableTerminalInput::Handled) if redraw.requested() => continue,
                Ok(AvailableTerminalInput::Handled | AvailableTerminalInput::None) => {}
                Err(error) => {
                    #[cfg(unix)]
                    if shutdown_signals.any_received() || is_terminal_hangup_error(&error) {
                        probe_shutdown.cancel();
                        terminal_hung_up = true;
                        if app.begin_signal_shutdown(Instant::now(), false) {
                            return Ok(RunLoopExit::Hangup);
                        }
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        if app.pending_quit.is_none() {
            if notifications::hourly_due(
                now,
                &mut next_catalog,
                app.owns_workspace(),
                app.model_catalog_pending,
            ) {
                app.refresh_catalog(&app_tx, true);
            }
            if app.service_antigravity_limits(&app_tx, now, &probe_shutdown) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if (app.limit_relevance.claude || app.claude_overlay_direct())
                && app.owns_workspace()
                && app.claude_limits.service(&app_tx, now)
            {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if app.service_muse_limits(&app_tx, now, &probe_shutdown) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            // Copilot has no polling cadence of its own: reads stay on-demand
            // from explicit inspection (and any existing due flag while it is
            // in live demand). Closing the view clears the due flag in
            // `sync_limit_relevance`, removing the inspection request.
            if app.limit_relevance.copilot || app.copilot_overlay_direct() {
                let temp_context = crate::repo_temp::ProbeTempContext::for_owner(
                    app.state_dir.clone(),
                    app.owns_workspace(),
                );
                app.copilot_limits
                    .service(&app_tx, &probe_shutdown, temp_context);
            }
            if app.service_opencode_limits(&app_tx, now, &probe_shutdown) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if app.service_pending_user_question_submission(now, &app_tx, &log_tx)? {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if app.service_pending_plan_choice(now, &app_tx)? {
                redraw.request(RedrawRequest::StateRefresh);
            }
            app.service_tui_state_persistence(now);
            if app.service_prompt_settings(now, Some(&app_tx)) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if app.service_error_message_timeout(now) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if app.owns_workspace()
                && service_harness_limits_refresh(
                    app,
                    &app_tx,
                    now,
                    &mut next_harness_limits_refresh,
                )
            {
                redraw.request(RedrawRequest::StateRefresh);
            }
            let due_connector_ids = connector_sync_schedule.due_connector_ids(app, now);
            if app.owns_workspace()
                && !due_connector_ids.is_empty()
                && app.start_github_sync_for_connectors(&app_tx, due_connector_ids)
            {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if !app.active_tasks.is_empty() && now >= next_active_task_refresh {
                app.refresh_active_task_dashboard(&app_tx);
                next_active_task_refresh = now + ACTIVE_TASK_REFRESH_INTERVAL;
                redraw.request(RedrawRequest::StateRefresh);
                check_work_queues = true;
            } else if app.active_tasks.is_empty() {
                next_active_task_refresh = now + ACTIVE_TASK_REFRESH_INTERVAL;
            }
            if now >= next_queue_refresh {
                app.invalidate_queue_projection(Some(&app_tx));
                next_queue_refresh = now + ACTIVE_TASK_REFRESH_INTERVAL;
            }
            if app.service_project_refresh_stale_warning(now) {
                redraw.request(RedrawRequest::StateRefresh);
            }
            if now >= next_project_refresh {
                app.start_project_refresh_worker_if_needed(&app_tx, now);
                if app.active_tasks.is_empty() {
                    app.invalidate_task_dashboard_projection(Some(&app_tx));
                }
                app.invalidate_connector_config_projection(Some(&app_tx));
                // Repository index is demand-driven (branch picker, mention
                // sessions, status changes); no periodic rescan here.
                next_project_refresh = now + PROJECT_REFRESH_INTERVAL;
                check_work_queues = true;
            }
            let guarded_enter_events = composer_paste_enter_guard.flush_due_events(now);
            if !guarded_enter_events.is_empty()
                && apply_terminal_event_batch_effects(
                    handle_terminal_event_batch_direct(
                        app,
                        &app_tx,
                        &log_tx,
                        guarded_enter_events,
                        now,
                    )?,
                    &mut redraw,
                    &mut check_work_queues,
                )
            {
                return Ok(RunLoopExit::Normal);
            }
            if check_work_queues {
                let before = LoopMutationSnapshot::capture(app);
                if app.owns_workspace() {
                    app.try_start_queued_tasks(&app_tx);
                    app.start_queue_worker_if_needed(&app_tx);
                }
                let after = LoopMutationSnapshot::capture(app);
                if before != after {
                    redraw.request(RedrawRequest::StateRefresh);
                }
                check_work_queues = false;
            }
        }

        let now = Instant::now();
        if redraw.request_due_animation(now) {
            redraw.set_animation_deadline(app.next_animation_redraw_at(now));
        }
        redraw.request_due_stream(now);
        let next_connector_sync = connector_sync_schedule.next_due(app, now);
        let deadlines = RedrawDeadlines {
            project_refresh: Some(next_project_refresh),
            active_task_refresh: (!app.active_tasks.is_empty()).then_some(next_active_task_refresh),
            queue_refresh: Some(next_queue_refresh),
            harness_limits_refresh: Some(next_harness_limits_refresh.min(next_catalog)),
            opencode_limits_refresh: app
                .next_opencode_limits_deadline(now)
                .into_iter()
                .chain(app.claude_limits.next)
                .chain(app.muse_limits.next)
                .min(),
            antigravity_limits_refresh: app.agy_limits.next_refresh_at(),
            github_sync: next_connector_sync,
            pending_quit: app.pending_quit_deadline(),
            composer_paste_enter_guard: composer_paste_enter_guard.pending_deadline(),
            user_question_submission: app.pending_user_question_submission_deadline(),
            pending_plan_choice: app.pending_plan_choice_deadline(),
            error_message_timeout: app.error_message_deadline(),
            tui_state_debounce: app.tui_state_debounce_deadline(),
            prompt_settings: app.prompt_settings_service_deadline(now),
            ..RedrawDeadlines::default()
        };
        let timeout = loop_terminal_poll_timeout(
            redraw.requested(),
            redraw.next_timeout(now, redraw.next_deadline(deadlines)),
        );
        let poll_outcome = match terminal_events.poll(timeout) {
            Ok(outcome) => outcome,
            Err(error) => {
                #[cfg(unix)]
                if shutdown_signals.any_received() || is_terminal_hangup_error(&error) {
                    probe_shutdown.cancel();
                    terminal_hung_up = true;
                    if app.begin_signal_shutdown(Instant::now(), false) {
                        return Ok(RunLoopExit::Hangup);
                    }
                    continue;
                }
                return Err(error);
            }
        };
        #[cfg(unix)]
        if let Some(signal) = shutdown_signals.take_signal() {
            probe_shutdown.cancel();
            match signal {
                ObservedShutdownSignal::Terminate => {
                    if app.begin_signal_shutdown(Instant::now(), true) {
                        return Ok(if terminal_hung_up {
                            RunLoopExit::Hangup
                        } else {
                            RunLoopExit::Signal
                        });
                    }
                    if !terminal_hung_up {
                        redraw.request(RedrawRequest::StateRefresh);
                    }
                }
                ObservedShutdownSignal::Hangup => {
                    terminal_hung_up = true;
                    if app.begin_signal_shutdown(Instant::now(), false) {
                        return Ok(RunLoopExit::Hangup);
                    }
                }
            }
            continue;
        }
        if poll_outcome == TerminalPollOutcome::InputReady {
            let events = match terminal_events.read_available() {
                Ok(events) => events,
                Err(error) => {
                    #[cfg(unix)]
                    if shutdown_signals.any_received() || is_terminal_hangup_error(&error) {
                        probe_shutdown.cancel();
                        terminal_hung_up = true;
                        if app.begin_signal_shutdown(Instant::now(), false) {
                            return Ok(RunLoopExit::Hangup);
                        }
                        continue;
                    }
                    return Err(error);
                }
            };
            #[cfg(windows)]
            let focus_gained = events
                .iter()
                .any(|event| matches!(event, Event::FocusGained));
            let effects = match handle_terminal_event_batch(
                app,
                &app_tx,
                &log_tx,
                events,
                &mut composer_paste_enter_guard,
                Instant::now(),
            ) {
                Ok(effects) => effects,
                Err(error) => {
                    #[cfg(unix)]
                    if shutdown_signals.any_received() || is_terminal_hangup_error(&error) {
                        probe_shutdown.cancel();
                        terminal_hung_up = true;
                        if app.begin_signal_shutdown(Instant::now(), false) {
                            return Ok(RunLoopExit::Hangup);
                        }
                        continue;
                    }
                    return Err(error);
                }
            };
            if apply_terminal_event_batch_effects(effects, &mut redraw, &mut check_work_queues) {
                return Ok(RunLoopExit::Normal);
            }
            #[cfg(windows)]
            if focus_gained {
                terminal_events.repair_virtual_terminal_input()?;
            }
        }
        if redraw.requested() {
            continue;
        }
    }
}

#[cfg(test)]
mod redraw_scheduler_tests {
    use super::*;

    fn drained_scheduler(now: Instant) -> RedrawScheduler {
        let mut scheduler = RedrawScheduler::new(None);
        assert!(scheduler.take_request());
        scheduler.set_animation_deadline(Some(now + RUNNING_ANIMATION_REDRAW_INTERVAL));
        scheduler
    }

    #[derive(Debug)]
    struct FakeTerminalEvents {
        events: Vec<Event>,
        polls: Vec<Duration>,
        read_count: usize,
    }

    impl FakeTerminalEvents {
        fn new(events: Vec<Event>) -> Self {
            Self {
                events,
                polls: Vec::new(),
                read_count: 0,
            }
        }
    }

    impl TerminalEventSource for FakeTerminalEvents {
        fn poll(&mut self, timeout: Duration) -> Result<TerminalPollOutcome> {
            self.polls.push(timeout);
            Ok(if self.events.is_empty() {
                TerminalPollOutcome::Timeout
            } else {
                TerminalPollOutcome::InputReady
            })
        }

        fn read_available(&mut self) -> Result<Vec<Event>> {
            self.read_count += 1;
            Ok(std::mem::take(&mut self.events))
        }
    }

    #[test]
    fn initial_redraw_happens_once() {
        let mut scheduler = RedrawScheduler::new(None);

        assert!(scheduler.take_request());
        assert!(!scheduler.take_request());
    }

    #[test]
    fn available_terminal_input_is_handled_before_background_work() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (app_tx, _app_rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let mut redraw = drained_scheduler(now);
        let mut check_work_queues = false;
        let mut paste_guard = ComposerPlainEnterPasteGuard::default();
        let mut terminal_events = FakeTerminalEvents::new(vec![Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        ))]);
        app.focus_pane = FocusPane::Composer;
        app.composer.focus = ComposerFocus::Prompt;
        app.onboarding = None;
        app.last_tui_state_snapshot = None;

        let outcome = handle_available_terminal_input(
            &mut app,
            &app_tx,
            &log_tx,
            &mut terminal_events,
            &mut redraw,
            &mut check_work_queues,
            &mut paste_guard,
        )
        .unwrap();

        assert_eq!(outcome, AvailableTerminalInput::Handled);
        assert_eq!(terminal_events.polls, vec![Duration::ZERO]);
        assert_eq!(terminal_events.read_count, 1);
        assert_eq!(app.composer.prompt, "x");
        assert!(redraw.requested());
        assert!(!check_work_queues);
        assert!(app.last_tui_state_snapshot.is_none());
        assert!(!tui_state_path(&root).exists());
    }

    #[test]
    fn available_terminal_input_noops_when_input_is_not_ready() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let (app_tx, _app_rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let mut redraw = drained_scheduler(now);
        let mut check_work_queues = false;
        let mut paste_guard = ComposerPlainEnterPasteGuard::default();
        let mut terminal_events = FakeTerminalEvents::new(Vec::new());

        let outcome = handle_available_terminal_input(
            &mut app,
            &app_tx,
            &log_tx,
            &mut terminal_events,
            &mut redraw,
            &mut check_work_queues,
            &mut paste_guard,
        )
        .unwrap();

        assert_eq!(outcome, AvailableTerminalInput::None);
        assert_eq!(terminal_events.polls, vec![Duration::ZERO]);
        assert_eq!(terminal_events.read_count, 0);
        assert!(!redraw.requested());
        assert!(!check_work_queues);
    }

    #[test]
    fn idle_poll_timeouts_do_not_redraw_before_next_deadline() {
        let now = Instant::now();
        let scheduler = drained_scheduler(now);
        let deadline = now + Duration::from_millis(250);

        assert_eq!(
            scheduler.next_timeout(now, Some(deadline)),
            Duration::from_millis(250)
        );
        assert!(!scheduler.requested());
    }

    #[test]
    fn terminal_events_request_redraw() {
        let key = Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(
            terminal_event_redraw_request(&key),
            Some(RedrawRequest::Input)
        );
        assert_eq!(
            terminal_event_redraw_request(&Event::Paste("chunk".to_string())),
            Some(RedrawRequest::Input)
        );
        assert_eq!(
            terminal_event_redraw_request(&Event::Resize(120, 40)),
            Some(RedrawRequest::Resize)
        );
        assert_eq!(
            terminal_event_redraw_request(&Event::FocusGained),
            Some(RedrawRequest::Focus)
        );
        assert_eq!(
            terminal_event_redraw_request(&Event::FocusLost),
            Some(RedrawRequest::Focus)
        );
        let mouse = MouseEvent {
            kind: MouseEventKind::Moved,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(terminal_event_redraw_request(&Event::Mouse(mouse)), None);
    }

    #[test]
    fn messages_and_animation_ticks_request_redraw() {
        let now = Instant::now();
        let mut scheduler = drained_scheduler(now);

        scheduler.request(RedrawRequest::TuiMessage);
        assert!(scheduler.take_request());

        scheduler.set_animation_deadline(Some(now));
        assert!(scheduler.request_due_animation(now));
        assert!(scheduler.take_request());
    }

    #[test]
    fn task_stream_messages_request_deferred_redraw_without_work_queue_tests() {
        let task_output = TuiMessage::Task(TuiTaskMessage::Event {
            task_key: 7,
            event: TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "stdout".to_owned(),
            }),
        });
        let semantic_output = TuiMessage::Task(TuiTaskMessage::Event {
            task_key: 7,
            event: TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "plan".to_owned(),
                    event: crate::artifacts::TranscriptEvent::agent("delta"),
                },
            ),
        });
        let output_batch = TuiMessage::Task(TuiTaskMessage::Events {
            task_key: 7,
            events: vec![
                TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Stdout {
                    step_id: "plan".to_owned(),
                    chunk: "stdout".to_owned(),
                }),
                TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::Usage {
                    step_id: "plan".to_owned(),
                    usage: StepUsageMetrics::default(),
                    request_usage: Vec::new(),
                }),
            ],
        });

        for message in [task_output, semantic_output, output_batch] {
            let effects = message.effects();
            assert!(!effects.redraw);
            assert!(effects.deferred_redraw);
            assert!(!effects.check_work_queues);
        }
    }

    #[test]
    fn session_output_messages_still_redraw_immediately() {
        let process_output = TuiMessage::Session(TuiSessionMessage::OutputReady(
            TuiSessionOutputTarget::Process { tab_id: 1 },
        ));
        let codex_output = TuiMessage::Session(TuiSessionMessage::CodexEvent {
            identity: CodexSessionTurnIdentity {
                tab_id: 1,
                session_id: uuid::Uuid::nil(),
                turn_index: 1,
                turn_generation: 1,
            },
            event: CodexSessionEvent::Output {
                chunk: "chunk".to_owned(),
            },
        });

        for message in [process_output, codex_output] {
            let effects = message.effects();
            assert!(effects.redraw);
            assert!(!effects.deferred_redraw);
            assert!(!effects.check_work_queues);
        }
    }

    #[test]
    fn stream_redraws_are_paced_and_input_bypasses_pacing() {
        let now = Instant::now();
        let mut scheduler = drained_scheduler(now);

        scheduler.request_deferred_stream(now);
        assert!(!scheduler.requested());
        assert_eq!(
            scheduler.next_deadline(RedrawDeadlines::default()),
            Some(now + STREAM_REDRAW_INTERVAL)
        );
        assert!(
            !scheduler.request_due_stream(now + STREAM_REDRAW_INTERVAL - Duration::from_millis(1))
        );
        assert!(scheduler.request_due_stream(now + STREAM_REDRAW_INTERVAL));
        assert!(scheduler.requested());

        assert!(scheduler.take_request());
        scheduler.request_deferred_stream(now);
        scheduler.request(RedrawRequest::Input);
        assert!(scheduler.requested());
        assert!(scheduler.take_request());
        scheduler.mark_drawn(now);
        assert!(!scheduler.request_due_stream(now + STREAM_REDRAW_INTERVAL));
    }

    #[test]
    fn pending_user_question_submission_participates_in_loop_deadlines() {
        let now = Instant::now();
        let mut scheduler = RedrawScheduler::new(None);
        assert!(scheduler.take_request());
        assert_eq!(
            USER_QUESTION_SUBMISSION_FEEDBACK,
            Duration::from_millis(400)
        );
        let submission_deadline = now + USER_QUESTION_SUBMISSION_FEEDBACK;

        assert_eq!(
            scheduler.next_deadline(RedrawDeadlines {
                user_question_submission: Some(submission_deadline),
                ..RedrawDeadlines::default()
            }),
            Some(submission_deadline)
        );
        assert_eq!(
            scheduler.next_timeout(now, Some(submission_deadline)),
            USER_QUESTION_SUBMISSION_FEEDBACK
        );
    }

    #[test]
    fn pending_plan_choice_participates_in_loop_deadlines() {
        let now = Instant::now();
        let mut scheduler = RedrawScheduler::new(None);
        assert!(scheduler.take_request());
        assert_eq!(PLAN_CHOICE_ACTIVATION_DELAY, Duration::from_millis(400));
        let deadline = now + PLAN_CHOICE_ACTIVATION_DELAY;
        assert_eq!(
            scheduler.next_deadline(RedrawDeadlines {
                pending_plan_choice: Some(deadline),
                ..RedrawDeadlines::default()
            }),
            Some(deadline)
        );
        assert_eq!(
            scheduler.next_timeout(now, Some(deadline)),
            PLAN_CHOICE_ACTIVATION_DELAY
        );
        assert!(!scheduler.requested());
    }

    #[test]
    fn finish_messages_request_work_queue_tests() {
        let run_finished = TuiMessage::Task(TuiTaskMessage::Finished {
            task_key: 1,
            result: Ok(TaskOutcome {
                task_id: Uuid::new_v4(),
                status: TaskStatus::Completed,
                task_dir: Utf8PathBuf::from("task"),
            }),
        });
        let queue_finished = TuiMessage::QueueFinished {
            result: Ok(QueueDrainReport {
                processed: 1,
                blocked: None,
                busy: None,
                reworked_task_ids: Vec::new(),
                warnings: Vec::new(),
            }),
        };

        for message in [run_finished, queue_finished] {
            let effects = message.effects();
            assert!(effects.redraw);
            assert!(effects.check_work_queues);
        }
    }

    #[test]
    fn busy_queue_finished_does_not_request_work_queue_check() {
        let message = TuiMessage::QueueFinished {
            result: Ok(QueueDrainReport {
                processed: 0,
                blocked: None,
                busy: Some(crate::queue::QueueDrainBusy {
                    lock_path: Utf8PathBuf::from(".forgra/queue/drain.lock"),
                    pid: Some(123),
                    started_at: None,
                    age: Some("1s".to_owned()),
                    diagnostic: "pid 123, age 1s".to_owned(),
                }),
                reworked_task_ids: Vec::new(),
                warnings: Vec::new(),
            }),
        };

        let effects = message.effects();

        assert!(effects.redraw);
        assert!(!effects.check_work_queues);
    }

    #[test]
    fn message_draining_is_bounded() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        for _ in 0..3 {
            tx.send(TuiMessage::Session(TuiSessionMessage::OutputReady(
                TuiSessionOutputTarget::Process { tab_id: 999 },
            )))
            .unwrap();
        }

        let drain = drain_tui_messages(&mut app, &mut rx, &tx, 2);

        assert_eq!(drain.message_count, 2);
        assert!(drain.reached_limit);
        assert!(drain.effects.redraw);
        assert!(!drain.effects.check_work_queues);
        assert!(matches!(
            rx.try_recv(),
            Ok(TuiMessage::Session(TuiSessionMessage::OutputReady(
                TuiSessionOutputTarget::Process { .. }
            )))
        ));
    }

    #[test]
    fn pending_redraw_polls_terminal_input_without_waiting() {
        let idle_timeout = Duration::from_millis(50);

        assert_eq!(
            loop_terminal_poll_timeout(true, idle_timeout),
            Duration::ZERO
        );
    }

    #[test]
    fn idle_terminal_poll_uses_normal_timeout() {
        let idle_timeout = Duration::from_millis(50);

        assert_eq!(
            loop_terminal_poll_timeout(false, idle_timeout),
            idle_timeout
        );
    }

    #[test]
    fn pending_harness_limits_refresh_does_not_request_redraw_or_spin_deadline() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let mut next_refresh = now - Duration::from_millis(1);
        app.harness_limits_pending = true;
        app.harness_limits_refresh_due = true;

        assert!(!service_harness_limits_refresh(
            &mut app,
            &tx,
            now,
            &mut next_refresh,
        ));
        assert!(app.harness_limits_pending);
        assert!(app.harness_limits_refresh_due);
        assert!(next_refresh > now);
    }

    #[test]
    fn signal_shutdown_exits_immediately_when_idle_and_sets_bounded_deadline_when_busy() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        let now = Instant::now();

        assert!(app.begin_signal_shutdown(now, true));
        assert!(app.pending_quit.is_none());

        let task_key = app.allocate_task_key();
        let mut active = ActiveTask::queued(
            Uuid::new_v4(),
            root.join(".forgra").join("tasks").join("busy-task"),
            "plan_implement_review".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        );
        active.phase = ActiveTaskPhase::Running;
        let token = active.cancellation_token.clone();
        app.active_tasks.insert(task_key, active);

        assert!(!app.begin_signal_shutdown(now, false));
        assert!(token.is_cancelled());
        let pending = app
            .pending_quit
            .expect("busy signal shutdown sets pending_quit");
        assert_eq!(pending.deadline, now + SIGNAL_SHUTDOWN_TIMEOUT);
        assert!(!app.pending_quit_should_exit(now));

        // A follow-up non-forcing hangup keeps draining rather than aborting immediately.
        assert!(!app.begin_signal_shutdown(now + Duration::from_millis(50), false));
        assert_eq!(
            app.pending_quit.expect("still pending").deadline,
            now + SIGNAL_SHUTDOWN_TIMEOUT
        );

        // A repeated SIGTERM forces immediate exit.
        assert!(app.begin_signal_shutdown(now + Duration::from_millis(100), true));
    }

    #[test]
    fn terminal_hangup_error_detects_broken_pipe_and_unexpected_eof() {
        let broken_pipe = anyhow::Error::from(io::Error::new(io::ErrorKind::BrokenPipe, "pipe"));
        let eof = anyhow::Error::from(io::Error::new(io::ErrorKind::UnexpectedEof, "eof"));
        let other = anyhow::Error::from(io::Error::new(io::ErrorKind::PermissionDenied, "denied"));

        assert!(is_terminal_hangup_error(&broken_pipe));
        assert!(is_terminal_hangup_error(&eof));
        assert!(!is_terminal_hangup_error(&other));
    }

    #[test]
    fn mouse_move_skips_redraw_and_scroll_debounces_until_flush() {
        let moved = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 4,
            row: 2,
            modifiers: KeyModifiers::NONE,
        });
        assert!(terminal_event_redraw_request(&moved).is_none());
        assert!(!terminal_event_is_debounced_state_change(&moved));

        let scroll = Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 4,
            row: 2,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            terminal_event_redraw_request(&scroll),
            Some(RedrawRequest::Mouse)
        );
        assert!(terminal_event_is_debounced_state_change(&scroll));

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        let now = Instant::now();
        assert!(app.tui_state_debounce_deadline().is_none());
        app.mark_tui_state_dirty_debounced(now);
        assert!(app.tui_state_debounce_deadline().is_some());
        app.flush_pending_tui_state();
        assert!(app.tui_state_debounce_deadline().is_none());

        // No-op projection messages must not request redraw or workspace state persistence.
        let unchanged = TuiMessage::Projection(TuiProjectionMessage::Unchanged {
            generation: 1,
            domain: super::messages::ProjectionDomain::Queue,
        });
        let effects = unchanged.effects();
        assert!(!effects.redraw);
        assert!(!effects.persist_state);
    }

    #[test]
    fn session_output_burst_redraws_immediately_on_leading_edge_and_paces_trailing_burst() {
        let now = Instant::now();
        let mut scheduler = RedrawScheduler::new(None);
        assert!(scheduler.take_request());

        // Leading edge redraws immediately with zero delay.
        scheduler.request_session_output(now);
        assert!(scheduler.take_request());
        scheduler.mark_drawn(now);

        // Burst within 16 ms paces via trailing-edge deadline instead of immediate redraw.
        let burst_at = now + Duration::from_millis(4);
        scheduler.request_session_output(burst_at);
        assert!(!scheduler.requested());
        assert_eq!(
            scheduler.stream_redraw_deadline,
            Some(now + SESSION_BURST_REDRAW_INTERVAL)
        );
        assert!(!scheduler.request_due_stream(now + Duration::from_millis(10)));
        assert!(scheduler.request_due_stream(now + SESSION_BURST_REDRAW_INTERVAL));
        assert!(scheduler.take_request());
    }

    fn publish_test_trackers(
        app: &mut TuiApp,
        trackers: &[(&str, crate::connectors::TrackerProvider, bool, u64)],
    ) {
        let mut config = crate::connectors::ConnectorConfig::default();
        for &(id, provider, enabled, sync_interval_minutes) in trackers {
            config.trackers.insert(
                id.to_owned(),
                crate::connectors::TrackerConnectorConfig {
                    enabled,
                    provider,
                    sync_interval_minutes,
                    default_workflow_id: "plan_implement_review".to_owned(),
                    auto_start_label: None,
                    claim_on_start: true,
                    create_for_local_tasks: true,
                    backlog_statuses: Vec::new(),
                    in_progress_status: None,
                    backlog_label: None,
                    in_progress_label: None,
                    repo: None,
                    team: None,
                    team_id: None,
                    default_issue_create_labels: Vec::new(),
                    default_create_labels: Vec::new(),
                    site_url: None,
                    project_key: None,
                    sync_jql: None,
                    issue_type: None,
                    create_fields: BTreeMap::new(),
                },
            );
        }
        app.connector_config_projection
            .publish_now(ConnectorConfigProjection { config });
    }

    #[test]
    fn backlog_sync_animation_redraw_only_ticks_when_backlog_visible_and_pending() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        app.onboarding = None;
        app.terminal_focused = false;
        app.dashboard_empty_wordmark_animating = false;
        app.active_side_panel = SidePanel::Backlog;
        app.side_panel_visible = true;
        app.github_sync_pending = false;

        let now = Instant::now();
        assert_eq!(app.next_animation_redraw_at(now), None);

        // Pending sync with Backlog visible schedules a 250ms animation tick.
        app.github_sync_pending = true;
        assert_eq!(
            app.next_animation_redraw_at(now),
            Some(now + RUNNING_ANIMATION_REDRAW_INTERVAL)
        );

        // Hiding the side panel stops the Backlog animation tick.
        app.side_panel_visible = false;
        assert_eq!(app.next_animation_redraw_at(now), None);

        // Switching to Explorer or Git stops the Backlog animation tick.
        app.side_panel_visible = true;
        app.active_side_panel = SidePanel::Explorer;
        assert_eq!(app.next_animation_redraw_at(now), None);
        app.active_side_panel = SidePanel::Git;
        assert_eq!(app.next_animation_redraw_at(now), None);

        // Returning to Backlog when sync finishes stops the tick.
        app.active_side_panel = SidePanel::Backlog;
        app.github_sync_pending = false;
        assert_eq!(app.next_animation_redraw_at(now), None);
    }

    #[test]
    fn backlog_sync_manual_reset_delays_periodic_connector_sync_schedule() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
        let mut app = TuiApp::new(root).unwrap();
        publish_test_trackers(
            &mut app,
            &[
                (
                    "github",
                    crate::connectors::TrackerProvider::GitHub,
                    true,
                    15,
                ),
                (
                    "linear",
                    crate::connectors::TrackerProvider::Linear,
                    true,
                    10,
                ),
            ],
        );

        let t0 = Instant::now();
        let mut schedule = ConnectorSyncSchedule::new(&app, t0);
        assert_eq!(
            schedule.next_due(&app, t0),
            Some(t0 + Duration::from_secs(10 * 60))
        );

        // Nearly due at t0 + 9m30s: a manual sync resets all enabled connectors' countdowns
        // even though connector_config_projection generation did not change.
        let t1 = t0 + Duration::from_secs(9 * 60 + 30);
        app.record_manual_tracker_sync_reset(t1);
        assert_eq!(
            schedule.next_due(&app, t1),
            Some(t1 + Duration::from_secs(10 * 60))
        );
        assert!(
            schedule
                .due_connector_ids(&app, t0 + Duration::from_secs(10 * 60))
                .is_empty()
        );
        assert!(
            schedule
                .due_connector_ids(&app, t0 + Duration::from_secs(15 * 60))
                .is_empty()
        );
        assert_eq!(
            schedule.due_connector_ids(&app, t1 + Duration::from_secs(10 * 60)),
            vec!["linear".to_owned()]
        );
        assert_eq!(
            schedule.due_connector_ids(&app, t1 + Duration::from_secs(15 * 60)),
            vec!["github".to_owned()]
        );

        // Manual reset also applies alongside a config-generation update (new enabled connector).
        let t2 = t1 + Duration::from_secs(16 * 60);
        publish_test_trackers(
            &mut app,
            &[
                (
                    "github",
                    crate::connectors::TrackerProvider::GitHub,
                    true,
                    15,
                ),
                (
                    "linear",
                    crate::connectors::TrackerProvider::Linear,
                    true,
                    10,
                ),
                ("jira", crate::connectors::TrackerProvider::Jira, true, 5),
            ],
        );
        app.record_manual_tracker_sync_reset(t2);
        assert_eq!(
            schedule.next_due(&app, t2),
            Some(t2 + Duration::from_secs(5 * 60))
        );
        assert!(
            schedule
                .due_connector_ids(&app, t2 + Duration::from_secs(5 * 60 - 1))
                .is_empty()
        );
        assert_eq!(
            schedule.due_connector_ids(&app, t2 + Duration::from_secs(5 * 60)),
            vec!["jira".to_owned()]
        );

        // A subsequent config update (disabling linear) preserves github's pushed-out deadline.
        let t3 = t2 + Duration::from_secs(6 * 60);
        app.record_manual_tracker_sync_reset(t3);
        assert_eq!(
            schedule.next_due(&app, t3),
            Some(t3 + Duration::from_secs(5 * 60))
        );
        let t4 = t3 + Duration::from_secs(2 * 60);
        publish_test_trackers(
            &mut app,
            &[
                (
                    "github",
                    crate::connectors::TrackerProvider::GitHub,
                    true,
                    15,
                ),
                (
                    "linear",
                    crate::connectors::TrackerProvider::Linear,
                    false,
                    10,
                ),
            ],
        );
        assert_eq!(
            schedule.next_due(&app, t4),
            Some(t3 + Duration::from_secs(15 * 60))
        );
        assert!(
            schedule
                .due_connector_ids(&app, t3 + Duration::from_secs(15 * 60 - 1))
                .is_empty()
        );
        assert_eq!(
            schedule.due_connector_ids(&app, t3 + Duration::from_secs(15 * 60)),
            vec!["github".to_owned()]
        );
    }
}
