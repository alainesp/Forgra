use super::*;

const CLEAR_SESSION_CONTEXT_PERCENT: u128 = 40;

#[derive(Debug, Clone)]
pub(in crate::tui) struct PlanProposal {
    generation: u64,
    text: String,
    shown: bool,
    task: Option<Uuid>,
    chat: Option<(u64, Uuid)>,
    missing: usize,
    dialog: Option<PlanDialog>,
}

#[derive(Debug, Clone)]
struct PlanDialog {
    selected: usize,
    actions: Rect,
    offset: usize,
}
impl PlanProposal {
    pub(in crate::tui) fn new(generation: u64, text: String) -> Self {
        Self {
            generation,
            text,
            shown: false,
            task: None,
            chat: None,
            missing: 0,
            dialog: None,
        }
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
            2
        } else if self.focused_ask().is_some() {
            4
        } else if self
            .focused_chat()
            .and_then(|tab| tab.progress.context?.percent())
            .is_some_and(|percent| percent >= CLEAR_SESSION_CONTEXT_PERCENT)
        {
            1
        } else {
            0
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
        self.current_visible_modal_dialog().is_none()
            && !self.non_footer_transient_overlay_open()
            && self.harness_limits_overlay.is_none()
            && self.recovery_picker.is_none()
            && self.onboarding.is_none()
            && self.pending_quit.is_none()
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
        let Some(plan) = self.plan_mut() else { return };
        let Some(dialog) = plan.dialog.as_mut() else {
            return;
        };
        let [header, actions] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(root);
        dialog.actions = actions;
        let warning = plan.missing > 0;
        let linked = ask && (plan.task.is_some() || plan.chat.is_some());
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
        if blocked
            && (dialog.selected < 2 || (dialog.selected == 4 && !linked && plan.task.is_none()))
        {
            dialog.selected = 2;
        }
        let suffix = context
            .map(|ctx| format!(" ({})", ctx.label()))
            .unwrap_or_default();
        let full_labels = [
            if ask {
                "Implement with Ask context"
            } else {
                "Implement in this session"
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
        let first = if linked || warning { 2 } else { 0 };
        let offset = first.max((dialog.selected + 1).saturating_sub(usize::from(actions.height)));
        dialog.offset = offset;
        let labels = if warning {
            [
                "",
                "",
                "Continue without affected attachments",
                "Cancel",
                "",
            ]
        } else {
            [current, clear, "Add additional details", "Copy plan", send]
        };
        let rows = labels
            .into_iter()
            .enumerate()
            .skip(offset)
            .filter(|(_, label)| !label.is_empty())
            .map(|(i, label)| {
                let selected = dialog.selected == i;
                let style = if selected {
                    palette.composer_accent_style()
                } else if blocked && (i < 2 || (i == 4 && !linked && plan.task.is_none())) {
                    palette.muted_style()
                } else {
                    Style::default()
                };
                let marker = if selected {
                    if ascii { ">" } else { "❯" }
                } else {
                    " "
                };
                let mut line = Line::styled(format!("{marker} {}. {label}", i + 1 - first), style);
                if i == 0
                    && let Some(ctx) = context
                {
                    let color = if blocked {
                        style
                    } else {
                        ctx.style(style, palette)
                    };
                    line.push_span(Span::styled(suffix.as_str(), color));
                }
                line
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(rows), actions);
        self.set_cursor_target(None);
    }

    pub(super) fn plan_key(
        &mut self,
        key: KeyEvent,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if key.kind != crossterm::event::KeyEventKind::Press {
            return Ok(());
        }
        if key.code == KeyCode::Char('c')
            && key.modifiers == KeyModifiers::CONTROL
            && !self
                .codex_session_transcript_selection
                .as_ref()
                .is_some_and(|s| Some(s.tab_id) == self.active_pane_tab_id() && s.has_selection())
        {
            return self.confirm_plan(3, tx);
        }
        let blocked = self.plan_blocked();
        let ask = self.focused_ask().is_some();
        let Some(plan) = self.plan_mut() else {
            return Ok(());
        };
        let Some(d) = &mut plan.dialog else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc if plan.missing > 0 => self.open_plan(),
            KeyCode::Esc => plan.dialog = None,
            KeyCode::Up | KeyCode::Down => {
                let linked = ask && (plan.task.is_some() || plan.chat.is_some());
                let first = if blocked || linked || plan.missing > 0 {
                    2
                } else {
                    0
                };
                let last = if plan.missing > 0 || (blocked && !linked && plan.task.is_none()) {
                    3
                } else {
                    4
                };
                d.selected = match key.code {
                    KeyCode::Up if d.selected <= first => last,
                    KeyCode::Up => d.selected - 1,
                    _ if d.selected >= last => first,
                    _ => d.selected + 1,
                };
            }
            KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Char('c' | 'a') => self.handle_codex_session_tab_key(key),
            KeyCode::Enter => {
                let choice = d.selected;
                self.confirm_plan(choice, tx)?;
            }
            _ => {}
        }
        Ok(())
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
            if let Some((actions, offset)) = self
                .current_plan()
                .and_then(|p| p.dialog.as_ref())
                .map(|d| (d.actions, d.offset))
                && actions.contains(point)
            {
                self.confirm_plan(offset + usize::from(mouse.row - actions.y), tx)?;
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
    fn confirm_plan(
        &mut self,
        choice: usize,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<()> {
        if !self.plan_visible() {
            return Ok(());
        }
        let ask = self.focused_ask();
        let plan = self.current_plan().unwrap();
        if plan.missing > 0 {
            match choice {
                2 if !self.plan_blocked() => self.start_ask_implementation(true, true, tx),
                3 => self.open_plan(),
                _ => {}
            }
            return Ok(());
        }
        if ask.is_some() && (plan.chat.is_some() || plan.task.is_some()) && choice < 2 {
            return Ok(());
        }
        if choice == 3 {
            match set_clipboard_text(&self.current_plan().unwrap().text) {
                Ok(()) => {
                    self.error_message = None;
                    self.status_message = Some("Copied plan".into());
                }
                Err(error) => {
                    self.error_message = Some(format!("clipboard unavailable: {error:#}"))
                }
            }
            return Ok(());
        }
        if choice == 4 {
            if let Some((tab, session)) = plan.chat {
                if self.tabs.iter().any(|t| t.id == tab) {
                    self.activate_tab_by_id(tab);
                } else {
                    self.open_interactive_session_card(session);
                }
                return Ok(());
            }
            let existing = plan.task;
            let id = match existing {
                Some(id) => id,
                None if self.plan_blocked() || !self.ensure_workspace_owner("send plan") => {
                    return Ok(());
                }
                None => match self.import_proposal() {
                    Ok(id) => {
                        self.error_message = None;
                        self.plan_mut().unwrap().task = Some(id);
                        self.refresh_tasks();
                        self.try_start_queued_tasks(tx);
                        id
                    }
                    Err(error) => {
                        self.error_message = Some(format!("Cannot send plan: {error:#}"));
                        return Ok(());
                    }
                },
            };
            self.open_existing_dashboard_or_create();
            self.selected_task_card = Some(
                self.active_task_key_for_task_id(id)
                    .map_or(TaskCardSelection::Recent(id), TaskCardSelection::Active),
            );
            return Ok(());
        }
        if choice > 4 {
            return Ok(());
        }
        if choice == 2 {
            self.plan_mut().unwrap().dialog = None;
            self.focus_pane = FocusPane::Composer;
            self.composer.focus = ComposerFocus::Prompt;
            self.composer.reset_caret_blink();
            return Ok(());
        }
        if self.plan_blocked() || !self.ensure_workspace_owner("implement plan") {
            return Ok(());
        }
        if ask.is_some() {
            self.start_ask_implementation(choice == 0, false, tx);
            return Ok(());
        }
        let harness = self.composer.interactive_harness;
        let mut target = self.effective_composer_target_config(harness, InteractivePreset::Plan);
        if harness == InteractiveHarness::Codex {
            target.effort = self.composer.active_target_config().effort;
            if target.codex_service_tier.is_none() {
                target.codex_service_tier = Some(self.composer_role_speed());
            }
        }
        let id = self.active_pane_tab_id().unwrap();
        let tab = self.codex_session_tab_mut_by_id(id).unwrap();
        let plan = tab.proposal.take().unwrap();
        let prompt = if choice == 1 {
            self.clear_chat_in_place();
            format!("Implement the following plan\n\n{}", plan.text)
        } else {
            if harness == InteractiveHarness::Antigravity {
                tab.acp_edits = target.harness_options();
            }
            "Implement the plan you just proposed.".into()
        };
        self.composer.interactive_preset = InteractivePreset::Default;
        self.composer.implementation_target = Some((harness, target.clone()));
        *self.composer.active_target_config_mut() = target;
        self.composer.set_prompt(prompt.clone());
        self.focus_pane = FocusPane::Composer;
        self.composer.focus = ComposerFocus::Prompt;
        self.submit_interactive_launch(None, &prompt, tx, SubmissionIntent::Automatic)
    }
}

impl TuiApp {
    fn start_ask_implementation(
        &mut self,
        include_context: bool,
        confirmed: bool,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) {
        if !self.ensure_workspace_owner("implement plan") {
            return;
        }
        let tab = self.focused_chat().unwrap();
        let key = tab.ask.unwrap();
        let cwd = tab.cwd.clone();
        let harness = tab.harness;
        let plan = self.current_plan().unwrap();
        let mut target = self.composer.active_target_config();
        target.effort = self
            .interactive_sessions
            .iter()
            .find(|r| r.id == tab.session_id)
            .and_then(|r| r.composer_settings.as_ref()?.1.effort.clone());
        if harness == InteractiveHarness::Codex && target.codex_service_tier.is_none() {
            target.codex_service_tier = Some(self.composer_role_speed());
        }
        let mut context = if include_context {
            match key.implementation_context(
                &tab.state_dir,
                tab.session_id,
                plan.generation,
                &plan.text,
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
            || tab
                .acp_settings
                .as_ref()
                .is_some_and(|s| s.images == Some(false))
        {
            context.missing += context.images.len();
            context.images.clear();
        }
        if context.missing > 0 && (!confirmed || context.missing > plan.missing) {
            let plan = self.plan_mut().unwrap();
            plan.missing = context.missing;
            plan.dialog.as_mut().unwrap().selected = 3;
            return;
        }
        let mut display = format!("Implement the following plan\n\n{}", plan.text);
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
        let id = self.next_tab_id;
        let draft = self.new_chat_draft(id, harness, cwd);
        let plan = self.plan_mut().unwrap();
        plan.chat = Some((id, draft.session_id));
        if let Some(dialog) = plan.dialog.as_mut() {
            dialog.selected = 4;
            dialog.actions = Rect::default();
        }
        plan.missing = 0;
        self.push_tab_with_id_dashboard_pane(id, MainTabKind::CodexSession(Box::new(draft)));
        self.composer.interactive_preset = InteractivePreset::Default;
        self.composer.implementation_target = Some((harness, target.clone()));
        *self.composer.active_target_config_mut() = target;
        if include_context {
            self.composer.ask_implementation = Some((display.clone(), prompt));
        }
        self.composer.set_prompt(display.clone());
        self.composer.image_attachments = context.images;
        self.composer.text_files = context.files;
        self.focus_pane = FocusPane::Composer;
        self.composer.focus = ComposerFocus::Prompt;
        if let Err(error) =
            self.submit_interactive_launch(None, &display, tx, SubmissionIntent::Automatic)
        {
            self.error_message = Some(format!("Cannot start implementation: {error:#}"));
        }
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

    fn import_proposal(&self) -> Result<Uuid> {
        let tab = self.focused_chat().context("Missing planning chat")?;
        let proposal = self.current_plan().context("Stale proposal")?;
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
        let (input, import) =
            record.capture_plan(&tab.state_dir, proposal.generation, &proposal.text)?;
        let options = self.workflow_options(crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID);
        TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real()).prepare_interactive_plan(
            &self.state_dir,
            input,
            options,
            import,
        )
    }
}
