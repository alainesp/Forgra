use super::*;

impl TuiApp {
    fn settings_approval_label_for_role(
        &self,
        role: HarnessRole,
        profile: &HarnessProfile,
    ) -> String {
        if role == HarnessRole::Fast {
            return "Read-only".to_owned();
        }
        let label = settings_approval_label(profile);
        if profile.harness == HarnessKind::Codex
            && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
            && self
                .codex_trust_evaluation
                .as_ref()
                .is_some_and(|evaluation| evaluation.affects_role(role))
        {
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
        let table_height = settings_roles()
            .len()
            .saturating_add(3)
            .min(usize::from(u16::MAX)) as u16;
        let action_height = settings_action_panel_height();
        let status_height = if content.height
            >= table_height
                .saturating_add(action_height)
                .saturating_add(12)
        {
            12
        } else {
            4
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(table_height),
                Constraint::Length(action_height),
                Constraint::Length(status_height),
            ])
            .split(content);
        let rows = settings_roles()
            .iter()
            .enumerate()
            .map(|(index, info)| {
                let profile = self
                    .effective_role_profile(info.role)
                    .for_display(&self.model_catalog);
                let unspecified = if profile.harness.real_kind() == HarnessKind::Antigravity {
                    "Auto"
                } else {
                    ""
                };
                let selected =
                    pane_focused && self.settings.selection == SettingsSelection::Role(index);
                Row::new(vec![
                    Cell::from(info.id.to_owned()),
                    settings_cell(
                        if info.role == HarnessRole::Fast
                            && !self.forgra_config.implement_eta.enabled
                        {
                            "Off".to_owned()
                        } else {
                            profile.harness.display_name().to_owned()
                        },
                        selected && self.settings.selected_column == SettingsColumn::Harness,
                        self.palette,
                    ),
                    settings_cell(
                        model_label(profile.model.as_deref().unwrap_or(unspecified)),
                        selected && self.settings.selected_column == SettingsColumn::Model,
                        self.palette,
                    ),
                    settings_cell(
                        profile.effort.as_deref().unwrap_or(unspecified).to_owned(),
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
        self.push_settings_cell_hits(chunks[0], pane_id, tab_id);
        frame.render_widget(table, chunks[0]);

        let preference_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(40)])
            .split(chunks[1]);
        let preference_area = preference_chunks[0];
        let git_area = preference_chunks[1];

        let preference_block = panel_block("Preferences", self.palette);
        let preference_inner = preference_block.inner(preference_area);
        frame.render_widget(preference_block, preference_area);
        self.render_settings_action_panel(
            frame,
            preference_inner,
            pane_id,
            tab_id,
            SettingsActionSection::Preferences,
            pane_focused,
        );

        let git_block = panel_block("Git", self.palette);
        let git_inner = git_block.inner(git_area);
        frame.render_widget(git_block, git_area);
        self.render_settings_action_panel(
            frame,
            git_inner,
            pane_id,
            tab_id,
            SettingsActionSection::Git,
            pane_focused,
        );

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
        let lines = self.settings_status_lines(
            &config_path,
            &config_status,
            &catalog_path,
            &catalog_status,
            &footer_fields,
        );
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
            let y = inner.y.saturating_add(1).saturating_add(role_index as u16);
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
        section: SettingsActionSection,
        pane_focused: bool,
    ) {
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let descriptors = settings_action_descriptors()
            .iter()
            .filter(|descriptor| descriptor.section == section)
            .collect::<Vec<_>>();
        for descriptor in &descriptors {
            let Some(rect) = settings_action_rect(inner, descriptor) else {
                continue;
            };
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: rect,
                kind: MainContentHitKind::SettingsAction(descriptor.action),
            });
            if section == SettingsActionSection::Preferences {
                let selected = pane_focused
                    && self.settings.selection == SettingsSelection::Action(descriptor.action);
                frame.render_widget(
                    Paragraph::new(self.settings_action_line(descriptor.action, selected)),
                    rect,
                );
            }
        }
        if section == SettingsActionSection::Preferences {
            return;
        }
        for visual_row in 0..settings_panel_display_rows(section) {
            if inner.height <= visual_row {
                break;
            }
            let row_descriptors = descriptors
                .iter()
                .copied()
                .filter(|descriptor| descriptor.visual_row == visual_row)
                .collect::<Vec<_>>();
            if row_descriptors.is_empty() {
                continue;
            }
            frame.render_widget(
                Paragraph::new(self.settings_action_row_line(&row_descriptors, pane_focused)),
                Rect {
                    x: inner.x,
                    y: inner.y.saturating_add(visual_row),
                    width: inner.width,
                    height: 1,
                },
            );
        }
    }

    fn settings_action_row_line(
        &self,
        descriptors: &[&SettingsActionDescriptor],
        pane_focused: bool,
    ) -> Line<'static> {
        let mut spans = Vec::new();
        for (index, descriptor) in descriptors.iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw("  "));
            }
            let selected = pane_focused
                && self.settings.selection == SettingsSelection::Action(descriptor.action);
            spans.extend(self.settings_action_line(descriptor.action, selected).spans);
        }
        Line::from(spans)
    }

    fn settings_action_line(&self, action: SettingsAction, selected: bool) -> Line<'static> {
        let style = preference_row_style(selected, self.palette);
        match action {
            SettingsAction::MaxActiveTasks => Line::from(vec![
                Span::styled("Max active tasks", style),
                Span::styled("  ", style),
                Span::styled(max_active_task_label(self), style),
            ]),
            SettingsAction::DashboardTaskAge => Line::from(vec![
                Span::styled("Dashboard task age", style),
                Span::styled("  ", style),
                Span::styled(dashboard_max_age_label(self), style),
            ]),
            SettingsAction::RerunOnboarding => Line::from(vec![
                Span::styled("First-use onboarding", style),
                Span::styled("  ", style),
                Span::styled("rerun", style),
            ]),
            SettingsAction::LabelDefinitions => Line::from(vec![
                Span::styled("Label definitions", style),
                Span::styled("  ", style),
                Span::styled(label_definitions_summary(&self.label_definitions), style),
            ]),
            SettingsAction::GitRemotePushAfterTaskDelivery => Line::from(vec![
                Span::styled("Remote Push", style),
                Span::styled("  ", style),
                Span::styled(
                    remote_push_after_task_delivery_label(self.remote_push_after_task_delivery),
                    style,
                ),
            ]),
            SettingsAction::GitHubEnabled => Line::from(vec![
                Span::styled("Sync", style),
                Span::styled("  ", style),
                Span::styled(
                    if self.github_settings.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    },
                    style,
                ),
            ]),
            SettingsAction::GitHubSyncNow => Line::from(vec![
                Span::styled("Manual", style),
                Span::styled("  ", style),
                Span::styled(
                    if self.github_sync_pending {
                        "syncing"
                    } else {
                        "sync now"
                    },
                    style,
                ),
            ]),
            SettingsAction::GitHubRepo => Line::from(vec![
                Span::styled("Repo", style),
                Span::styled("  ", style),
                Span::styled(github_repo_label(&self.github_settings), style),
            ]),
            SettingsAction::GitHubAutoStartLabel => Line::from(vec![
                Span::styled("Auto-start", style),
                Span::styled("  ", style),
                Span::styled(
                    self.github_settings
                        .auto_start_label
                        .as_deref()
                        .unwrap_or("off")
                        .to_owned(),
                    style,
                ),
            ]),
            SettingsAction::GitHubDefaultWorkflow => Line::from(vec![
                Span::styled("Wf", style),
                Span::styled(" ", style),
                Span::styled(self.github_settings.default_workflow_id.clone(), style),
            ]),
            SettingsAction::GitHubCreateLabels => Line::from(vec![
                Span::styled("Labels", style),
                Span::styled(" ", style),
                Span::styled(github_create_labels_label(&self.github_settings), style),
            ]),
            SettingsAction::GitHubPrMode => Line::from(vec![
                Span::styled("PR", style),
                Span::styled("  ", style),
                Span::styled(github_pr_mode_label(self.github_settings.pr_mode), style),
            ]),
            SettingsAction::GitHubPrBase => Line::from(vec![
                Span::styled("Base", style),
                Span::styled("  ", style),
                Span::styled(
                    self.github_settings
                        .pr_base_branch
                        .as_deref()
                        .unwrap_or("repo default")
                        .to_owned(),
                    style,
                ),
            ]),
        }
    }
}

fn settings_action_rect(inner: Rect, descriptor: &SettingsActionDescriptor) -> Option<Rect> {
    if inner.height <= descriptor.visual_row || inner.width == 0 {
        return None;
    }
    let left_width = inner.width / 2;
    let right_width = inner.width.saturating_sub(left_width);
    let (x, width) = match descriptor.slot {
        SettingsActionSlot::Full => (inner.x, inner.width),
        SettingsActionSlot::Left => (inner.x, left_width),
        SettingsActionSlot::Right => (inner.x.saturating_add(left_width), right_width),
    };
    (width > 0).then_some(Rect {
        x,
        y: inner.y.saturating_add(descriptor.visual_row),
        width,
        height: 1,
    })
}
