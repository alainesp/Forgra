use super::*;

impl TuiApp {
    pub(in crate::tui) fn muse_picker_values(&self) -> Option<Vec<String>> {
        let popover = self.settings.popover.as_ref()?;
        let role = self.selected_settings_role();
        if self.effective_role_profile(role).harness != HarnessKind::Muse {
            return None;
        }
        let entries = match popover {
            SettingsPopover::Model { value, .. } => {
                self.settings_model_entries_for_query(role, value)
            }
            SettingsPopover::Effort { value, .. } => {
                self.settings_effort_entries_for_query(role, value)
            }
            _ => return None,
        };
        Some(entries.into_iter().map(|entry| entry.value).collect())
    }

    pub(in crate::tui) fn reconcile_muse_picker(&mut self, before: Vec<String>) {
        let Some(after) = self.muse_picker_values() else {
            return;
        };
        if before == after {
            return;
        }
        self.layout.popover_hits.clear();
        if let Some(
            SettingsPopover::Model { selected_entry, .. }
            | SettingsPopover::Effort { selected_entry, .. },
        ) = &mut self.settings.popover
            && let Some(index) = *selected_entry
        {
            *selected_entry = before
                .get(index)
                .and_then(|value| after.iter().position(|entry| entry == value));
            self.settings.selection_removed = selected_entry.is_none();
        }
    }

    fn muse_picker_hint(&self) -> Option<String> {
        use crate::harness_catalog::DiscoveryState;
        if self.settings.selection_removed {
            return Some("Choice removed. Select again.".into());
        }
        let harness = self
            .effective_role_profile(self.selected_settings_role())
            .harness
            .real_kind();
        let name = harness.display_name();
        let empty = self
            .model_catalog
            .harnesses
            .get(&harness)
            .is_none_or(|e| e.models.is_empty());
        match self.provider_health.discovery_state(harness).map(|v| v.1) {
            Some(DiscoveryState::Empty) => Some(format!("{name} returned no models.")),
            Some(DiscoveryState::Failed) => Some(format!("{name} discovery failed.")),
            None if self.model_catalog_pending && empty => Some(format!("Loading {name} models…")),
            None if self.model_catalog_pending => Some(format!("Refreshing {name} models…")),
            _ if empty => Some(format!("No discovered {name} models.")),
            _ => None,
        }
    }

    pub(in crate::tui) fn render_settings_popover(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(popover) = self.settings.popover.clone() else {
            return;
        };
        match &popover {
            SettingsPopover::AutoReviewReworks { selected } => {
                if !self.settings_review_enabled() {
                    self.settings.popover = None;
                    return;
                }
                let entries = AUTO_REWORK_LABELS.map(str::to_owned);
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Auto review reworks",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::AutoReviewReworksOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::ReviewEffort { selected } => {
                if !self.settings_review_enabled() {
                    self.settings.popover = None;
                    return;
                }
                let entries = crate::harness_config::ReviewReworkEffort::ALL
                    .map(|impact| impact.label().to_owned());
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Review rework effort",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ReviewEffortOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::ReviewImpact { selected } => {
                let entries = REVIEW_IMPACTS.map(|impact| impact.label().to_owned());
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Minimum review impact",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ReviewImpactOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::PlanClassification { selected } => {
                let entries = PLAN_CLASSIFICATION_LABELS.map(str::to_owned);
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Plan classification",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::PlanClassificationOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::TaskLabeling { selected } => {
                let entries = TASK_LABELING_LABELS.map(str::to_owned);
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Task labeling",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::TaskLabelingOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::MinimumDifficulty { action, selected } => {
                if action.requires_classification() && !self.settings_classification_enabled() {
                    self.settings.popover = None;
                    return;
                }
                let title = match *action {
                    SettingsAction::MinimumReplanDifficulty => "Minimum replan difficulty",
                    SettingsAction::MinimumAutoSubtaskDifficulty => {
                        "Minimum auto-subtask difficulty"
                    }
                    SettingsAction::MinimumRefactorDifficulty => "Minimum refactor difficulty",
                    _ => "Minimum difficulty",
                };
                let entries = MINIMUM_DIFFICULTIES
                    .iter()
                    .map(|minimum| minimum.threshold().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title,
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::MinimumDifficultyOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::GitHubPicker { action, selected } => {
                let entries = self.github_picker_labels(*action);
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: if *action == SettingsAction::GitHubPrMode {
                            "Destination"
                        } else {
                            "Default workflow"
                        },
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::GitHubOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::Harness { selected } => {
                let entries = self.settings_harness_choices(self.selected_settings_role());
                let labels = entries
                    .iter()
                    .map(|choice| match choice {
                        HarnessChoice::Enable(harness) => {
                            format!("Enable {}", harness.display_name())
                        }
                        HarnessChoice::Provider(harness) => harness.display_name().to_owned(),
                    })
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Harness",
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::SettingsHarnessEntry,
                        hint: None,
                    },
                );
            }
            SettingsPopover::Model {
                value,
                selected_entry,
            } => {
                let entries =
                    self.settings_model_entries_for_query(self.selected_settings_role(), value);
                let hint = self.muse_picker_hint();
                self.render_settings_editor_popover(
                    frame,
                    area,
                    EditorPopoverRender {
                        title: "Model",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::SettingsModelEntry,
                        model_picker: Some(ModelPickerKind::SettingsModel),
                        hint: hint.as_deref(),
                    },
                );
            }
            SettingsPopover::Effort {
                value,
                selected_entry,
            } => {
                let entries =
                    self.settings_effort_entries_for_query(self.selected_settings_role(), value);
                let hint = self.muse_picker_hint();
                self.render_settings_editor_popover(
                    frame,
                    area,
                    EditorPopoverRender {
                        title: "Effort",
                        value,
                        selected_entry: *selected_entry,
                        entries: &entries,
                        hit_kind: PopoverHitKind::SettingsEffortEntry,
                        model_picker: None,
                        hint: hint.as_deref(),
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
                        hint: None,
                    },
                );
            }
            SettingsPopover::ChatDefaultApproval { selected } => {
                let entries = settings_approval_entries()
                    .iter()
                    .map(|policy| policy.display_label().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Default mode approval",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ChatDefaultApprovalOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::ModelQuestions { selected } => {
                let entries = crate::harness_config::ModelQuestionMode::ALL
                    .iter()
                    .map(|mode| mode.display_label().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Model questions",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ModelQuestionsOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::Theme { selected } => {
                let entries = ThemeId::ALL
                    .map(|theme| theme.display_label().to_owned())
                    .to_vec();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Theme",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::ThemeOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::DashboardTasks { selected } => {
                let entries = DashboardTasksMode::ALL
                    .iter()
                    .map(|mode| mode.display_label().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Dashboard tasks",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::DashboardTasksOption,
                        hint: None,
                    },
                );
            }
            SettingsPopover::Approval { selected } => {
                let entries = settings_approval_entries()
                    .iter()
                    .map(|policy| policy.display_label().to_owned())
                    .collect::<Vec<_>>();
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title: "Approval",
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::SettingsApprovalEntry,
                        hint: None,
                    },
                );
            }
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
        let popup = self.settings_popover_rect(
            72.min(area.width),
            (DIALOG_TEXT_BOX_ROWS + 2).min(area.height),
            area,
        );
        if !popup.is_empty() {
            self.layout.popover_hits.push(PopoverHit {
                area: popup,
                kind: PopoverHitKind::SettingsPopoverBody,
            });
        }
        clear_surface(frame, popup, self.palette);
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
    ) -> (Rect, usize) {
        let height = (render.entries.len() as u16).saturating_add(2).clamp(4, 10);
        let width = render
            .entries
            .iter()
            .map(|entry| display_width(entry).min(usize::from(u16::MAX)) as u16)
            .max()
            .unwrap_or(12)
            .max(display_width(render.title) as u16)
            .saturating_add(8)
            .clamp(24, 110);
        let extra = if render.hint.is_some() { 3 } else { 0 };
        let mut popup = self.settings_popover_rect(width, height + extra, area);
        if !popup.is_empty() {
            self.layout.popover_hits.push(PopoverHit {
                area: popup,
                kind: PopoverHitKind::SettingsPopoverBody,
            });
        }
        clear_surface(frame, popup, self.palette);
        if let Some(hint) = render.hint
            && popup.height > extra + 2
        {
            popup.height -= extra;
            frame.render_widget(
                Paragraph::new(hint)
                    .wrap(ratatui::widgets::Wrap { trim: true })
                    .style(Style::default().fg(self.palette.warning)),
                Rect {
                    y: popup.bottom(),
                    height: extra,
                    ..popup
                },
            );
        }
        let items = render
            .entries
            .iter()
            .map(|entry| ListItem::new(entry.clone()))
            .collect::<Vec<_>>();
        let mut state = ListState::default();
        if !render.entries.is_empty() {
            state.select(Some(render.selected.min(render.entries.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(items)
                .block(panel_block(render.title, self.palette))
                .highlight_style(self.palette.selection_style())
                .highlight_symbol("> "),
            popup,
            &mut state,
        );
        self.push_popover_row_hits_from(
            popup,
            state.offset()..render.entries.len(),
            0,
            render.hit_kind,
        );
        (inner_panel_rect(popup), state.offset())
    }

    pub(in crate::tui) fn render_settings_editor_popover(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        render: EditorPopoverRender<'_>,
    ) {
        self.render_editor_popover(frame, render, |app, labels, height| {
            let width = labels
                .iter()
                .map(|label| display_width(label))
                .max()
                .unwrap_or(20)
                .saturating_add(12)
                .clamp(32, 76) as u16;
            app.settings_popover_rect(width, height, area)
        });
    }

    pub(in crate::tui) fn settings_popover_rect(
        &self,
        width: u16,
        height: u16,
        area: Rect,
    ) -> Rect {
        let anchor = match self.settings.popover.as_ref() {
            None => None,
            Some(SettingsPopover::ChatDefaultApproval { .. }) => {
                self.preference_action_anchor(SettingsAction::DefaultModeApproval)
            }
            Some(SettingsPopover::ModelQuestions { .. }) => {
                self.preference_action_anchor(SettingsAction::ModelQuestions)
            }
            Some(SettingsPopover::DashboardTasks { .. }) => {
                self.preference_action_anchor(SettingsAction::DashboardTasks)
            }
            Some(SettingsPopover::Theme { .. }) => {
                self.preference_action_anchor(SettingsAction::Theme)
            }
            Some(SettingsPopover::LabelDefinitions { .. }) => {
                self.preference_action_anchor(SettingsAction::LabelDefinitions)
            }
            Some(SettingsPopover::AutoReviewReworks { .. }) => {
                self.preference_action_anchor(SettingsAction::AutoReviewReworks)
            }
            Some(SettingsPopover::ReviewImpact { .. }) => {
                self.preference_action_anchor(SettingsAction::MinimumReviewImpact)
            }
            Some(SettingsPopover::ReviewEffort { .. }) => {
                self.preference_action_anchor(SettingsAction::ReviewEffort)
            }
            Some(SettingsPopover::PlanClassification { .. }) => {
                self.preference_action_anchor(SettingsAction::PlanClassification)
            }
            Some(SettingsPopover::TaskLabeling { .. }) => {
                self.preference_action_anchor(SettingsAction::TaskLabeling)
            }
            Some(SettingsPopover::MinimumDifficulty { action, .. }) => {
                self.preference_action_anchor(*action)
            }
            Some(SettingsPopover::GitHubPicker { action, .. }) => {
                self.github_action_anchor(*action)
            }
            Some(SettingsPopover::GitHubText { field, .. }) => {
                self.github_action_anchor(field.action())
            }
            Some(
                SettingsPopover::Harness { .. }
                | SettingsPopover::Model { .. }
                | SettingsPopover::Effort { .. }
                | SettingsPopover::Speed { .. }
                | SettingsPopover::Approval { .. },
            ) => self.selected_settings_cell_hit().map(|hit| hit.area),
        };
        let Some(anchor) = anchor else {
            return centered_rect(width.min(area.width), height.min(area.height), area);
        };
        anchored_rect(anchor, width, height, area)
    }

    fn settings_action_hit_area(&self, action: SettingsAction) -> Option<Rect> {
        let tab_id = self.active_pane_tab_id()?;
        self.layout
            .main_content_hits
            .iter()
            .find(|hit| {
                hit.pane_id == self.active_pane_id
                    && hit.tab_id == tab_id
                    && matches!(
                        hit.kind,
                        MainContentHitKind::SettingsAction(a) if a == action
                    )
            })
            .map(|hit| hit.area)
            .filter(|rect| rect.width > 0 && rect.height > 0)
    }

    fn preference_action_anchor(&self, action: SettingsAction) -> Option<Rect> {
        let mut row = self.settings_action_hit_area(action)?;
        let offset = super::render::preference_column(row.width);
        row.x = row.x.saturating_add(offset);
        row.width = row.width.saturating_sub(offset);
        Some(row)
    }

    fn github_action_anchor(&self, action: SettingsAction) -> Option<Rect> {
        self.settings_action_hit_area(action)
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
        self.settings.selection_removed = false;
        if !self.settings.selection.is_role() {
            return;
        }
        let role = self.selected_settings_role();
        let profile = self.effective_role_profile(role);
        self.settings.popover = match self.settings.selected_column {
            SettingsColumn::Harness => {
                let entries = self.settings_harness_choices(role);
                let target = HarnessChoice::Provider(profile.harness);
                let selected = entries
                    .iter()
                    .position(|entry| *entry == target)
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
                let value = effort_picker_value(profile.harness, profile.effort.as_deref());
                let entries = self.settings_effort_entries(role);
                if profile.harness.real_kind() == HarnessKind::Copilot && entries.is_empty() {
                    return;
                }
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
            SettingsColumn::Approval if role.read_only_role() => None,
            SettingsColumn::Approval => {
                let selected = settings_approval_entries()
                    .iter()
                    .position(|policy| {
                        *policy == profile.approval_policy.unwrap_or(ApprovalPolicy::Auto)
                    })
                    .unwrap_or(0);
                Some(SettingsPopover::Approval { selected })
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
            GitHubSettingsField::CreateLabels => {
                self.github_settings.default_issue_create_labels.join(", ")
            }
            GitHubSettingsField::BacklogLabel => self
                .github_settings
                .backlog_label
                .clone()
                .unwrap_or_default(),
            GitHubSettingsField::InProgressLabel => self
                .github_settings
                .in_progress_label
                .clone()
                .unwrap_or_default(),
            GitHubSettingsField::PrBase => self
                .github_settings
                .pr_base_branch
                .clone()
                .unwrap_or_default(),
        }
    }
}
