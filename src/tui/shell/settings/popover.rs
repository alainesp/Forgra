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
            SettingsPopover::Trust {
                providers,
                provider_index,
                selected,
                pending_scope,
            } => {
                let Some(provider) = providers.get(*provider_index) else {
                    return;
                };
                let entries = provider
                    .scopes
                    .iter()
                    .map(|scope| {
                        format!(
                            "{}  {} ({})",
                            if scope.granted { "Saved" } else { "Off  " },
                            scope.label,
                            scope.status
                        )
                    })
                    .collect::<Vec<_>>();
                let hint = if let Some(scope) = pending_scope {
                    let warning = provider.warnings.first().map_or("", String::as_str);
                    format!(
                        "Confirm dangerous grant {scope}? {warning} Enter confirm · Esc cancel (Cancel selected)"
                    )
                } else if let Some(error) = &provider.error {
                    format!("Trust unavailable: {error}")
                } else if provider.warnings.is_empty() {
                    String::new()
                } else {
                    provider.warnings.join(" ")
                };
                let title = match provider.harness.real_kind() {
                    HarnessKind::Codex => {
                        "Codex trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::Antigravity => {
                        "Antigravity trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::OpenCode => {
                        "OpenCode trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::Muse => {
                        "Muse trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::Claude => {
                        "Claude Code trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::Copilot => {
                        "Copilot trust · ←/→ provider · ↑/↓ scope · + grant · - revoke · r refresh · Esc close"
                    }
                    HarnessKind::FakeCodex
                    | HarnessKind::FakeAntigravity
                    | HarnessKind::FakeOpenCode
                    | HarnessKind::FakeMuse
                    | HarnessKind::FakeCopilot => unreachable!("real_kind normalizes fakes"),
                };
                self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title,
                        entries: &entries,
                        selected: *selected,
                        hit_kind: PopoverHitKind::TrustOption,
                        hint: (!hint.is_empty()).then_some(hint.as_str()),
                    },
                );
            }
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
            SettingsPopover::MinimumDifficulty { action, selected } => {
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
                let profile = self.effective_role_profile(self.selected_settings_role());
                let entries = self.settings_harness_choices(self.selected_settings_role());
                let full = profile.approval_policy == Some(ApprovalPolicy::FullAccess);
                let labels = entries
                    .iter()
                    .map(|choice| {
                        let harness = match choice {
                            HarnessChoice::Enable(harness) => {
                                return format!("Enable {}", harness.display_name());
                            }
                            HarnessChoice::FollowAsk => return "Follow Ask".into(),
                            HarnessChoice::Provider(harness) => harness,
                        };
                        let name = harness.display_name();
                        if full && matches!(harness, HarnessKind::Codex | HarnessKind::OpenCode) {
                            format!("{name} · Trust Full Access")
                        } else {
                            name.to_owned()
                        }
                    })
                    .collect::<Vec<_>>();
                let title =
                    if full && entries.contains(&HarnessChoice::Provider(HarnessKind::OpenCode)) {
                        "Harness · OpenCode trusts repository config and plugins"
                    } else {
                        "Harness"
                    };
                let (inner, offset) = self.render_settings_list_popover(
                    frame,
                    area,
                    ListPopoverRender {
                        title,
                        entries: &labels,
                        selected: *selected,
                        hit_kind: PopoverHitKind::SettingsHarnessEntry,
                        hint: None,
                    },
                );
                self.settings.rendered_full_access = full.then(|| {
                    let width = usize::from(inner.width);
                    let visible = offset..offset + usize::from(inner.height);
                    let shown = entries
                        .iter()
                        .copied()
                        .enumerate()
                        .map(|(index, choice)| {
                            let HarnessChoice::Provider(harness) = choice else {
                                return None;
                            };
                            // The list reserves two cells for the selection marker.
                            (visible.contains(&index)
                                && display_width(&labels[index]) + 2 <= width
                                && (harness != HarnessKind::OpenCode
                                    || display_width(title) <= width))
                                .then_some(harness)
                        })
                        .collect();
                    RenderedFullAccess {
                        role: self.selected_settings_role(),
                        choices: entries,
                        shown,
                    }
                });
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
                        hint: Some(
                            "Full Access still requires provider chat grants/trust; selecting it grants nothing.",
                        ),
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
        frame.render_widget(Clear, popup);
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
        let anchor = match self.settings.popover {
            Some(SettingsPopover::ChatDefaultApproval { .. }) => {
                self.preference_action_anchor(SettingsAction::DefaultModeApproval)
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
            Some(SettingsPopover::MinimumDifficulty { action, .. }) => {
                self.preference_action_anchor(action)
            }
            _ => self.selected_settings_cell_hit().map(|hit| hit.area),
        };
        let Some(anchor) = anchor else {
            return centered_rect(width.min(area.width), height.min(area.height), area);
        };
        anchored_rect(anchor, width, height, area)
    }

    fn preference_action_anchor(&self, action: SettingsAction) -> Option<Rect> {
        let tab_id = self.active_pane_tab_id()?;
        let mut row = self
            .layout
            .main_content_hits
            .iter()
            .find(|hit| {
                hit.pane_id == self.active_pane_id
                    && hit.tab_id == tab_id
                    && matches!(
                        hit.kind,
                        MainContentHitKind::SettingsAction(a) if a == action
                    )
            })?
            .area;
        let offset = super::render::preference_column(row.width);
        row.x = row.x.saturating_add(offset);
        row.width = row.width.saturating_sub(offset);
        Some(row)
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
                self.settings.rendered_full_access = None;
                let entries = self.settings_harness_choices(role);
                let target = if self.follows_ask(role) {
                    HarnessChoice::FollowAsk
                } else {
                    HarnessChoice::Provider(profile.harness)
                };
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
            GitHubSettingsField::PrBase => self
                .github_settings
                .pr_base_branch
                .clone()
                .unwrap_or_default(),
        }
    }
}
