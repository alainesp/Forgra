use super::*;

const CLEAR_SESSION_CONTEXT_PERCENT: u128 = 40;

#[derive(Debug, Clone)]
pub(in crate::tui) struct PlanProposal {
    muse_consent: Option<Box<MusePlanConsent>>,
    pub(in crate::tui) displayed_permissions: Option<permissions::Displayed>,
    pub(in crate::tui) generation: u64,
    pub(in crate::tui) text: String,
    pub(in crate::tui) shown: bool,
    pub(in crate::tui) task: Option<Uuid>,
    pub(in crate::tui) chat: Option<(u64, Uuid)>,
    pub(in crate::tui) missing: usize,
    pub(in crate::tui) dialog: Option<PlanDialog>,
}

#[derive(Debug, Clone)]
struct MusePlanConsent {
    origin: PlanOrigin,
    choice: PlanChoice,
    foreground: bool,
    question: crate::harness_adapters::HarnessUserQuestion,
    consent: crate::muse_trust::Consent,
    cwd: Utf8PathBuf,
    options: InteractiveLaunchOptions,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct PlanDialog {
    pub(in crate::tui) selected: PlanChoice,
    pub(in crate::tui) actions: Rect,
    pub(in crate::tui) offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlanChoiceRow {
    choice: PlanChoice,
    number: usize,
    enabled: bool,
}

impl PlanProposal {
    pub(in crate::tui) fn new(generation: u64, text: String) -> Self {
        Self {
            muse_consent: None,
            displayed_permissions: None,
            generation,
            text,
            shown: false,
            task: None,
            chat: None,
            missing: 0,
            dialog: None,
        }
    }

    pub(in crate::tui) fn muse_question(
        &self,
    ) -> Option<&crate::harness_adapters::HarnessUserQuestion> {
        Some(&self.muse_consent.as_ref()?.question)
    }

    fn rows(&self, ask: bool, blocked: bool) -> Vec<PlanChoiceRow> {
        let warning = self.missing > 0;
        let linked = ask && (self.task.is_some() || self.chat.is_some());
        plan_choice_rows(
            warning,
            linked,
            blocked,
            self.chat.is_some() || self.task.is_some(),
        )
    }
}

fn plan_choice_rows(
    warning: bool,
    linked: bool,
    blocked: bool,
    destination_exists: bool,
) -> Vec<PlanChoiceRow> {
    let mut rows = Vec::with_capacity(5);
    let mut push = |choice: PlanChoice, enabled: bool| {
        let number = rows.len() + 1;
        rows.push(PlanChoiceRow {
            choice,
            number,
            enabled,
        });
    };
    if warning {
        push(PlanChoice::ContinueWithoutAttachments, !blocked);
        push(PlanChoice::CancelWarning, true);
    } else if linked {
        push(PlanChoice::AddDetails, true);
        push(PlanChoice::Copy, true);
        push(PlanChoice::Destination, destination_exists || !blocked);
    } else {
        push(PlanChoice::ImplementCurrent, !blocked);
        push(PlanChoice::ImplementClear, !blocked);
        push(PlanChoice::AddDetails, true);
        push(PlanChoice::Copy, true);
        push(PlanChoice::Destination, destination_exists || !blocked);
    }
    rows
}

fn normalize_plan_choice(rows: &[PlanChoiceRow], selected: PlanChoice) -> PlanChoice {
    if rows.iter().any(|row| row.choice == selected && row.enabled) {
        return selected;
    }
    for preferred in [PlanChoice::AddDetails, PlanChoice::CancelWarning] {
        if rows
            .iter()
            .any(|row| row.choice == preferred && row.enabled)
        {
            return preferred;
        }
    }
    rows.iter()
        .find(|row| row.enabled)
        .map_or(selected, |row| row.choice)
}

#[derive(Debug, Clone)]
struct PlanOriginSnapshot {
    ask: Option<AskKey>,
    blocked: bool,
    missing: usize,
    task: Option<Uuid>,
    chat: Option<(u64, Uuid)>,
    text: String,
}

impl PlanOriginSnapshot {
    fn rows(&self) -> Vec<PlanChoiceRow> {
        let warning = self.missing > 0;
        let linked = self.ask.is_some() && (self.task.is_some() || self.chat.is_some());
        plan_choice_rows(
            warning,
            linked,
            self.blocked,
            self.chat.is_some() || self.task.is_some(),
        )
    }
}

fn plain_plan_digit(key: KeyEvent) -> Option<usize> {
    if key.kind != KeyEventKind::Press || key.modifiers != KeyModifiers::NONE {
        return None;
    }
    match key.code {
        KeyCode::Char(ch) if ch.is_ascii_digit() => ch
            .to_digit(10)
            .and_then(|digit| usize::try_from(digit).ok())
            .filter(|digit| *digit > 0),
        _ => None,
    }
}

impl TuiApp {
    fn current_plan(&self) -> Option<&PlanProposal> {
        let tab = self.focused_chat()?;
        let plan = tab.proposal.as_ref()?;
        (tab.turn_generation == plan.generation
            && !tab.detached_by_clear
            && tab.active_turn_generation.is_none()
            && tab.pending_first_send.is_none()
            && tab.queued_turns.is_empty()
            && tab.harness == self.composer.interactive_harness
            && self.chat_composer.as_ref()?.0 == tab.session_id
            && self.composer.interactive_preset == InteractivePreset::Plan)
            .then_some(plan)
    }

    pub(in crate::tui) fn plan_ready(&self) -> bool {
        self.current_plan().is_some()
    }

    fn plan_mut(&mut self) -> Option<&mut PlanProposal> {
        self.current_plan()?;
        self.codex_session_tab_mut_by_id(self.active_pane_tab_id()?)?
            .proposal
            .as_mut()
    }

    fn focused_plan_origin(&self) -> Option<PlanOrigin> {
        let tab_id = self.active_pane_tab_id()?;
        let tab = self.focused_chat()?;
        let plan = self.current_plan()?;
        Some(PlanOrigin {
            tab_id,
            session_id: tab.session_id,
            generation: plan.generation,
        })
    }

    fn resolve_plan_origin(&self, origin: PlanOrigin) -> Option<PlanOriginSnapshot> {
        let tab = self.codex_session_tab_ref_by_id(origin.tab_id)?;
        if tab.session_id != origin.session_id || tab.turn_generation != origin.generation {
            return None;
        }
        if tab.detached_by_clear
            || tab.active_turn_generation.is_some()
            || tab.pending_first_send.is_some()
            || !tab.queued_turns.is_empty()
        {
            return None;
        }
        let plan = tab.proposal.as_ref()?;
        if plan.generation != origin.generation {
            return None;
        }
        let composer = self.chat_input(origin.session_id)?;
        if composer.interactive_harness != tab.harness
            || composer.interactive_preset != InteractivePreset::Plan
        {
            return None;
        }
        let blocked = composer.has_chat_input() || !composer.collapsed_pastes.is_empty();
        Some(PlanOriginSnapshot {
            ask: tab.ask,
            blocked,
            missing: plan.missing,
            task: plan.task,
            chat: plan.chat,
            text: plan.text.clone(),
        })
    }

    fn plan_proposal_mut(&mut self, origin: PlanOrigin) -> Option<&mut PlanProposal> {
        let tab = self.codex_session_tab_mut_by_id(origin.tab_id)?;
        if tab.session_id != origin.session_id {
            return None;
        }
        let plan = tab.proposal.as_mut()?;
        if plan.generation != origin.generation {
            return None;
        }
        Some(plan)
    }

    fn plan_blocked(&self) -> bool {
        self.composer.has_chat_input() || !self.composer.collapsed_pastes.is_empty()
    }

    pub(super) fn open_plan(&mut self) {
        if !self.plan_ready() {
            return;
        }
        if let Some(id) = self.active_pane_tab_id() {
            self.follow_chat_tail(id);
        }
        let selected = if self.plan_blocked() {
            PlanChoice::AddDetails
        } else if self.focused_ask().is_some() {
            PlanChoice::Destination
        } else if self
            .focused_chat()
            .and_then(|tab| tab.progress.context?.percent())
            .is_some_and(|percent| percent >= CLEAR_SESSION_CONTEXT_PERCENT)
        {
            PlanChoice::ImplementClear
        } else {
            PlanChoice::ImplementCurrent
        };
        if let Some(plan) = self.plan_mut() {
            plan.shown = true;
            plan.missing = 0;
            plan.dialog = Some(PlanDialog {
                selected,
                actions: Rect::default(),
                offset: 0,
            });
        }
    }

    fn plan_overlay_allowed(&self) -> bool {
        !self.notice_obstructed() && !self.notifications.details_open() && !self.tree.open
    }

    // Ask for repository consent on the source proposal. Creating the
    // destination first would discard the selection and transfer its lease.
    pub(in crate::tui) fn preflight_muse_plan(
        &mut self,
        plan: PlanImplementation<'_>,
        cwd: &Utf8Path,
        composer: &ComposerState,
        options: &InteractiveLaunchOptions,
    ) -> Result<bool> {
        let request = options.muse_request(cwd, false, Default::default());
        crate::muse::validate_workspace(&request)?;
        let Some(consent) = crate::muse_trust::missing(&request, true)? else {
            return Ok(true);
        };
        let snapshot = options
            .permissions
            .as_deref()
            .context("Missing Muse permissions")?;
        let displayed = self.plan_permission_baseline(cwd, composer, snapshot.clone());
        let proposal = self
            .plan_proposal_mut(plan.origin)
            .context("Stale proposal")?;
        proposal.displayed_permissions = Some(displayed);
        proposal.muse_consent = Some(Box::new(MusePlanConsent {
            origin: plan.origin,
            choice: plan.choice,
            foreground: plan.foreground,
            question: consent.question(),
            consent,
            cwd: cwd.to_owned(),
            options: options.clone(),
        }));
        if !plan.foreground {
            self.status_message = Some("Open the planning chat to review Muse access".into());
        }
        Ok(false)
    }

    pub(in crate::tui) fn answer_muse_plan(
        &mut self,
        tab_id: u64,
        generation: u64,
        answer: HarnessLiveAnswer,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let tab = self
            .codex_session_tab_mut_by_id(tab_id)
            .context("Plan closed")?;
        let pending = tab
            .proposal
            .as_mut()
            .filter(|plan| plan.generation == generation)
            .and_then(|plan| plan.muse_consent.take())
            .context("Stale Muse consent")?;
        let token = crate::acp::question_request_token(&pending.question.question)
            .context("Missing Muse consent token")?;
        if !crate::muse::consent_approved(answer, token, "Grant permission")? {
            return Ok(());
        }
        let origin = pending.origin;
        anyhow::ensure!(
            tab.harness == InteractiveHarness::Muse
                && tab.cwd == pending.cwd
                && !tab.transcript_only
                && !tab.awaiting_validation()
                && self.resolve_plan_origin(origin).is_some_and(|p| {
                    p.rows()
                        .iter()
                        .any(|row| row.choice == pending.choice && row.enabled)
                }),
            "Plan changed. Reopen the proposal and retry."
        );
        let composer = self
            .chat_input(origin.session_id)
            .context("Missing planning chat")?
            .clone();
        chat_tree::check_launch(&self.state_dir, origin.session_id, &pending.cwd)?;
        let mut options = pending.options;
        options.capture_permissions(&pending.cwd, InteractiveHarness::Muse, &composer)?;
        self.reconcile_permissions(&pending.cwd, &options, Some((origin, &composer)))?;
        let request = options.muse_request(&pending.cwd, false, Default::default());
        crate::muse::validate_workspace(&request)?;
        pending.consent.grant(&request)?;
        let mut snapshot = *options.permissions.context("Missing Muse permissions")?;
        snapshot.confirm_muse_chat();
        let displayed = self.plan_permission_baseline(&pending.cwd, &composer, snapshot);
        if let Some(proposal) = self.plan_proposal_mut(origin) {
            proposal.displayed_permissions = Some(displayed);
        }
        self.perform_plan_choice(origin, pending.choice, pending.foreground, None, tx)
    }

    pub(in crate::tui) fn plan_visible(&self) -> bool {
        self.focused_codex_session_embeds_composer()
            && self.current_plan().is_some_and(|p| p.dialog.is_some())
            && self.plan_overlay_allowed()
    }

    pub(in crate::tui) fn prepare_plan(&mut self) {
        if !self.plan_overlay_allowed() {
            return;
        }
        let blocked = self.plan_blocked();
        if self.focus_pane != FocusPane::Side
            && (!blocked || self.focused_ask().is_some())
            && self.focused_chat().is_some_and(|tab| tab.follow_tail)
            && self.current_plan().is_some_and(|p| !p.shown)
        {
            self.open_plan();
        }
    }

    pub(in crate::tui) fn render_plan(&mut self, frame: &mut Frame<'_>, root: Rect) {
        self.clear_composer_layout_hits();
        let blocked = self.plan_blocked();
        let ask = self.focused_ask().is_some();
        let context = self
            .focused_chat()
            .filter(|_| !ask)
            .and_then(|tab| tab.progress.context);
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let preview = self.permission_preview(
            self.composer.interactive_harness,
            InteractivePreset::Default,
        );
        // A delayed numeric choice must compare against the frame on which
        // it was selected, even if another refresh paints before its deadline.
        let pending = self
            .pending_plan_choice
            .as_ref()
            .is_some_and(|p| Some(p.origin) == self.focused_plan_origin());
        let Some(plan) = self.plan_mut() else { return };
        if plan.dialog.is_none() {
            return;
        }
        let warning = plan.missing > 0;
        let rows = plan.rows(ask, blocked);
        let Some(dialog) = plan.dialog.as_mut() else {
            return;
        };
        let [header, actions] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(root);
        dialog.actions = actions;
        let title = if warning {
            "Attachments unavailable"
        } else {
            "Implement this plan?"
        };
        let full = if blocked {
            "Clear draft to implement  Esc Dismiss"
        } else if ascii {
            "Up/Down Select  Enter Confirm  Esc Dismiss"
        } else {
            "↑↓ Select  Enter Confirm  Esc Dismiss"
        };
        let hint = [full, "Enter Confirm  Esc Dismiss", "Esc Dismiss"]
            .into_iter()
            .find(|h| title.len() + 2 + display_width(h) <= usize::from(header.width))
            .unwrap_or("");
        frame.render_widget(Clear, root);
        frame.render_widget(
            Paragraph::new(title).style(palette.composer_accent_style()),
            header,
        );
        frame.render_widget(
            Paragraph::new(hint)
                .right_aligned()
                .style(palette.muted_style()),
            header,
        );
        dialog.selected = normalize_plan_choice(&rows, dialog.selected);
        let selected_index = rows
            .iter()
            .position(|row| row.choice == dialog.selected)
            .unwrap_or(0);
        let height = usize::from(actions.height);
        let max_offset = rows.len().saturating_sub(height);
        let offset = if height == 0 {
            0
        } else {
            (selected_index + 1).saturating_sub(height).min(max_offset)
        };
        dialog.offset = offset;
        let suffix = context
            .map(|ctx| format!(" ({})", ctx.label()))
            .unwrap_or_default();
        let full_labels = [
            if ask {
                "Implement with Ask context"
            } else {
                "Implement plan"
            },
            "Implement in a clear session",
        ];
        let required = display_width(full_labels[1])
            .max(display_width(full_labels[0]) + display_width(&suffix));
        let [current, clear] = if display_width("❯ 1. ") + required <= usize::from(actions.width)
        {
            full_labels
        } else {
            [
                if ask { "Ask context" } else { "This session" },
                "Clear session",
            ]
        };
        let send = if plan.chat.is_some() {
            "Open implementation chat"
        } else if plan.task.is_some() {
            "Open task"
        } else if actions.width < 35 {
            "Send to workflow"
        } else {
            "Send to plan_implement_review"
        };
        let mut displayed = false;
        let lines = rows
            .iter()
            .skip(offset)
            .take(height)
            .map(|row| {
                let selected = dialog.selected == row.choice;
                let style = if selected {
                    palette.composer_accent_style()
                } else if !row.enabled {
                    palette.muted_style()
                } else {
                    Style::default()
                };
                let marker = if selected {
                    if ascii { ">" } else { "❯" }
                } else {
                    " "
                };
                let label = match row.choice {
                    PlanChoice::ImplementCurrent => current,
                    PlanChoice::ImplementClear => clear,
                    PlanChoice::AddDetails => "Add additional details",
                    PlanChoice::Copy => "Copy plan",
                    PlanChoice::Destination => send,
                    PlanChoice::ContinueWithoutAttachments => {
                        "Continue without affected attachments"
                    }
                    PlanChoice::CancelWarning => "Cancel",
                };
                let mut line = Line::styled(format!("{marker} {}. {label}", row.number), style);
                if row.choice == PlanChoice::ImplementCurrent
                    && let Some(ctx) = context
                {
                    let color = if blocked {
                        style
                    } else {
                        ctx.style(style, palette)
                    };
                    line.push_span(Span::styled(suffix.as_str(), color));
                }
                if matches!(
                    row.choice,
                    PlanChoice::ImplementCurrent
                        | PlanChoice::ImplementClear
                        | PlanChoice::ContinueWithoutAttachments
                ) {
                    let remaining = usize::from(actions.width).saturating_sub(line.width());
                    let mut label = format!(" · {}", preview.label);
                    if display_width(&label) <= remaining {
                        displayed = true;
                        if let Some(detail) = &preview.detail
                            && display_width(&label) + 3 + display_width(detail) <= remaining
                        {
                            label.push_str(" · ");
                            label.push_str(detail);
                        }
                        line.push_span(Span::styled(
                            label,
                            if preview.warning {
                                Style::default().fg(palette.warning)
                            } else {
                                style
                            },
                        ));
                    }
                }
                line
            })
            .collect::<Vec<_>>();
        if displayed && !pending && preview.displayed.is_some() {
            plan.displayed_permissions = preview.displayed;
        }
        frame.render_widget(Paragraph::new(lines), actions);
        self.set_cursor_target(None);
    }

    fn selected_plan_choice(&self) -> Option<PlanChoice> {
        self.current_plan()?
            .dialog
            .as_ref()
            .map(|dialog| dialog.selected)
    }

    fn move_plan_selection(&mut self, up: bool) {
        let ask = self.focused_ask().is_some();
        let blocked = self.plan_blocked();
        let Some(selected) = self.selected_plan_choice() else {
            return;
        };
        let Some(rows) = self.current_plan().map(|plan| plan.rows(ask, blocked)) else {
            return;
        };
        let enabled = rows
            .iter()
            .filter(|row| row.enabled)
            .map(|row| row.choice)
            .collect::<Vec<_>>();
        if enabled.is_empty() {
            return;
        }
        let current = enabled
            .iter()
            .position(|choice| *choice == selected)
            .unwrap_or_else(|| {
                let normalized = normalize_plan_choice(&rows, selected);
                enabled
                    .iter()
                    .position(|choice| *choice == normalized)
                    .unwrap_or(0)
            });
        let next = if up {
            if current == 0 {
                enabled.len() - 1
            } else {
                current - 1
            }
        } else if current + 1 >= enabled.len() {
            0
        } else {
            current + 1
        };
        let choice = enabled[next];
        if let Some(plan) = self.plan_mut()
            && let Some(dialog) = plan.dialog.as_mut()
        {
            dialog.selected = choice;
        }
    }

    pub(super) fn plan_key(
        &mut self,
        key: KeyEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if key.kind != crossterm::event::KeyEventKind::Press {
            return Ok(());
        }
        if let Some(digit) = plain_plan_digit(key) {
            return self.plan_digit(digit, tx);
        }
        if key.code == KeyCode::Char('c')
            && key.modifiers == KeyModifiers::CONTROL
            && !self
                .codex_session_transcript_selection
                .as_ref()
                .is_some_and(|s| Some(s.tab_id) == self.active_pane_tab_id() && s.has_selection())
        {
            self.pending_plan_choice = None;
            return self.confirm_plan_choice(PlanChoice::Copy, tx);
        }
        let warning = self.current_plan().is_some_and(|plan| plan.missing > 0);
        match key.code {
            KeyCode::Esc if warning => {
                self.pending_plan_choice = None;
                self.open_plan();
            }
            KeyCode::Esc => {
                self.pending_plan_choice = None;
                if let Some(plan) = self.plan_mut() {
                    plan.dialog = None;
                }
            }
            KeyCode::Up | KeyCode::Down => {
                self.pending_plan_choice = None;
                self.move_plan_selection(key.code == KeyCode::Up);
            }
            KeyCode::Home | KeyCode::End | KeyCode::PageUp | KeyCode::PageDown => {
                self.pending_plan_choice = None;
                self.handle_codex_session_tab_key(key);
            }
            KeyCode::Char('c' | 'a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.pending_plan_choice = None;
                self.handle_codex_session_tab_key(key);
            }
            KeyCode::Enter => {
                self.pending_plan_choice = None;
                if let Some(choice) = self.selected_plan_choice() {
                    self.confirm_plan_choice(choice, tx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn plan_digit(&mut self, digit: usize, tx: &mpsc::UnboundedSender<TuiMessage>) -> Result<()> {
        if !self.plan_visible() {
            return Ok(());
        }
        let Some(origin) = self.focused_plan_origin() else {
            return Ok(());
        };
        if let Some(pending) = &self.pending_plan_choice
            && pending.origin != origin
        {
            return Ok(());
        }
        let ask = self.focused_ask().is_some();
        let blocked = self.plan_blocked();
        let Some(rows) = self.current_plan().map(|plan| plan.rows(ask, blocked)) else {
            return Ok(());
        };
        let Some(row) = rows.into_iter().find(|row| row.number == digit) else {
            return Ok(());
        };
        if !row.enabled {
            return Ok(());
        }
        let selected = self.selected_plan_choice();
        if selected == Some(row.choice) {
            self.pending_plan_choice = None;
            return self.confirm_plan_choice(row.choice, tx);
        }
        if let Some(plan) = self.plan_mut()
            && let Some(dialog) = plan.dialog.as_mut()
        {
            dialog.selected = row.choice;
        }
        let mut deadline = Instant::now() + PLAN_CHOICE_ACTIVATION_DELAY;
        if let Some(previous) = self.pending_plan_choice.as_ref()
            && deadline <= previous.deadline
        {
            deadline = previous.deadline + Duration::from_nanos(1);
        }
        self.pending_plan_choice = Some(PendingPlanChoice {
            origin,
            choice: row.choice,
            deadline,
        });
        Ok(())
    }

    pub(in crate::tui) fn pending_plan_choice_deadline(&self) -> Option<Instant> {
        self.pending_plan_choice
            .as_ref()
            .filter(|_| !self.tree.open)
            .map(|pending| pending.deadline)
    }

    #[allow(dead_code)]
    pub(in crate::tui) fn pending_plan_activation_deadline(&self) -> Option<Instant> {
        self.pending_plan_choice_deadline()
    }

    pub(in crate::tui) fn service_pending_plan_choice(
        &mut self,
        now: Instant,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<bool> {
        let Some(pending) = self.pending_plan_choice.as_ref() else {
            return Ok(false);
        };
        if self.tree.open || now < pending.deadline {
            return Ok(false);
        }
        let pending = self
            .pending_plan_choice
            .take()
            .expect("pending plan choice");
        let foreground = self.plan_visible() && self.focused_plan_origin() == Some(pending.origin);
        self.perform_plan_choice(pending.origin, pending.choice, foreground, None, app_tx)?;
        Ok(true)
    }

    #[allow(dead_code)]
    pub(in crate::tui) fn service_pending_plan_activation(
        &mut self,
        now: Instant,
        app_tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<bool> {
        self.service_pending_plan_choice(now, app_tx)
    }

    pub(super) fn plan_mouse(
        &mut self,
        mouse: MouseEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<bool> {
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            || !self.plan_overlay_allowed()
        {
            return Ok(false);
        }
        let point = (mouse.column, mouse.row).into();
        if self.plan_visible() {
            let Some((actions, offset)) = self
                .current_plan()
                .and_then(|p| p.dialog.as_ref())
                .map(|d| (d.actions, d.offset))
            else {
                return Ok(false);
            };
            if actions.contains(point) {
                let ask = self.focused_ask().is_some();
                let blocked = self.plan_blocked();
                let row = self.current_plan().and_then(|plan| {
                    let index = offset + usize::from(mouse.row - actions.y);
                    plan.rows(ask, blocked).get(index).copied()
                });
                if let Some(row) = row {
                    self.pending_plan_choice = None;
                    if row.enabled {
                        self.confirm_plan_choice(row.choice, tx)?;
                    }
                }
                return Ok(true);
            }
        } else if let Some((id, generation, area)) = self.layout.plan_ready_hit
            && area.contains(point)
            && self.active_pane_tab_id() == Some(id)
            && self
                .current_plan()
                .is_some_and(|p| p.generation == generation)
        {
            self.open_plan();
            return Ok(true);
        }
        Ok(false)
    }

    fn confirm_plan_choice(
        &mut self,
        choice: PlanChoice,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.plan_visible() {
            return Ok(());
        }
        let Some(origin) = self.focused_plan_origin() else {
            return Ok(());
        };
        if matches!(
            choice,
            PlanChoice::ImplementCurrent
                | PlanChoice::ImplementClear
                | PlanChoice::ContinueWithoutAttachments
        ) && let Some(dialog) = self.plan_mut().and_then(|plan| plan.dialog.as_mut())
        {
            dialog.selected = choice;
        }
        self.perform_plan_choice(origin, choice, true, None, tx)
    }

    pub(in crate::tui) fn perform_plan_choice(
        &mut self,
        origin: PlanOrigin,
        choice: PlanChoice,
        foreground: bool,
        confirmation: Option<opencode::Confirmation<'_>>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(snapshot) = self.resolve_plan_origin(origin).filter(|s| {
            s.rows()
                .iter()
                .any(|row| row.choice == choice && row.enabled)
        }) else {
            if confirmation.is_some() {
                self.error_message =
                    Some("Plan changed or is unavailable. Reopen the proposal and retry.".into());
            }
            return Ok(());
        };
        if confirmation.is_some() {
            let tab = self
                .codex_session_tab_ref_by_id(origin.tab_id)
                .context("Plan tab closed")?;
            anyhow::ensure!(
                tab.harness == InteractiveHarness::OpenCode
                    && !snapshot.blocked
                    && !tab.transcript_only
                    && !tab.awaiting_validation(),
                "Plan changed. Reopen the proposal and retry."
            );
            chat_tree::check_launch(&self.state_dir, origin.session_id, &tab.cwd)?;
        }
        let foreground = foreground && self.focused_plan_origin() == Some(origin);
        let implementation = PlanImplementation {
            origin,
            choice,
            foreground,
            confirmation,
        };
        if snapshot.missing > 0 {
            match choice {
                PlanChoice::ContinueWithoutAttachments => {
                    self.start_ask_implementation(implementation, tx);
                }
                PlanChoice::CancelWarning => {
                    if foreground {
                        self.open_plan();
                    } else {
                        self.cancel_plan_warning_in_background(origin);
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        match choice {
            PlanChoice::ImplementCurrent | PlanChoice::ImplementClear => {
                if snapshot.ask.is_some() && (snapshot.task.is_some() || snapshot.chat.is_some()) {
                    return Ok(());
                }
                if snapshot.blocked || !self.ensure_workspace_owner("implement plan") {
                    return Ok(());
                }
                if snapshot.ask.is_some() {
                    self.start_ask_implementation(implementation, tx);
                } else {
                    self.start_standalone_implementation(implementation, tx)?;
                }
            }
            PlanChoice::AddDetails => {
                if let Some(plan) = self.plan_proposal_mut(origin) {
                    plan.dialog = None;
                }
                if foreground {
                    self.focus_pane = FocusPane::Composer;
                    self.composer.focus = ComposerFocus::Prompt;
                    self.composer.reset_caret_blink();
                }
            }
            PlanChoice::Copy => match set_clipboard_text(&snapshot.text) {
                Ok(()) => {
                    self.error_message = None;
                    self.status_message = Some("Copied plan".into());
                }
                Err(error) => {
                    self.error_message = Some(format!("clipboard unavailable: {error:#}"))
                }
            },
            PlanChoice::Destination => {
                self.execute_plan_destination(origin, foreground, tx)?;
            }
            PlanChoice::ContinueWithoutAttachments | PlanChoice::CancelWarning => {}
        }
        Ok(())
    }

    fn cancel_plan_warning_in_background(&mut self, origin: PlanOrigin) {
        let Some(snapshot) = self.resolve_plan_origin(origin) else {
            return;
        };
        let context_percent = self
            .codex_session_tab_ref_by_id(origin.tab_id)
            .and_then(|tab| tab.progress.context?.percent());
        let selected = if snapshot.blocked {
            PlanChoice::AddDetails
        } else if snapshot.ask.is_some() {
            PlanChoice::Destination
        } else if context_percent.is_some_and(|percent| percent >= CLEAR_SESSION_CONTEXT_PERCENT) {
            PlanChoice::ImplementClear
        } else {
            PlanChoice::ImplementCurrent
        };
        if let Some(plan) = self.plan_proposal_mut(origin) {
            plan.shown = true;
            plan.missing = 0;
            plan.dialog = Some(PlanDialog {
                selected,
                actions: Rect::default(),
                offset: 0,
            });
        }
    }

    fn set_origin_plan_warning(&mut self, origin: PlanOrigin, missing: usize) {
        if let Some(plan) = self.plan_proposal_mut(origin) {
            plan.missing = missing;
            match plan.dialog.as_mut() {
                Some(dialog) => dialog.selected = PlanChoice::CancelWarning,
                None => {
                    plan.dialog = Some(PlanDialog {
                        selected: PlanChoice::CancelWarning,
                        actions: Rect::default(),
                        offset: 0,
                    });
                }
            }
        }
    }

    fn execute_plan_destination(
        &mut self,
        origin: PlanOrigin,
        foreground: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let Some(snapshot) = self.resolve_plan_origin(origin) else {
            return Ok(());
        };
        if let Some((tab, session)) = snapshot.chat {
            if foreground {
                if self.tabs.iter().any(|t| t.id == tab) {
                    self.activate_tab_by_id(tab);
                } else {
                    self.open_interactive_session_card(session);
                }
            } else {
                self.prepare_plan_chat_destination_in_background(tab, session);
            }
            return Ok(());
        }
        let id = match snapshot.task {
            Some(id) => id,
            None => {
                if snapshot.blocked || !self.ensure_workspace_owner("send plan") {
                    return Ok(());
                }
                match self.import_proposal_for(origin) {
                    Ok(id) => {
                        self.error_message = None;
                        if let Some(plan) = self.plan_proposal_mut(origin) {
                            plan.task = Some(id);
                        }
                        let selection = self.selected_task_card;
                        let had_confirmation = self.confirmation.is_some();
                        self.refresh_tasks();
                        self.try_start_queued_tasks(tx);
                        if !foreground {
                            self.selected_task_card = selection;
                            if !had_confirmation {
                                self.confirmation = None;
                            }
                        }
                        id
                    }
                    Err(error) => {
                        self.error_message = Some(format!("Cannot send plan: {error:#}"));
                        return Ok(());
                    }
                }
            }
        };
        if foreground {
            self.open_existing_dashboard_or_create();
            self.selected_task_card = Some(
                self.active_task_key_for_task_id(id)
                    .map_or(TaskCardSelection::Recent(id), TaskCardSelection::Active),
            );
        }
        Ok(())
    }

    fn prepare_plan_chat_destination_in_background(&mut self, tab_id: u64, session: Uuid) {
        if self.tab_by_id(tab_id).is_some_and(|tab| {
            matches!(&tab.kind, MainTabKind::CodexSession(chat) if chat.session_id == session)
        }) {
            self.reinsert_plan_destination_tab(tab_id);
            return;
        }
        self.open_interactive_session_card_in_background(session);
    }

    fn reinsert_plan_destination_tab(&mut self, tab_id: u64) {
        if self.pane_tree.pane_for_tab(tab_id).is_some() {
            return;
        }
        if let Some(pane_id) = self.background_tab_pane_id() {
            let _ = self.pane_tree.insert_tab_background(pane_id, tab_id);
        }
    }

    fn start_ask_implementation(
        &mut self,
        plan: PlanImplementation<'_>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        let origin = plan.origin;
        let foreground = plan.foreground;
        let include_context = plan.choice != PlanChoice::ImplementClear;
        let confirmed = plan.choice == PlanChoice::ContinueWithoutAttachments;
        if !self.ensure_workspace_owner("implement plan") {
            return;
        }
        let Some(snapshot) = self.resolve_plan_origin(origin) else {
            return;
        };
        let Some(ask_key) = snapshot.ask else {
            return;
        };
        let Some(tab) = self.codex_session_tab_ref_by_id(origin.tab_id) else {
            return;
        };
        let cwd = tab.cwd.clone();
        let harness = tab.harness;
        let state_dir = tab.state_dir.clone();
        let acp_images_disabled = tab
            .acp_settings
            .as_ref()
            .is_some_and(|settings| settings.images == Some(false));
        let Some(origin_composer) = self.chat_input(origin.session_id).cloned() else {
            return;
        };
        let mut target = origin_composer.active_target_config();
        target.effort = self
            .interactive_sessions
            .iter()
            .find(|record| record.id == origin.session_id)
            .and_then(|record| record.composer_settings.as_ref()?.1.effort.clone());
        if harness == InteractiveHarness::Codex && target.codex_service_tier.is_none() {
            target.codex_service_tier = Some(self.composer_role_speed_for(tab.ask_role));
        }
        let mut context = if include_context {
            match ask_key.implementation_context(
                &state_dir,
                origin.session_id,
                origin.generation,
                &snapshot.text,
            ) {
                Ok(context) => context,
                Err(error) => {
                    self.error_message = Some(format!("Cannot prepare implementation: {error:#}"));
                    return;
                }
            }
        } else {
            AskImplementation::default()
        };
        if self
            .model_catalog
            .validate_image_input(harness.harness_kind(), target.model.as_deref())
            .is_err()
            || acp_images_disabled
        {
            context.missing += context.images.len();
            context.images.clear();
        }
        if context.missing > 0 && (!confirmed || context.missing > snapshot.missing) {
            self.set_origin_plan_warning(origin, context.missing);
            return;
        }
        let mut display = format!("Implement the following plan\n\n{}", snapshot.text);
        let prompt = if include_context {
            let prompt = format!(
                "{display}\n\nBackground from a read-only Ask conversation\n{}",
                context.background
            );
            display.push_str(&format!("\n\nIncludes the original Ask question and answer and {} exchanges. {} older exchanges omitted.",
                context.exchanges, context.omitted));
            prompt
        } else {
            display.clone()
        };
        let mut config = origin_composer.config();
        config.mode = ComposerMode::Interactive;
        config.interactive_harness = harness;
        let mut composer = ComposerState::from_config_with_history(config, Vec::new());
        composer.interactive_preset = InteractivePreset::Default;
        composer.chat_approval = origin_composer.chat_approval;
        composer.opencode_approval = origin_composer.opencode_approval;
        composer.implementation_target = Some((harness, target.clone()));
        *composer.active_target_config_mut() = target;
        if include_context {
            composer.ask_implementation = Some((display.clone(), prompt.clone()));
        }
        composer.set_prompt(display.clone());
        composer.image_attachments = context.images;
        composer.text_files = context.files;
        let options = match self.build_plan_implementation_options(
            plan,
            &cwd,
            &mut composer,
            &display,
            &prompt,
        ) {
            Ok(Some(options)) => options,
            Ok(None) => return,
            Err(error) => {
                self.error_message = Some(format!("Cannot start implementation: {error:#}"));
                return;
            }
        };
        let id = self.next_tab_id;
        let draft = self.new_chat_draft(id, harness, cwd);
        let draft_session_id = draft.session_id;
        if foreground {
            self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(draft)));
        } else {
            self.push_tab_with_id_background(id, MainTabKind::CodexSession(Box::new(draft)));
        }
        if !self.launch_background_implementation_draft(id, composer, options, foreground, None, tx)
        {
            self.discard_background_draft_tab(id);
            self.error_message
                .get_or_insert_with(|| "Cannot start implementation".into());
            return;
        }
        let session_id = self
            .codex_session_tab_ref_by_id(id)
            .map_or(draft_session_id, |tab| tab.session_id);
        if let Some(plan) = self.plan_proposal_mut(origin) {
            plan.chat = Some((id, session_id));
            if let Some(dialog) = plan.dialog.as_mut() {
                dialog.selected = PlanChoice::Destination;
                dialog.actions = Rect::default();
            }
            plan.missing = 0;
        }
    }

    pub(in crate::tui) fn discard_background_draft_tab(&mut self, tab_id: u64) {
        let Some(index) = self.tab_index_by_id(tab_id) else {
            return;
        };
        self.cleanup_removed_tab(tab_id, index);
        self.tabs.remove(index);
        self.remove_tab_from_panes(tab_id);
        self.sync_active_tab_index_from_pane();
    }

    fn start_standalone_implementation(
        &mut self,
        plan: PlanImplementation<'_>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        let origin = plan.origin;
        let foreground = plan.foreground;
        let clear = plan.choice == PlanChoice::ImplementClear;
        let Some(snapshot) = self.resolve_plan_origin(origin) else {
            return Ok(());
        };
        let Some(origin_composer) = self.chat_input(origin.session_id).cloned() else {
            return Ok(());
        };
        let Some(tab) = self.codex_session_tab_ref_by_id(origin.tab_id) else {
            return Ok(());
        };
        let harness = tab.harness;
        let clear = clear || harness == InteractiveHarness::Muse;
        let mut target = self.effective_composer_target_config_with(
            &origin_composer,
            harness,
            InteractivePreset::Plan,
            false,
            Some(tab),
        );
        // A displayed Plan agent is not an explicit implementation choice.
        target.agent_selection = origin_composer.active_target_config().agent_selection;
        if harness == InteractiveHarness::Codex {
            target.effort = origin_composer.active_target_config().effort;
            if target.codex_service_tier.is_none() {
                target.codex_service_tier = Some(self.composer_role_speed_for(
                    composer::interactive_preset_role(origin_composer.interactive_preset),
                ));
            }
        }
        if !clear {
            let cwd = tab.cwd.clone();
            let mut composer = origin_composer;
            composer.interactive_preset = InteractivePreset::Default;
            composer.implementation_target = Some((harness, target.clone()));
            *composer.active_target_config_mut() = target;
            let prompt = if harness == InteractiveHarness::Copilot {
                format!("Implement the following plan\n\n{}", snapshot.text)
            } else {
                "Implement the plan you just proposed.".to_owned()
            };
            composer.set_prompt(prompt.clone());
            let options = match self.build_plan_implementation_options(
                plan,
                &cwd,
                &mut composer,
                &prompt,
                &prompt,
            ) {
                Ok(Some(options)) => options,
                Ok(None) => return Ok(()),
                Err(error) => {
                    self.error_message = Some(format!("Cannot start implementation: {error:#}"));
                    return Ok(());
                }
            };
            if matches!(
                harness,
                InteractiveHarness::Antigravity | InteractiveHarness::Copilot
            ) && let Some(tab) = self.codex_session_tab_mut_by_id(origin.tab_id)
            {
                tab.acp_edits = composer.active_target_config().harness_options();
            }
            let submitted = self.submit_chat_turn(origin.tab_id, options, Some(&composer), tx);
            if submitted && self.error_message.is_none() {
                composer.clear_submitted_prompt_and_attachments();
                composer.slash_completion = None;
                composer.file_completion = None;
                composer.reset_caret_blink();
                if foreground {
                    self.reset_file_mention_candidate_refresh_session();
                }
                if let Some(state) = self.chat_input_mut(origin.session_id) {
                    *state = composer;
                }
                if foreground {
                    self.focus_pane = FocusPane::Composer;
                    self.composer.focus = ComposerFocus::Prompt;
                }
            }
            if !submitted {
                self.error_message = Some("Cannot start implementation in this session".into());
            }
            return Ok(());
        }
        let Some(origin_tab) = self.codex_session_tab_ref_by_id(origin.tab_id) else {
            return Ok(());
        };
        let cwd = origin_tab.cwd.clone();
        let acp_settings_present = origin_tab.acp_settings.is_some();
        let origin_loaded = self
            .chat_composer
            .as_ref()
            .is_some_and(|(id, _)| *id == origin.session_id);
        if self.pane_tree.pane_for_tab(origin.tab_id).is_none() {
            return Ok(());
        }
        let mut config = origin_composer.config();
        if harness.is_acp() && acp_settings_present {
            let effective = self.effective_composer_target_config_with(
                &origin_composer,
                harness,
                config.interactive_preset,
                false,
                Some(origin_tab),
            );
            let target_config = config.targets.entry(harness).or_default();
            target_config.model = effective.model;
            target_config.effort = effective.effort;
        }
        let mut fresh =
            ComposerState::from_config_with_history(config, origin_composer.prompt_history.clone());
        let mut recovery =
            ComposerState::from_config_with_history(origin_composer.config(), Vec::new());
        recovery.chat_approval = origin_composer.chat_approval;
        recovery.opencode_approval = origin_composer.opencode_approval;
        recovery.failed_inputs = origin_composer.failed_inputs.clone();
        if origin_loaded {
            fresh.focus = origin_composer.focus;
        }
        fresh.interactive_preset = InteractivePreset::Default;
        fresh.opencode_approval = origin_composer.opencode_approval;
        fresh.chat_approval = origin_composer.chat_approval;
        fresh.implementation_target = Some((harness, target.clone()));
        *fresh.active_target_config_mut() = target;
        let prompt = format!("Implement the following plan\n\n{}", snapshot.text);
        fresh.set_prompt(prompt.clone());
        let options = match self
            .build_plan_implementation_options(plan, &cwd, &mut fresh, &prompt, &prompt)
        {
            Ok(Some(options)) => options,
            Ok(None) => return Ok(()),
            Err(error) => {
                self.error_message = Some(format!("Cannot start implementation: {error:#}"));
                return Ok(());
            }
        };
        let new_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.max(new_id.saturating_add(1));
        let draft = self.new_chat_draft(new_id, harness, cwd);
        self.tabs.push(MainTab::new(
            new_id,
            MainTabKind::CodexSession(Box::new(draft)),
        ));
        self.error_message = None;
        self.status_message = None;
        if !self.launch_background_implementation_draft(
            new_id,
            fresh,
            options,
            origin_loaded,
            Some((origin, recovery)),
            tx,
        ) {
            self.discard_background_draft_tab(new_id);
            self.error_message
                .get_or_insert_with(|| "Cannot start implementation".into());
            return Ok(());
        }
        Ok(())
    }

    pub(in crate::tui) fn finish_plan_replacement(
        &mut self,
        origin: PlanOrigin,
        new_id: u64,
        recovery: ComposerState,
    ) {
        let Some(pane_id) = self.pane_tree.pane_for_tab(origin.tab_id) else {
            return;
        };
        let Some(origin_index) = self.tab_index_by_id(origin.tab_id) else {
            return;
        };
        let Some(replacement_index) = self.tab_index_by_id(new_id) else {
            return;
        };
        let replacement = self.tabs.remove(replacement_index);
        self.clear_codex_session_transcript_selection_for_tab(origin.tab_id);
        self.reset_file_mention_candidate_refresh_session();
        self.chat_drafts.insert(origin.session_id, recovery);
        if let Some(tab) = self.codex_session_tab_mut_by_id(origin.tab_id) {
            tab.detached_by_clear = true;
            tab.proposal = None;
            if let Some(pending) = tab.pending_first_send.as_mut() {
                pending.cleared = true;
            }
        }
        let _ = self.pane_tree.replace_tab(pane_id, origin.tab_id, new_id);
        let original = std::mem::replace(&mut self.tabs[origin_index], replacement);
        self.tabs.push(original);
        self.release_saved_chat(origin.tab_id);
    }

    pub(in crate::tui) fn bind_implementation_session(&mut self, id: u64, session: Uuid) {
        for tab in &mut self.tabs {
            if let MainTabKind::CodexSession(chat) = &mut tab.kind
                && let Some(plan) = &mut chat.proposal
                && let Some((destination, saved)) = &mut plan.chat
                && *destination == id
            {
                *saved = session;
            }
        }
    }

    fn import_proposal_for(&self, origin: PlanOrigin) -> Result<Uuid> {
        let tab = self
            .codex_session_tab_ref_by_id(origin.tab_id)
            .context("Missing planning chat")?;
        anyhow::ensure!(
            tab.session_id == origin.session_id && tab.turn_generation == origin.generation,
            "Stale proposal"
        );
        let proposal = tab.proposal.as_ref().context("Stale proposal")?;
        anyhow::ensure!(proposal.generation == origin.generation, "Stale proposal");
        let record = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == tab.session_id)
            .context("Missing planning history")?;
        anyhow::ensure!(
            record.cwd == tab.cwd
                && record.harness == tab.harness
                && record.ask.as_ref().map(|a| a.key) == tab.ask,
            "Chat identity changed"
        );
        let saved = tab
            .ask
            .map(|key| {
                key.load(&tab.state_dir)
                    .and_then(|r| r.context("Missing Ask history"))
            })
            .transpose()?;
        if let Some(saved) = &saved {
            anyhow::ensure!(
                saved.id == record.id && saved.cwd == tab.cwd && saved.harness == tab.harness,
                "Ask execution changed"
            );
        }
        let record = saved.as_ref().unwrap_or(record);
        let (mut input, import) =
            record.capture_plan(&tab.state_dir, proposal.generation, &proposal.text)?;
        if record.ask.is_none() {
            chat_tree::check_launch(&self.state_dir, record.id, &record.cwd)?;
            if let Some(original) = self.original_chat_directory(record.id) {
                input.target = original.to_owned();
            }
            anyhow::ensure!(
                !input
                    .target
                    .starts_with(self.state_dir.join(".forgra/worktrees/pool")),
                "Missing original checkout for this chat"
            );
        }
        let options = self.workflow_options(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID);
        TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real()).prepare_interactive_plan(
            &self.state_dir,
            input,
            options,
            import,
        )
    }
}
