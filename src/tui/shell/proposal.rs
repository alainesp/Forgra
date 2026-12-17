use super::*;

const CLEAR_SESSION_CONTEXT_PERCENT: u128 = 40;

#[derive(Debug, Clone)]
pub(in crate::tui) struct PlanProposal {
    generation: u64,
    text: String,
    shown: bool,
    dialog: Option<PlanDialog>,
}

#[derive(Debug, Clone)]
struct PlanDialog {
    selected: usize,
    actions: Rect,
}
impl PlanProposal {
    pub(in crate::tui) fn new(generation: u64, text: String) -> Self {
        Self {
            generation,
            text,
            shown: false,
            dialog: None,
        }
    }
}

impl TuiApp {
    fn current_plan(&self) -> Option<&PlanProposal> {
        let tab = self.focused_chat()?;
        let plan = tab.proposal.as_ref()?;
        (tab.turn_generation == plan.generation
            && tab.ask.is_none()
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
            plan.dialog = Some(PlanDialog {
                selected,
                actions: Rect::default(),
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
            && !blocked
            && self.focused_chat().is_some_and(|tab| tab.follow_tail)
            && self.current_plan().is_some_and(|p| !p.shown)
        {
            self.open_plan();
        }
    }
    pub(in crate::tui) fn render_plan(&mut self, frame: &mut Frame<'_>, root: Rect) {
        self.clear_composer_layout_hits();
        let blocked = self.plan_blocked();
        let context = self.focused_chat().and_then(|tab| tab.progress.context);
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let Some(plan) = self.plan_mut() else { return };
        let Some(dialog) = plan.dialog.as_mut() else {
            return;
        };
        let [header, actions] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(root);
        dialog.actions = actions;
        let title = "Implement this plan?";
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
        if blocked {
            dialog.selected = 2;
        }
        let suffix = context
            .map(|ctx| format!(" ({})", ctx.label()))
            .unwrap_or_default();
        let full_labels = ["Implement in this session", "Implement in a clear session"];
        let required = display_width(full_labels[1])
            .max(display_width(full_labels[0]) + display_width(&suffix));
        let [current, clear] = if display_width("❯ 1. ") + required <= usize::from(actions.width)
        {
            full_labels
        } else {
            ["This session", "Clear session"]
        };
        let rows = [current, clear, "Add additional details"]
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                let selected = dialog.selected == i;
                let style = if selected {
                    palette.composer_accent_style()
                } else if blocked {
                    palette.muted_style()
                } else {
                    Style::default()
                };
                let marker = if selected {
                    if ascii { ">" } else { "❯" }
                } else {
                    " "
                };
                let mut line = Line::styled(format!("{marker} {}. {label}", i + 1), style);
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
        let blocked = self.plan_blocked();
        let Some(plan) = self.plan_mut() else {
            return Ok(());
        };
        let Some(d) = &mut plan.dialog else {
            return Ok(());
        };
        match key.code {
            KeyCode::Esc => plan.dialog = None,
            KeyCode::Up if !blocked => d.selected = (d.selected + 2) % 3,
            KeyCode::Down if !blocked => d.selected = (d.selected + 1) % 3,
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
            if let Some(actions) = self
                .current_plan()
                .and_then(|p| p.dialog.as_ref())
                .map(|d| d.actions)
                && actions.contains(point)
            {
                self.confirm_plan(usize::from(mouse.row - actions.y), tx)?;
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
