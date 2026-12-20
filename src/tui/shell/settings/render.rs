use super::*;

use unicode_width::UnicodeWidthChar;

enum PreferenceValue {
    Plain(String),
    LabelDefinitions,
}

pub(super) fn preference_column(width: u16) -> u16 {
    // Reserve the longest picker entry, brackets and arrow.
    let reserved = crate::harness_config::ReviewReworkEffort::ALL
        .iter()
        .map(|effort| display_width(effort.label()) as u16 + 4)
        .max()
        .unwrap_or(4);
    width
        .saturating_sub(reserved)
        .clamp(6, 25)
        .min(width.saturating_sub(5))
}

const FIRST_IMPLEMENT: usize = 5;
const FIRST_REVIEW: usize = 9;

fn role_row(index: usize) -> usize {
    index + 2 * usize::from(index >= FIRST_IMPLEMENT) + usize::from(index >= FIRST_REVIEW)
}

impl TuiApp {
    fn role_scroll(&self, height: u16) -> usize {
        let selected = self
            .settings
            .selection
            .selected_role_index(settings_roles().len());
        (role_row(selected) + 1).saturating_sub(usize::from(height.saturating_sub(3)))
    }

    fn settings_approval_label_for_role(
        &self,
        role: HarnessRole,
        profile: &HarnessProfile,
    ) -> String {
        if role == HarnessRole::Explain {
            return "Read-only".into();
        }
        let label = settings_approval_label(profile);
        let ignored = match profile.harness.real_kind() {
            HarnessKind::Codex => self
                .codex_trust_evaluation
                .as_ref()
                .is_none_or(|evaluation| evaluation.affects_role(role)),
            HarnessKind::OpenCode if role == HarnessRole::WorkflowAsk => !self.opencode_ask_trusted,
            HarnessKind::OpenCode => self
                .opencode_trust_evaluation
                .as_ref()
                .is_none_or(|evaluation| evaluation.affects_role(role)),
            _ => false,
        };
        if profile.approval_policy == Some(ApprovalPolicy::FullAccess) && ignored {
            return format!("{label} (ignored)");
        }
        label
    }

    pub(in crate::tui) fn render_settings(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        let settings_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(0)])
            .split(area);
        if self.settings.page == SettingsPage::Prompts {
            self.render_settings_navigation(frame, settings_chunks[0], pane_id, tab_id);
            self.render_prompt_settings(frame, settings_chunks[1], pane_id, tab_id, pane_focused);
            return;
        }
        if self.settings.page == SettingsPage::GitHub {
            self.render_settings_navigation(frame, settings_chunks[0], pane_id, tab_id);
            self.render_github_settings(frame, settings_chunks[1], pane_id, tab_id, pane_focused);
            return;
        }
        let config_path = tui_config_path(&self.state_dir);
        let config_status = if let Some(warning) = &self.config_warning {
            format!("ignored: {warning}")
        } else if self.tui_config_present {
            "loaded".to_owned()
        } else {
            "default".to_owned()
        };
        let footer_fields =
            footer_fields_summary(&self.footer_config.fields, &self.footer_config.right_fields);
        let content = settings_chunks[1];
        // The row after the last role gives the body height, plus header and borders.
        let table_height = (role_row(settings_roles().len()) + 3) as u16;
        // Keep Preferences reachable by mouse while the role table scrolls.
        let preferences = (PREFERENCES.len() as u16 + 2).min(content.height.saturating_sub(9));
        let reserved = if self.settings.selection.is_role() {
            preferences
        } else {
            preferences.max(5)
        };
        let table_height = table_height.min(content.height.saturating_sub(reserved));
        let action_height = (PREFERENCES.len() as u16 + 2).min(content.height - table_height);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(table_height),
                Constraint::Length(action_height),
                Constraint::Length(content.height.saturating_sub(table_height + action_height)),
            ])
            .split(content);
        let roles = settings_roles()
            .iter()
            .enumerate()
            .map(|(index, info)| {
                let profile = self
                    .effective_role_profile(info.role)
                    .for_display(&self.model_catalog);
                let unspecified = match profile.harness.real_kind() {
                    HarnessKind::Antigravity => "Auto",
                    HarnessKind::OpenCode => "Default",
                    _ => "",
                };
                let model = profile
                    .model
                    .clone()
                    .unwrap_or_else(|| unspecified.to_owned());
                (index, info, profile, unspecified, model)
            })
            .collect::<Vec<_>>();
        let model_labels = model_labels(roles.iter().map(|(_, _, _, _, model)| model.as_str()));
        let mut rows = roles
            .into_iter()
            .zip(model_labels)
            .map(|((index, info, profile, unspecified, _), model)| {
                let selected =
                    pane_focused && self.settings.selection == SettingsSelection::Role(index);
                Row::new(vec![
                    Cell::from(match crate::harness_config::role_difficulty(info.role) {
                        Some(d) if chunks[0].width >= 112 => format!("{} ({})", info.id, d.range()),
                        _ if self.follows_ask(info.role) => "explain (Follow Ask)".into(),
                        _ => info.id.to_owned(),
                    }),
                    settings_cell(
                        profile.harness.display_name().to_owned(),
                        selected && self.settings.selected_column == SettingsColumn::Harness,
                        self.palette,
                    ),
                    settings_cell(
                        model,
                        selected && self.settings.selected_column == SettingsColumn::Model,
                        self.palette,
                    ),
                    settings_cell(
                        profile
                            .effort
                            .as_deref()
                            .filter(|effort| !is_default_acp_effort(profile.harness, effort))
                            .unwrap_or(unspecified)
                            .to_owned(),
                        selected && self.settings.selected_column == SettingsColumn::Effort,
                        self.palette,
                    ),
                    settings_cell(
                        if profile.harness.real_kind() == HarnessKind::Codex {
                            profile
                                .codex_service_tier
                                .map(CodexServiceTier::display_label)
                                .unwrap_or("Standard")
                                .to_owned()
                        } else if profile.harness.real_kind() == HarnessKind::OpenCode
                            && info.role != HarnessRole::Explain
                        {
                            profile
                                .opencode_agent
                                .clone()
                                .unwrap_or_else(|| "Default".into())
                        } else {
                            String::new()
                        },
                        selected && self.settings.selected_column == SettingsColumn::Speed,
                        self.palette,
                    ),
                    settings_cell(
                        self.settings_approval_label_for_role(info.role, &profile),
                        selected && self.settings.selected_column == SettingsColumn::Approval,
                        self.palette,
                    ),
                ])
            })
            .collect::<Vec<_>>();
        rows.insert(role_row(FIRST_IMPLEMENT) - 2, Row::new([""]));
        rows.insert(
            role_row(FIRST_IMPLEMENT) - 1,
            Row::new(["Plan difficulty"]).style(Style::default().add_modifier(Modifier::BOLD)),
        );
        rows.insert(role_row(FIRST_REVIEW) - 1, Row::new([""]));
        let rows = rows.into_iter().skip(self.role_scroll(chunks[0].height));
        let header = Row::new(["Role", "Harness", "Model", "Effort", "Speed", "Approval"])
            .style(Style::default().add_modifier(Modifier::BOLD));
        let table = Table::new(
            rows,
            settings_table_columns(chunks[0].width.saturating_sub(2)),
        )
        .header(header)
        .block(focused_panel_block(
            "Settings · General",
            pane_focused,
            self.palette,
        ));
        self.layout.role_panels.push(chunks[0]);
        self.push_settings_cell_hits(chunks[0], pane_id, tab_id);
        frame.render_widget(table, chunks[0]);

        let preference_area = chunks[1];
        self.layout.preference_panels.push(preference_area);
        let preference_block = panel_block("Preferences", self.palette);
        let preference_inner = preference_block.inner(preference_area);
        frame.render_widget(preference_block, preference_area);
        self.render_settings_action_panel(frame, preference_inner, pane_id, tab_id, pane_focused);

        let catalog_path = tui_model_catalog_path(&self.state_dir);
        let catalog_status = if self.model_catalog_pending {
            "refreshing".to_owned()
        } else if let Some(warning) = &self.model_catalog_warning {
            format!("warning: {warning}")
        } else if self.model_catalog_present {
            "loaded".to_owned()
        } else {
            "fallback".to_owned()
        };
        let mut lines = self.settings_status_lines(
            &config_path,
            &config_status,
            &catalog_path,
            &catalog_status,
            &footer_fields,
        );
        let agent_hint = if self.selected_settings_role() == HarnessRole::Explain {
            ""
        } else {
            "A agent · "
        };
        lines.push(Line::from(format!(
            "OpenCode · {agent_hint}F7 copy opencode auth login · F6 Check again"
        )));
        frame.render_widget(
            Paragraph::new(lines)
                .block(panel_block("Files & Status", self.palette))
                .wrap(Wrap { trim: false }),
            chunks[2],
        );
        self.render_settings_navigation(frame, settings_chunks[0], pane_id, tab_id);
    }

    pub(in crate::tui) fn settings_status_lines(
        &self,
        config_path: &Utf8Path,
        config_status: &str,
        catalog_path: &Utf8Path,
        catalog_status: &str,
        footer_fields: &str,
    ) -> Vec<Line<'static>> {
        let state_path = tui_state_path(&self.state_dir);
        let transcript_path = interactive_transcript_dir(&self.base_dir);
        let runtime_paths = format!(
            "{}  {}",
            relative_path_label(&self.state_dir, &state_path),
            relative_path_label(&self.base_dir, &transcript_path)
        );
        let connector_projection = self.connector_config_projection.snapshot();
        let connector_config = &connector_projection.config;
        let connector_status = if self.github_sync_pending {
            "refreshing".to_owned()
        } else if let Some(warning) = &self.github_sync_warning {
            format!("warning: {warning}")
        } else if let Some(warning) = self.connector_config_projection.warning() {
            format!("warning: {warning}")
        } else {
            let enabled = connector_config
                .trackers
                .values()
                .filter(|tracker| tracker.enabled)
                .count();
            if enabled == 0 {
                "disabled".to_owned()
            } else {
                format!("{enabled} tracker(s)")
            }
        };
        let automation_status = if let Some(warning) = &self.automation_warning {
            format!("warning: {warning}")
        } else if let Some(status) = &self.automation_status {
            if status.enabled {
                let errors = status
                    .rules
                    .iter()
                    .filter(|rule| rule.last_error.is_some())
                    .count();
                if errors > 0 {
                    format!("enabled: {} rule(s), {errors} error(s)", status.rules.len())
                } else {
                    format!("enabled: {} rule(s)", status.rules.len())
                }
            } else {
                "disabled".to_owned()
            }
        } else {
            "default".to_owned()
        };
        let prompt_path = crate::prompt_catalog::prompts_path(&self.state_dir);
        let prompt_status = match self.settings.prompts.catalog.as_ref() {
            Some(catalog) => {
                if catalog.warnings().is_empty() {
                    let prompt_count = catalog.family_entries().len();
                    let modified = catalog
                        .family_entries()
                        .into_iter()
                        .filter(|(_, entry)| {
                            matches!(
                                entry.status,
                                PromptEntryStatus::Modified
                                    | PromptEntryStatus::Drifted
                                    | PromptEntryStatus::Configured
                            )
                        })
                        .count();
                    format!("{prompt_count} prompts; {modified} configured/modified")
                } else {
                    format!("warning: {}", catalog.warnings().join("; "))
                }
            }
            None => "loading".to_owned(),
        };
        let preferences_line = settings_preferences_line(
            self.theme_id.clone(),
            self.icon_mode.id().to_owned(),
            self.side_panel_width,
            self.max_auto_open_panes,
            self.max_active_tasks,
            self.dashboard_max_age_hours,
            self.palette,
        );
        vec![
            settings_status_group("Config files"),
            settings_status_row(
                "  config",
                config_status,
                &relative_path_label(&self.state_dir, config_path),
                self.palette,
            ),
            settings_status_row(
                "  model catalog",
                catalog_status,
                &relative_path_label(&self.state_dir, catalog_path),
                self.palette,
            ),
            settings_status_row(
                "  prompts",
                &prompt_status,
                &relative_path_label(&self.state_dir, &prompt_path),
                self.palette,
            ),
            settings_status_group("Runtime files"),
            settings_status_row("  locations", "runtime", &runtime_paths, self.palette),
            settings_status_row(
                "  connectors",
                &connector_status,
                &relative_path_label(
                    &self.state_dir,
                    &forgra_root(&self.state_dir).join("connectors"),
                ),
                self.palette,
            ),
            settings_status_row(
                "  automation",
                &automation_status,
                &relative_path_label(
                    &self.state_dir,
                    &crate::automation::automation_state_path(&self.state_dir),
                ),
                self.palette,
            ),
            preferences_line,
            Line::from(vec![
                Span::styled("  footer ", self.palette.muted_style()),
                Span::styled(
                    footer_fields.to_owned(),
                    settings_status_style("active", self.palette),
                ),
            ]),
        ]
    }

    pub(in crate::tui) fn push_settings_cell_hits(
        &mut self,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        let inner = inner_panel_rect(area);
        if inner.height < 2 || inner.width == 0 {
            return;
        }
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .spacing(1)
            .constraints(settings_table_columns(inner.width))
            .split(inner);
        for role_index in 0..settings_roles().len() {
            let Some(row) = role_row(role_index).checked_sub(self.role_scroll(area.height)) else {
                continue;
            };
            let y = inner.y.saturating_add(1).saturating_add(row as u16);
            if y >= inner.y.saturating_add(inner.height) {
                break;
            }
            for (column, rect) in [
                (SettingsColumn::Harness, columns[1]),
                (SettingsColumn::Model, columns[2]),
                (SettingsColumn::Effort, columns[3]),
                (SettingsColumn::Speed, columns[4]),
                (SettingsColumn::Approval, columns[5]),
            ] {
                self.layout.main_content_hits.push(MainContentHit {
                    pane_id,
                    tab_id,
                    scope: TaskDetailHitScope::Tab,
                    area: Rect {
                        x: rect.x,
                        y,
                        width: rect.width,
                        height: 1,
                    },
                    kind: MainContentHitKind::SettingsCell { role_index, column },
                });
            }
        }
    }

    fn render_settings_action_panel(
        &mut self,
        frame: &mut Frame<'_>,
        inner: Rect,
        pane_id: u64,
        tab_id: u64,
        pane_focused: bool,
    ) {
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let height = usize::from(inner.height);
        let selected = PREFERENCES.iter().position(|row| {
            matches!(row, PreferenceRow::Control(_, action)
                if self.settings.selection == SettingsSelection::Action(*action))
        });
        let start = (selected.unwrap_or(0) + 1).saturating_sub(height);
        let column = usize::from(preference_column(inner.width));
        for (index, row) in PREFERENCES.iter().enumerate().skip(start).take(height) {
            let rect = Rect::new(inner.x, inner.y + (index - start) as u16, inner.width, 1);
            let line = match *row {
                PreferenceRow::Heading(title) => Line::styled(
                    title,
                    Style::default()
                        .fg(self.palette.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                PreferenceRow::Control(label, action) => {
                    let line = self.settings_action_line(
                        label,
                        action,
                        pane_focused && selected == Some(index),
                        column,
                        usize::from(inner.width),
                    );
                    let mut area = rect;
                    if action == SettingsAction::SaveGlobalDefaults {
                        area.x = rect.x.saturating_add(2);
                        area.width = line.width().min(rect.width as usize).saturating_sub(2) as u16;
                    }
                    self.layout.main_content_hits.push(MainContentHit {
                        pane_id,
                        tab_id,
                        scope: TaskDetailHitScope::Tab,
                        area,
                        kind: MainContentHitKind::SettingsAction(action),
                    });
                    line
                }
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
    }

    fn settings_action_line(
        &self,
        label: &str,
        action: SettingsAction,
        selected: bool,
        column: usize,
        width: usize,
    ) -> Line<'static> {
        let style = preference_row_style(selected, self.palette);
        let (value, picker, hint) = match action {
            SettingsAction::MaxActiveTasks => (
                PreferenceValue::Plain(
                    self.max_active_tasks_config
                        .unwrap_or(self.max_active_tasks)
                        .to_string(),
                ),
                false,
                self.max_active_tasks_config.is_none().then_some("default"),
            ),
            SettingsAction::DashboardTaskAge => (
                PreferenceValue::Plain(dashboard_max_age_summary_label(
                    self.dashboard_max_age_hours,
                )),
                false,
                self.dashboard_max_age_hours_config
                    .is_none()
                    .then_some("default"),
            ),
            SettingsAction::ReviewEffort => (
                PreferenceValue::Plain(
                    self.forgra_config
                        .review
                        .rework_effort
                        .unwrap_or_default()
                        .label()
                        .to_owned(),
                ),
                true,
                None,
            ),
            SettingsAction::MinimumReviewImpact => (
                PreferenceValue::Plain(format!("{:?}", self.forgra_config.review.minimum_impact)),
                true,
                Some("Findings below the minimum are optional."),
            ),
            SettingsAction::SaveGlobalDefaults => {
                let title = truncate_display_width(label, width.saturating_sub(4));
                return Line::styled(format!("  [{title}]"), style);
            }
            SettingsAction::RerunOnboarding => {
                (PreferenceValue::Plain("rerun".to_owned()), false, None)
            }
            SettingsAction::LabelDefinitions => (PreferenceValue::LabelDefinitions, false, None),
            _ => unreachable!("GitHub actions have a separate page"),
        };

        let label = truncate_display_width(label, column.saturating_sub(3));
        let prefix = if column >= 3 {
            format!("  {label:<padding$}", padding = column - 2)
        } else {
            " ".repeat(column)
        };
        let available = width - column;
        let arrow = if picker && available >= 5 { " ▾" } else { "" };
        let value_budget = available.saturating_sub(2 + display_width(arrow));
        let mut spans = Vec::new();
        spans.push(Span::styled(prefix, style));
        spans.push(Span::styled("[", style));
        match value {
            PreferenceValue::Plain(value) => {
                let value = truncate_display_width(&value, value_budget);
                if !value.is_empty() {
                    spans.push(Span::styled(value, style));
                }
            }
            PreferenceValue::LabelDefinitions => spans.extend(label_definition_value_spans(
                &self.label_definitions,
                style,
                value_budget,
            )),
        }
        spans.push(Span::styled(format!("{arrow}]"), style));
        let mut line = Line::from(spans);
        if let Some(hint) = hint
            && line.width() + 2 + display_width(hint) <= width
        {
            line.push_span(Span::styled(
                format!("  {hint}"),
                self.palette.muted_style(),
            ));
        }
        line
    }
}

fn label_definition_value_spans(
    definitions: &[ConfiguredLabel<Color>],
    row_style: Style,
    max_width: usize,
) -> Vec<Span<'static>> {
    if definitions.is_empty() {
        let text = truncate_display_width("none", max_width);
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![Span::styled(text, row_style)]
        };
    }

    let entries_width = definitions
        .iter()
        .map(|definition| 2 + display_width(&definition.name))
        .sum::<usize>()
        + 2 * (definitions.len() - 1);
    let mut spans = Vec::new();
    if entries_width <= max_width {
        for (index, definition) in definitions.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled("  ", row_style));
            }
            push_label_definition_spans(&mut spans, definition, row_style);
        }
        return spans;
    }

    // Entries will be omitted, so reserve one column for a visible ellipsis.
    let complete_capacity = max_width.saturating_sub(1);
    let mut used = 0;
    let mut complete = 0;
    for definition in definitions {
        let separator_width = if complete > 0 { 2 } else { 0 };
        let entry_width = separator_width + 2 + display_width(&definition.name);
        if used + entry_width > complete_capacity {
            break;
        }
        if complete > 0 {
            spans.push(Span::styled("  ", row_style));
        }
        push_label_definition_spans(&mut spans, definition, row_style);
        used += entry_width;
        complete += 1;
    }
    if complete > 0 {
        spans.push(Span::styled("…", row_style));
        return spans;
    }

    // Even the first complete entry plus the ellipsis does not fit; keep its
    // square and truncate the name by display width instead of orphaning it.
    let first = &definitions[0];
    if max_width == 0 {
        return spans;
    }
    let square_style = row_style.patch(Style::default().fg(first.color));
    spans.push(Span::styled("■", square_style));
    if max_width == 1 {
        return spans;
    }
    let name_budget = if max_width == 2 { 1 } else { max_width - 2 };
    let name = truncate_display_width_with_ellipsis(&first.name, name_budget);
    if max_width > 2 {
        spans.push(Span::styled(" ", row_style));
    }
    if !name.is_empty() {
        spans.push(Span::styled(name, row_style));
    }
    spans
}

fn push_label_definition_spans(
    spans: &mut Vec<Span<'static>>,
    definition: &ConfiguredLabel<Color>,
    row_style: Style,
) {
    let square_style = row_style.patch(Style::default().fg(definition.color));
    spans.push(Span::styled("■", square_style));
    spans.push(Span::styled(" ", row_style));
    spans.push(Span::styled(definition.name.clone(), row_style));
}

fn truncate_display_width_with_ellipsis(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let target_width = max_width - 1;
    let mut truncated = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + width > target_width {
            break;
        }
        truncated.push(ch);
        used += width;
    }
    truncated.push('…');
    truncated
}
