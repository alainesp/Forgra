use super::*;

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
    scroll: usize,
    max: usize,
    page: usize,
    actions: Rect,
    preview: Option<Box<PlanPreview>>,
}

#[derive(Debug, Clone)]
struct PlanPreview {
    width: u16,
    palette: ThemePalette,
    ascii: bool,
    lines: Vec<Line<'static>>,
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
        if let Some(plan) = self.plan_mut() {
            plan.shown = true;
            plan.dialog = Some(PlanDialog {
                selected: 2,
                scroll: 0,
                max: 0,
                page: 1,
                actions: Rect::default(),
                preview: None,
            });
        }
    }

    fn plan_overlay_allowed(&self) -> bool {
        !self.non_footer_transient_overlay_open()
            && self.harness_limits_overlay.is_none()
            && self.recovery_picker.is_none()
            && self.onboarding.is_none()
            && self.pending_quit.is_none()
    }

    pub(super) fn plan_visible(&self) -> bool {
        self.current_plan().is_some_and(|p| p.dialog.is_some()) && self.plan_overlay_allowed()
    }

    pub(super) fn render_plan(&mut self, frame: &mut Frame<'_>, root: Rect) {
        if !self.plan_overlay_allowed() {
            return;
        }
        let blocked = self.plan_blocked();
        if self.focus_pane != FocusPane::Side
            && !blocked
            && self.current_plan().is_some_and(|p| !p.shown)
        {
            self.open_plan();
        }
        let palette = self.palette;
        let ascii = self.icon_mode == IconMode::Ascii;
        let Some(plan) = self.plan_mut() else { return };
        let Some(dialog) = plan.dialog.as_mut() else {
            return;
        };
        let popup = centered_rect(
            root.width.min(96),
            root.height.saturating_sub(4).max(10).min(root.height),
            root,
        );
        let block = panel_block("Implement this plan?", palette);
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let footer_height = u16::from(inner.height >= 4);
        let [body, actions, footer] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(3),
            Constraint::Length(footer_height),
        ])
        .areas(inner);
        dialog.actions = actions;
        dialog.page = usize::from(body.height).max(1);
        if dialog.preview.as_ref().is_none_or(|preview| {
            preview.width != body.width || preview.palette != palette || preview.ascii != ascii
        }) {
            let text = markdown_preview_text(
                &plan.text.lines().map(str::to_owned).collect::<Vec<_>>(),
                palette,
                MarkdownPreviewOptions {
                    max_width: Some(body.width.max(1) as usize),
                    ascii,
                    ..Default::default()
                },
            );
            dialog.preview = Some(Box::new(PlanPreview {
                width: body.width,
                palette,
                ascii,
                lines: crate::tui::shared::soft_wrap_text(&text, body.width.max(1)).lines,
            }));
        }
        let lines = &dialog.preview.as_ref().unwrap().lines;
        dialog.max = lines.len().saturating_sub(dialog.page);
        dialog.scroll = dialog.scroll.min(dialog.max);
        let visible = &lines[dialog.scroll..(dialog.scroll + dialog.page).min(lines.len())];
        frame.render_widget(Paragraph::new(visible.to_vec()), body);
        if blocked {
            dialog.selected = 2;
        }
        let rows = [
            "Implement in this session",
            "Implement in a clear session",
            "Add additional details",
        ]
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
            Line::styled(format!(" {marker}{}. {label}", i + 1), style)
        })
        .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(rows), actions);
        let hint = if blocked {
            "Clear draft to implement | Esc Dismiss"
        } else if ascii {
            "Up/Down Select  Enter Confirm  Esc Dismiss  PgUp/PgDn Scroll"
        } else {
            "↑↓ Select  Enter Confirm  Esc Dismiss  PgUp/PgDn Scroll"
        };
        frame.render_widget(Paragraph::new(hint).style(palette.muted_style()), footer);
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
            KeyCode::Home => d.scroll = 0,
            KeyCode::End => d.scroll = d.max,
            KeyCode::PageUp => d.scroll = d.scroll.saturating_sub(d.page),
            KeyCode::PageDown => d.scroll = (d.scroll + d.page).min(d.max),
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
    ) -> Result<()> {
        let Some(d) = self.plan_mut().and_then(|p| p.dialog.as_mut()) else {
            return Ok(());
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => d.scroll = d.scroll.saturating_sub(3),
            MouseEventKind::ScrollDown => d.scroll = (d.scroll + 3).min(d.max),
            MouseEventKind::Down(MouseButton::Left)
                if d.actions.contains((mouse.column, mouse.row).into()) =>
            {
                let choice = usize::from(mouse.row - d.actions.y);
                self.confirm_plan(choice, tx)?;
            }
            _ => {}
        }
        Ok(())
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
        if harness == InteractiveHarness::Codex && target.codex_service_tier.is_none() {
            target.codex_service_tier = Some(self.composer_role_speed());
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
