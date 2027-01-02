use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptModalButtonAction {
    SaveAnyway,
    SaveAndContinue,
    SaveAnywayAndContinue,
    Discard,
    ResetCurrent,
    ResetGroup,
    ResetAll,
    Cancel,
}

#[derive(Debug, Clone, Copy)]
struct PromptModalButtonSpec {
    label: &'static str,
    compact_label: &'static str,
    action: PromptModalButtonAction,
    tone: PromptModalButtonTone,
}

#[derive(Debug, Clone, Copy)]
enum PromptModalButtonTone {
    Primary,
    Danger,
    Secondary,
}

impl PromptModalButtonSpec {
    fn semantic_style(self, palette: ThemePalette) -> Style {
        match self.tone {
            PromptModalButtonTone::Primary => primary_dialog_button_style(palette),
            PromptModalButtonTone::Danger => Style::default()
                .fg(palette.error)
                .add_modifier(Modifier::BOLD),
            PromptModalButtonTone::Secondary => palette.muted_style(),
        }
    }
}

fn modal_buttons(
    kind: &PromptConfirmationKind,
    owns_workspace: bool,
) -> Vec<PromptModalButtonSpec> {
    match kind {
        PromptConfirmationKind::ApplyWarnings { .. } => vec![
            PromptModalButtonSpec {
                label: "[ Save anyway ]",
                compact_label: "Save",
                action: PromptModalButtonAction::SaveAnyway,
                tone: PromptModalButtonTone::Primary,
            },
            PromptModalButtonSpec {
                label: "[ Cancel ]",
                compact_label: "Cancel",
                action: PromptModalButtonAction::Cancel,
                tone: PromptModalButtonTone::Secondary,
            },
        ],
        PromptConfirmationKind::ResetCurrent { .. } => vec![
            PromptModalButtonSpec {
                label: "[ Reset ]",
                compact_label: "Reset",
                action: PromptModalButtonAction::ResetCurrent,
                tone: PromptModalButtonTone::Danger,
            },
            PromptModalButtonSpec {
                label: "[ Cancel ]",
                compact_label: "Cancel",
                action: PromptModalButtonAction::Cancel,
                tone: PromptModalButtonTone::Secondary,
            },
        ],
        PromptConfirmationKind::ResetGroup { .. } => vec![
            PromptModalButtonSpec {
                label: "[ Reset group ]",
                compact_label: "Reset",
                action: PromptModalButtonAction::ResetGroup,
                tone: PromptModalButtonTone::Danger,
            },
            PromptModalButtonSpec {
                label: "[ Cancel ]",
                compact_label: "Cancel",
                action: PromptModalButtonAction::Cancel,
                tone: PromptModalButtonTone::Secondary,
            },
        ],
        PromptConfirmationKind::ResetAll { .. } => vec![
            PromptModalButtonSpec {
                label: "[ Reset all ]",
                compact_label: "Reset",
                action: PromptModalButtonAction::ResetAll,
                tone: PromptModalButtonTone::Danger,
            },
            PromptModalButtonSpec {
                label: "[ Cancel ]",
                compact_label: "Cancel",
                action: PromptModalButtonAction::Cancel,
                tone: PromptModalButtonTone::Secondary,
            },
        ],
        PromptConfirmationKind::UnsavedChanges { save_state, .. } => {
            let mut buttons = Vec::new();
            if owns_workspace {
                match save_state {
                    PromptUnsavedSaveState::Clean => buttons.push(PromptModalButtonSpec {
                        label: "[ Save & continue ]",
                        compact_label: "Save",
                        action: PromptModalButtonAction::SaveAndContinue,
                        tone: PromptModalButtonTone::Primary,
                    }),
                    PromptUnsavedSaveState::WithWarnings => buttons.push(PromptModalButtonSpec {
                        label: "[ Save anyway ]",
                        compact_label: "Save",
                        action: PromptModalButtonAction::SaveAnywayAndContinue,
                        tone: PromptModalButtonTone::Primary,
                    }),
                    PromptUnsavedSaveState::BlockedError
                    | PromptUnsavedSaveState::BlockedMixed
                    | PromptUnsavedSaveState::BlockedExternalConflict => {}
                }
            }
            buttons.push(PromptModalButtonSpec {
                label: "[ Discard ]",
                compact_label: "Discard",
                action: PromptModalButtonAction::Discard,
                tone: PromptModalButtonTone::Danger,
            });
            buttons.push(PromptModalButtonSpec {
                label: "[ Cancel ]",
                compact_label: "Cancel",
                action: PromptModalButtonAction::Cancel,
                tone: PromptModalButtonTone::Secondary,
            });
            buttons
        }
    }
}

fn modal_title_and_body(
    kind: &PromptConfirmationKind,
    palette: ThemePalette,
    icon_mode: IconMode,
) -> (&'static str, Vec<Line<'static>>) {
    let bullet = if icon_mode == IconMode::Ascii {
        "-"
    } else {
        "•"
    };
    match kind {
        PromptConfirmationKind::ApplyWarnings {
            warnings,
            mixed_members,
        } => {
            let title = if !mixed_members.is_empty() && !warnings.is_empty() {
                " Confirm Unify & Save "
            } else if !mixed_members.is_empty() {
                " Confirm Unify Shared Prompt "
            } else {
                " Confirm Save with Warnings "
            };
            let mut lines = Vec::new();
            if !mixed_members.is_empty() {
                lines.push(Line::styled(
                    format!(
                        "Saving will unify {} call sites to use this template:",
                        mixed_members.len()
                    ),
                    palette.text_style(),
                ));
                for member in mixed_members {
                    lines.push(Line::styled(
                        format!("  {bullet} {member}"),
                        palette.muted_style(),
                    ));
                }
                if !warnings.is_empty() {
                    lines.push(Line::default());
                }
            }
            if !warnings.is_empty() {
                lines.push(Line::styled(
                    "Review these warnings before saving:",
                    Style::default()
                        .fg(palette.warning)
                        .add_modifier(Modifier::BOLD),
                ));
                for warning in warnings {
                    lines.push(Line::styled(
                        format!("  {bullet} {warning}"),
                        Style::default().fg(palette.warning),
                    ));
                }
            }
            (title, lines)
        }
        PromptConfirmationKind::ResetCurrent {
            title,
            member_count,
        } => {
            let msg = if *member_count > 1 {
                format!(
                    "Reset '{title}' back to its built-in default across all {member_count} shared call sites?"
                )
            } else {
                format!("Reset '{title}' back to its built-in default?")
            };
            (
                " Reset Prompt ",
                vec![
                    Line::styled(msg, palette.text_style()),
                    Line::styled(
                        "Any custom override stored in .forgra/prompts.json will be removed.",
                        palette.muted_style(),
                    ),
                ],
            )
        }
        PromptConfirmationKind::ResetGroup {
            category,
            customized_count,
        } => (
            " Reset Group ",
            vec![
                Line::styled(
                    format!(
                        "Reset {customized_count} customized prompt{} in '{category}' to built-in defaults?",
                        if *customized_count == 1 { "" } else { "s" }
                    ),
                    palette.text_style(),
                ),
                Line::styled(
                    "Overrides in other groups and orphaned entries will remain untouched.",
                    palette.muted_style(),
                ),
            ],
        ),
        PromptConfirmationKind::ResetAll { customized_count } => (
            " Reset All Prompts ",
            vec![
                Line::styled(
                    format!(
                        "Reset all {customized_count} customized prompt override{} to built-in defaults?",
                        if *customized_count == 1 { "" } else { "s" }
                    ),
                    palette.text_style(),
                ),
                Line::styled(
                    "Configured automation rules in .forgra/config.json and orphaned overrides will not be modified.",
                    palette.muted_style(),
                ),
            ],
        ),
        PromptConfirmationKind::UnsavedChanges {
            title, save_state, ..
        } => {
            let mut lines = vec![Line::styled(
                if *save_state == PromptUnsavedSaveState::BlockedMixed {
                    format!("'{title}' has an ununified mixed-family draft.")
                } else {
                    format!("'{title}' has unsaved changes.")
                },
                palette.text_style().add_modifier(Modifier::BOLD),
            )];
            match save_state {
                PromptUnsavedSaveState::BlockedExternalConflict => lines.push(Line::styled(
                    "prompts.json changed on disk. Reload or overwrite from the conflict banner, or discard this draft to continue.",
                    Style::default().fg(palette.warning),
                )),
                PromptUnsavedSaveState::BlockedError => lines.push(Line::styled(
                    "The draft currently has a validation error and cannot be saved until fixed.",
                    Style::default().fg(palette.error),
                )),
                PromptUnsavedSaveState::BlockedMixed => lines.push(Line::styled(
                    "Save explicitly from the prompt header to unify all call sites, or discard this pending draft to continue.",
                    Style::default().fg(palette.warning),
                )),
                PromptUnsavedSaveState::WithWarnings => lines.push(Line::styled(
                    "Saving this prompt requires confirming its elevated risk or validation warnings.",
                    Style::default().fg(palette.warning),
                )),
                PromptUnsavedSaveState::Clean => lines.push(Line::styled(
                    "Choose whether to save your edits before leaving or discard them.",
                    palette.muted_style(),
                )),
            }
            (" Unsaved Changes ", lines)
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn render_prompt_confirmation_modal(
        &mut self,
        frame: &mut Frame<'_>,
        root: Rect,
    ) {
        let Some(modal) = self.settings.prompts.confirmation.clone() else {
            return;
        };
        if root.width < 10 || root.height < 5 {
            return;
        }
        let buttons = modal_buttons(&modal.kind, self.owns_workspace());
        let (title, raw_lines) = modal_title_and_body(&modal.kind, self.palette, self.icon_mode);

        let max_width = root.width.saturating_sub(4).min(68).max(root.width.min(36));
        let inner_width = max_width.saturating_sub(2).max(1);
        let wrapped: Vec<Line<'static>> = raw_lines
            .iter()
            .flat_map(|line| soft_wrap_line(line, inner_width))
            .collect();

        // Border (2) + body + blank spacer (1) + buttons (1)
        let desired_height = (wrapped.len() as u16).saturating_add(4);
        let max_height = root.height.saturating_sub(2).max(5).min(root.height);
        let min_height = 6_u16.min(max_height);
        let popup_height = desired_height.clamp(min_height, max_height);
        let popup = centered_rect(max_width, popup_height, root);

        render_dialog_backdrop(frame, root, popup, self.palette, self.icon_mode, None);
        clear_surface(frame, popup, self.palette);

        // Emit backdrop hit BEFORE button hits so `.rev().find(...)` resolves buttons first.
        let tab_id = self.active_tab_id().unwrap_or(0);
        let pane_id = self.active_pane_id;
        self.push_prompt_hit(pane_id, tab_id, root, PromptHitKind::ConfirmBackdrop);

        let inner = inner_panel_rect(popup);
        let show_buttons = inner.height >= 2 && !buttons.is_empty();
        let body_height = inner
            .height
            .saturating_sub(if show_buttons { 2 } else { 0 })
            .max(1);
        let max_scroll = wrapped.len().saturating_sub(usize::from(body_height));
        let scroll = modal.scroll.min(max_scroll);
        if let Some(active) = self.settings.prompts.confirmation.as_mut() {
            active.scroll = scroll;
            active.focused_button = active.focused_button.min(buttons.len().saturating_sub(1));
        }

        let mut block = panel_block(title, self.palette);
        if max_scroll > 0 {
            let scroll_hint = if self.icon_mode == IconMode::Ascii {
                " ^/v scroll "
            } else {
                " ↑↓ scroll "
            };
            block = block.title_bottom(scroll_hint);
        }
        frame.render_widget(block, popup);

        let body_rect = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: body_height,
        };
        let visible_body = wrapped
            .into_iter()
            .skip(scroll)
            .take(usize::from(body_height))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(visible_body), body_rect);

        if !show_buttons {
            return;
        }
        let focused = modal.focused_button.min(buttons.len().saturating_sub(1));
        let full_width: usize = buttons
            .iter()
            .map(|b| display_width(b.label))
            .sum::<usize>()
            .saturating_add(buttons.len().saturating_sub(1) * 2);
        let (use_full, gap) = if full_width <= usize::from(inner.width) {
            (true, 2_usize)
        } else {
            (false, 1_usize)
        };
        let labels: Vec<&str> = buttons
            .iter()
            .map(|b| if use_full { b.label } else { b.compact_label })
            .collect();
        let row_width: u16 = labels
            .iter()
            .map(|l| display_width(l))
            .sum::<usize>()
            .saturating_add(labels.len().saturating_sub(1) * gap)
            .min(usize::from(inner.width)) as u16;
        let button_y = inner.bottom().saturating_sub(1);
        let mut x = inner
            .x
            .saturating_add(inner.width.saturating_sub(row_width) / 2);

        for (index, (spec, label)) in buttons.iter().zip(labels).enumerate() {
            let width =
                display_width(label).min(usize::from(inner.right().saturating_sub(x))) as u16;
            if width == 0 {
                break;
            }
            let button_rect = Rect::new(x, button_y, width, 1);
            let style = dialog_button_style(
                focused == index,
                spec.semantic_style(self.palette),
                self.palette,
            );
            frame.render_widget(Span::styled(label, style), button_rect);
            self.push_prompt_hit(
                pane_id,
                tab_id,
                button_rect,
                PromptHitKind::ConfirmButton(index),
            );
            x = button_rect.right().saturating_add(gap as u16);
        }
    }

    pub(super) fn handle_prompt_confirmation_key(&mut self, key: KeyEvent) -> bool {
        let owns_workspace = self.owns_workspace();
        let Some(modal_kind) = self
            .settings
            .prompts
            .confirmation
            .as_ref()
            .map(|m| m.kind.clone())
        else {
            return false;
        };
        if key.kind != KeyEventKind::Press {
            return true;
        }
        let buttons = modal_buttons(&modal_kind, owns_workspace);
        let button_count = buttons.len().max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                self.settings.prompts.confirmation = None;
            }
            KeyCode::Left | KeyCode::BackTab => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.focused_button = (modal.focused_button + button_count - 1) % button_count;
                }
            }
            KeyCode::Right | KeyCode::Tab => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.focused_button = (modal.focused_button + 1) % button_count;
                }
            }
            KeyCode::Up => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.scroll = modal.scroll.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.scroll = modal.scroll.saturating_add(1);
                }
            }
            KeyCode::PageUp => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.scroll = modal.scroll.saturating_sub(6);
                }
            }
            KeyCode::PageDown => {
                if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
                    modal.scroll = modal.scroll.saturating_add(6);
                }
            }
            KeyCode::Enter => {
                let index = self
                    .settings
                    .prompts
                    .confirmation
                    .as_ref()
                    .map(|m| m.focused_button.min(button_count - 1))
                    .unwrap_or(0);
                self.activate_prompt_confirmation_button(index);
            }
            KeyCode::Char('y' | 'Y') => {
                self.activate_prompt_confirmation_button(0);
            }
            KeyCode::Char('s' | 'S') => {
                if let Some(index) = buttons.iter().position(|b| {
                    matches!(
                        b.action,
                        PromptModalButtonAction::SaveAndContinue
                            | PromptModalButtonAction::SaveAnyway
                            | PromptModalButtonAction::SaveAnywayAndContinue
                    )
                }) {
                    self.activate_prompt_confirmation_button(index);
                }
            }
            KeyCode::Char('d' | 'D') => {
                if let Some(index) = buttons
                    .iter()
                    .position(|b| b.action == PromptModalButtonAction::Discard)
                {
                    self.activate_prompt_confirmation_button(index);
                }
            }
            _ => {}
        }
        true
    }

    pub(in crate::tui) fn scroll_prompt_confirmation_modal(&mut self, delta: isize) {
        if let Some(modal) = self.settings.prompts.confirmation.as_mut() {
            modal.scroll = modal.scroll.saturating_add_signed(delta.saturating_mul(2));
        }
    }

    pub(super) fn activate_prompt_confirmation_button(&mut self, button_index: usize) {
        let Some(modal) = self.settings.prompts.confirmation.take() else {
            return;
        };
        let buttons = modal_buttons(&modal.kind, self.owns_workspace());
        let Some(spec) = buttons.get(button_index).copied() else {
            return;
        };
        let result = match (spec.action, modal.kind) {
            (PromptModalButtonAction::Cancel, _) => Ok(()),
            (PromptModalButtonAction::SaveAnyway, PromptConfirmationKind::ApplyWarnings { .. }) => {
                self.save_prompt_draft(PromptSave::AcceptWarnings)
            }
            (
                PromptModalButtonAction::ResetCurrent,
                PromptConfirmationKind::ResetCurrent { .. },
            ) => self.reset_current_prompt(),
            (
                PromptModalButtonAction::ResetGroup,
                PromptConfirmationKind::ResetGroup { category, .. },
            ) => self.reset_prompt_group(&category),
            (PromptModalButtonAction::ResetAll, PromptConfirmationKind::ResetAll { .. }) => {
                self.reset_all_prompts()
            }
            (
                PromptModalButtonAction::SaveAndContinue,
                PromptConfirmationKind::UnsavedChanges { action, .. },
            ) => self
                .save_prompt_draft(PromptSave::Normal)
                .and_then(|()| self.execute_prompt_unsaved_action(action)),
            (
                PromptModalButtonAction::SaveAnywayAndContinue,
                PromptConfirmationKind::UnsavedChanges { action, .. },
            ) => self
                .save_prompt_draft(PromptSave::AcceptWarnings)
                .and_then(|()| self.execute_prompt_unsaved_action(action)),
            (
                PromptModalButtonAction::Discard,
                PromptConfirmationKind::UnsavedChanges { action, .. },
            ) => {
                self.discard_pending_prompt_draft_for_continuation();
                self.execute_prompt_unsaved_action(action)
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.error_message = Some(format!("Prompt action failed: {error:#}"));
        }
    }
}
