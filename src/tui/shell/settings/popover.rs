use super::*;

impl TuiApp {
    pub(in crate::tui) fn render_settings_popover(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(popover) = self.settings.popover.clone() else {
            return;
        };
        match &popover {
            SettingsPopover::Harness { selected } => {
                let profile = self.effective_role_profile(self.selected_settings_role());
                let entries = self.harness_picker_entries(profile.harness);
                let labels = entries
                    .iter()
                    .map(|harness| harness.display_name().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Harness",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::SettingsHarnessEntry,
                    },
                );
            }
            SettingsPopover::Model {
                value,
                selected_entry,
            } => {
                let entries = self.settings_model_entries(self.selected_settings_role());
                self.render_settings_editor_popover(
                    frame,
                    area,
                    EditorPopoverRender {
                        title: "Model",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::SettingsModelEntry,
                    },
                );
            }
            SettingsPopover::Effort {
                value,
                selected_entry,
            } => {
                let entries = self.settings_effort_entries(self.selected_settings_role());
                self.render_settings_editor_popover(
                    frame,
                    area,
                    EditorPopoverRender {
                        title: "Effort",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::SettingsEffortEntry,
                    },
                );
            }
            SettingsPopover::Speed { selected } => {
                let entries = self.settings_speed_entries(self.selected_settings_role());
                let labels = entries
                    .iter()
                    .map(|(label, _, _)| label.clone())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Speed",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::SettingsSpeedEntry,
                    },
                );
            }
            SettingsPopover::Approval { selected } => self.render_settings_list_popover(
                frame,
                area,
                ListPopoverRender {
                    title: "Approval",
                    entries: &settings_approval_entries()
                        .iter()
                        .map(|policy| policy.display_label().to_owned())
                        .collect::<Vec<_>>(),
                    selected: *selected,
                    hit_kind: PopoverHitKind::SettingsApprovalEntry,
                },
            ),
            SettingsPopover::LabelDefinitions { edit } => {
                self.render_settings_text_editor_popover(
                    frame,
                    area,
                    "Label definitions",
                    edit,
                    Some("review=yellow"),
                );
            }
            SettingsPopover::GitHubText { field, edit } => {
                self.render_settings_text_editor_popover(
                    frame,
                    area,
                    github_settings_field_title(*field),
                    edit,
                    github_settings_field_placeholder(*field),
                );
            }
        }
    }

    fn render_settings_text_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: &'static str,
        edit: &DialogTextEditState,
        placeholder: Option<&'static str>,
    ) {
        let popup = self.settings_popover_rect(72.min(area.width), 7.min(area.height), area);
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(self.palette.focus_border_style()),
            popup,
        );
        let inner = inner_panel_rect(popup);
        let cursor_target = render_dialog_text_box(frame, inner, edit, placeholder, self.palette);
        self.set_cursor_target(cursor_target);
    }

    pub(in crate::tui) fn render_settings_list_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        render: ListPopoverRender<'_>,
    ) {
        let height = (render.entries.len() as u16).saturating_add(2).clamp(4, 10);
        let width = render
            .entries
            .iter()
            .map(|entry| display_width(entry).min(usize::from(u16::MAX)) as u16)
            .max()
            .unwrap_or(12)
            .saturating_add(8)
            .clamp(24, 52);
        let popup = self.settings_popover_rect(width, height, area);
        frame.render_widget(Clear, popup);
        let items = render
            .entries
            .iter()
            .map(|entry| ListItem::new(entry.clone()))
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !render.entries.is_empty() {
            state.select(Some(render.selected.min(render.entries.len() - 1)));
            self.push_popover_row_hits(popup, render.entries.len(), render.hit_kind);
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block(render.title, self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
    }

    pub(in crate::tui) fn render_settings_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        render: EditorPopoverRender<'_>,
    ) {
        let effective_selected = render
            .selected_entry
            .or_else(|| matching_picker_entry(render.value, render.entries));
        let show_value_line = effective_selected.is_none() && !render.value.trim().is_empty();
        let mut lines = Vec::new();
        if show_value_line {
            lines.push(Line::from(Span::styled(
                render.value.to_owned(),
                self.palette.muted_style(),
            )));
        }
        for (index, entry) in render.entries.iter().enumerate() {
            let style = if Some(index) == effective_selected {
                self.palette.selection_style()
            } else {
                self.palette.muted_style()
            };
            lines.push(Line::from(Span::styled(entry.label.clone(), style)));
        }
        let height = (lines.len() as u16).saturating_add(2).clamp(5, 14);
        let width = render
            .entries
            .iter()
            .map(|entry| display_width(&entry.label).min(usize::from(u16::MAX)) as u16)
            .chain(std::iter::once(
                display_width(render.value).min(usize::from(u16::MAX)) as u16,
            ))
            .max()
            .unwrap_or(20)
            .saturating_add(12)
            .clamp(32, 76);
        let popup = self.settings_popover_rect(width, height, area);
        self.push_popover_row_hits_from(
            popup,
            render.entries.len(),
            u16::from(show_value_line),
            render.hit_kind,
        );
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(lines)
                .block(panel_block(render.title, self.palette))
                .wrap(Wrap { trim: false }),
            popup,
        );
    }

    pub(in crate::tui) fn settings_popover_rect(
        &self,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        let Some(anchor) = self.selected_settings_cell_hit() else {
            return centered_rect(width.min(area.width), height.min(area.height), area);
        };
        anchored_rect(anchor.area, width, height, area)
    }

    pub(in crate::tui) fn selected_settings_cell_hit(&self) -> Option<MainContentHit> {
        let SettingsSelection::Role(selected_role_index) = self.settings.selection else {
            return None;
        };
        self.layout
            .main_content_hits
            .iter()
            .rev()
            .find(|hit| {
                matches!(
                    hit.kind,
                    MainContentHitKind::SettingsCell { role_index, column }
                        if role_index == selected_role_index
                            && column == self.settings.selected_column
                )
            })
            .cloned()
    }

    pub(in crate::tui) fn open_settings_popover_for_column(&mut self) {
        if !self.settings.selection.is_role() {
            return;
        }
        let role = self.selected_settings_role();
        let profile = self.effective_role_profile(role);
        self.settings.popover = match self.settings.selected_column {
            SettingsColumn::Harness => {
                let entries = self.harness_picker_entries(profile.harness);
                let selected = entries
                    .iter()
                    .position(|harness| *harness == profile.harness)
                    .unwrap_or(0);
                Some(SettingsPopover::Harness { selected })
            }
            SettingsColumn::Model => {
                let value = profile.model.unwrap_or_default();
                let entries = self.settings_model_entries(role);
                let selected_entry = matching_picker_entry(&value, &entries);
                Some(SettingsPopover::Model {
                    value,
                    selected_entry,
                })
            }
            SettingsColumn::Effort => {
                let value = profile.effort.unwrap_or_default();
                let entries = self.settings_effort_entries(role);
                let selected_entry = matching_picker_entry(&value, &entries);
                Some(SettingsPopover::Effort {
                    value,
                    selected_entry,
                })
            }
            SettingsColumn::Speed => {
                let entries = self.settings_speed_entries(role);
                if entries.is_empty() {
                    None
                } else {
                    let selected = entries
                        .iter()
                        .position(|(_, tier, _)| *tier == profile.codex_service_tier)
                        .unwrap_or(0);
                    Some(SettingsPopover::Speed { selected })
                }
            }
            SettingsColumn::Approval => {
                if harness_supports_approval_policy(profile.harness) {
                    let selected = settings_approval_entries()
                        .iter()
                        .position(|policy| {
                            *policy == profile.approval_policy.unwrap_or(ApprovalPolicy::AskUser)
                        })
                        .unwrap_or(0);
                    Some(SettingsPopover::Approval { selected })
                } else {
                    None
                }
            }
        };
    }

    pub(in crate::tui) fn open_label_definitions_popover(&mut self) {
        let mut edit = DialogTextEditState::new();
        edit.text = label_definition_tokens(&self.label_definitions);
        edit.cursor = edit.text.len();
        self.settings.popover = Some(SettingsPopover::LabelDefinitions { edit });
    }

    pub(in crate::tui) fn open_github_settings_popover(&mut self, field: GitHubSettingsField) {
        let mut edit = DialogTextEditState::new();
        edit.text = self.github_settings_field_text(field);
        edit.cursor = edit.text.len();
        self.settings.popover = Some(SettingsPopover::GitHubText { field, edit });
    }

    fn github_settings_field_text(&self, field: GitHubSettingsField) -> String {
        match field {
            GitHubSettingsField::Repo => self
                .github_settings
                .repo
                .as_ref()
                .map(GitHubRepo::slug)
                .unwrap_or_default(),
            GitHubSettingsField::AutoStartLabel => self
                .github_settings
                .auto_start_label
                .clone()
                .unwrap_or_default(),
            GitHubSettingsField::DefaultWorkflow => {
                self.github_settings.default_workflow_id.clone()
            }
            GitHubSettingsField::CreateLabels => {
                self.github_settings.default_issue_create_labels.join(", ")
            }
            GitHubSettingsField::PrBase => self
                .github_settings
                .pr_base_branch
                .clone()
                .unwrap_or_default(),
        }
    }
}
