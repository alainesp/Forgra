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
        .unwrap_or(4)
        .max(display_width(AUTO_REWORK_LABELS[0]) as u16 + 4);
    width
        .saturating_sub(reserved)
        .clamp(6, 25)
        .min(width.saturating_sub(5))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsCellKind {
    Plain,
    Speed,
    Approval,
}

struct SettingsRoleDisplay {
    harness: String,
    model: String,
    effort: String,
    speed: String,
    approval: String,
}

impl SettingsRoleDisplay {
    fn value(&self, column: SettingsColumn) -> &str {
        match column {
            SettingsColumn::Harness => &self.harness,
            SettingsColumn::Model => &self.model,
            SettingsColumn::Effort => &self.effort,
            SettingsColumn::Speed => &self.speed,
            SettingsColumn::Approval => &self.approval,
        }
    }
}

fn compact_speed_label(full: &str, width: usize) -> Option<&'static str> {
    match full {
        "Standard" if width >= 3 => Some("Std"),
        "UltraFast" if width >= 5 => Some("Ultra"),
        "UltraFast" => Some("Ult"),
        _ => None,
    }
}

fn compact_approval_label(full: &str, width: usize) -> Option<&'static str> {
    match full {
        "Ask the User" => Some("Ask"),
        "Auto (Conservative)" => Some(if width >= 8 {
            "Auto (C)"
        } else if width >= 6 {
            "Auto C"
        } else {
            "AutC"
        }),
        "Auto (Native)" => Some(if width >= 8 {
            "Auto (N)"
        } else if width >= 6 {
            "Auto N"
        } else {
            "AutN"
        }),
        "Full Access" => Some(if width >= 4 { "Full" } else { "Ful" }),
        "Full Access (ignored)" => Some(if width >= 14 {
            "Full (ignored)"
        } else if width >= 12 {
            "Full ignored"
        } else if width >= 10 {
            "Full (ign)"
        } else if width >= 7 {
            "ignored"
        } else {
            "ignor"
        }),
        "Read-only" => Some(if width >= 2 { "RO" } else { "R" }),
        _ => None,
    }
}

fn fit_settings_cell(full: &str, width: usize, kind: SettingsCellKind) -> String {
    if display_width(full) <= width {
        return full.to_owned();
    }
    let compact = match kind {
        SettingsCellKind::Speed => compact_speed_label(full, width),
        SettingsCellKind::Approval => compact_approval_label(full, width),
        SettingsCellKind::Plain => None,
    };
    let candidate = compact.unwrap_or(full);
    truncate_display_width(candidate, width)
}

fn settings_cell_kind(column: SettingsColumn) -> SettingsCellKind {
    match column {
        SettingsColumn::Speed => SettingsCellKind::Speed,
        SettingsColumn::Approval => SettingsCellKind::Approval,
        SettingsColumn::Harness | SettingsColumn::Model | SettingsColumn::Effort => {
            SettingsCellKind::Plain
        }
    }
}

fn difficulty_header_label(column: SettingsColumn, width: usize) -> String {
    let label = match column {
        SettingsColumn::Harness => {
            if width >= display_width("Harness") {
                "Harness"
            } else {
                "Harn."
            }
        }
        SettingsColumn::Model => "Model",
        SettingsColumn::Effort => "Effort",
        SettingsColumn::Speed => {
            if width >= display_width("Speed") {
                "Speed"
            } else {
                "Spd"
            }
        }
        SettingsColumn::Approval => {
            if width >= display_width("Approval") {
                "Approval"
            } else {
                "Appr."
            }
        }
    };
    truncate_display_width(label, width)
}

fn settings_column_kind(role_index: usize, column: SettingsColumn) -> SettingsCellKind {
    if settings_role_position(role_index).is_some() {
        settings_cell_kind(column)
    } else {
        SettingsCellKind::Plain
    }
}

struct SettingsLineBuilder {
    width: u16,
    x: u16,
    spans: Vec<Span<'static>>,
}

impl SettingsLineBuilder {
    fn new(width: u16) -> Self {
        Self {
            width,
            x: 0,
            spans: Vec::new(),
        }
    }

    fn pad_to(&mut self, target: u16) {
        let target = target.min(self.width);
        if target > self.x {
            self.spans
                .push(Span::raw(" ".repeat(usize::from(target - self.x))));
            self.x = target;
        }
    }

    fn push_cell(&mut self, rect: SettingsColumnRect, text: &str, style: Style) {
        if rect.x >= self.width {
            return;
        }
        let available = rect.width.min(self.width.saturating_sub(rect.x));
        if available == 0 {
            return;
        }
        self.pad_to(rect.x);
        let text = truncate_display_width(text, usize::from(available));
        let padded = pad_display_width(&text, usize::from(available));
        self.spans.push(Span::styled(padded, style));
        self.x = self.x.saturating_add(available);
    }

    fn push_text_at(&mut self, x: u16, text: &str, style: Style) -> u16 {
        if x >= self.width {
            return 0;
        }
        self.pad_to(x);
        let available = usize::from(self.width.saturating_sub(x));
        let text = truncate_display_width(text, available);
        let used = display_width(&text) as u16;
        if !text.is_empty() {
            self.spans.push(Span::styled(text, style));
            self.x = self.x.saturating_add(used);
        }
        used
    }

    fn finish(mut self) -> Line<'static> {
        self.pad_to(self.width);
        Line::from(self.spans)
    }
}

fn centered_text_start(start: u16, width: u16, text_width: u16) -> u16 {
    start.saturating_add(width.saturating_sub(text_width) / 2)
}

fn side_block_rect(columns: &[SettingsColumnRect; 5]) -> SettingsColumnRect {
    let first = columns[0];
    let last = columns[4];
    SettingsColumnRect {
        x: first.x,
        width: last.x.saturating_add(last.width).saturating_sub(first.x),
    }
}

impl TuiApp {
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

    fn settings_role_displays(&self) -> Vec<SettingsRoleDisplay> {
        let raw = settings_roles()
            .iter()
            .map(|info| {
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
                (info, profile, unspecified, model)
            })
            .collect::<Vec<_>>();
        let model_labels = model_labels(raw.iter().map(|(_, _, _, model)| model.as_str()));
        raw.into_iter()
            .zip(model_labels)
            .map(|((info, profile, unspecified, _), model)| {
                let effort = profile
                    .effort
                    .as_deref()
                    .filter(|effort| !is_default_acp_effort(profile.harness, effort))
                    .unwrap_or(unspecified)
                    .to_owned();
                let speed = if profile.harness.real_kind() == HarnessKind::Codex {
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
                };
                SettingsRoleDisplay {
                    harness: profile.harness.display_name().to_owned(),
                    model,
                    effort,
                    speed,
                    approval: self.settings_approval_label_for_role(info.role, &profile),
                }
            })
            .collect()
    }

    fn settings_panel_titles(
        &self,
        layout: &SettingsTableFrame,
        displays: &[SettingsRoleDisplay],
    ) -> (String, String) {
        const GENERAL: &str = "Settings · General";
        const DIFFICULTY: &str = "Plan Difficulty";
        let defaults = || (GENERAL.to_owned(), DIFFICULTY.to_owned());
        let SettingsSelection::Role(role_index) = self.settings.selection else {
            return defaults();
        };
        let Some(cell) = layout.cells.iter().find(|cell| {
            cell.role_index == role_index && cell.column == self.settings.selected_column
        }) else {
            return defaults();
        };
        let Some(display) = displays.get(role_index) else {
            return defaults();
        };
        let column = self.settings.selected_column;
        let full = display.value(column);
        let fitted = fit_settings_cell(
            full,
            usize::from(cell.width),
            settings_column_kind(role_index, column),
        );
        if fitted == full {
            return defaults();
        }
        let field = column.label();
        if let Some((difficulty, side)) = settings_role_position(role_index) {
            (
                GENERAL.to_owned(),
                format!(
                    "{DIFFICULTY} · {} · {} · {field}: {full}",
                    side.label(),
                    difficulty.name()
                ),
            )
        } else if let Some(info) = settings_roles().get(role_index) {
            (
                format!("{GENERAL} · {} · {field}: {full}", info.id),
                DIFFICULTY.to_owned(),
            )
        } else {
            defaults()
        }
    }

    fn render_settings_general_lines(
        &self,
        layout: &SettingsTableFrame,
        displays: &[SettingsRoleDisplay],
        pane_focused: bool,
    ) -> Vec<Line<'static>> {
        let inner = layout.general_inner;
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let selection_style = self.palette.selection_style();
        let mut lines = Vec::with_capacity(usize::from(inner.height));
        for row in &layout.general_rows {
            let mut builder = SettingsLineBuilder::new(inner.width);
            match *row {
                SettingsTableRow::GeneralHeader => {
                    let labels = ["Role", "Harness", "Model", "Effort", "Speed", "Approval"];
                    for (rect, label) in layout.general.cells.into_iter().zip(labels) {
                        builder.push_cell(rect, label, bold);
                    }
                }
                SettingsTableRow::GeneralRole { role_index } => {
                    let info = &settings_roles()[role_index];
                    let role_label = if self.follows_ask(info.role) {
                        "explain (Follow Ask)".to_owned()
                    } else {
                        info.id.to_owned()
                    };
                    builder.push_cell(layout.general.cells[0], &role_label, Style::default());
                    if let Some(display) = displays.get(role_index) {
                        let selected_role = pane_focused
                            && self.settings.selection == SettingsSelection::Role(role_index);
                        for (index, column) in [
                            SettingsColumn::Harness,
                            SettingsColumn::Model,
                            SettingsColumn::Effort,
                            SettingsColumn::Speed,
                            SettingsColumn::Approval,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let value = display.value(column);
                            let selected = selected_role && self.settings.selected_column == column;
                            builder.push_cell(
                                layout.general.cells[index + 1],
                                value,
                                if selected {
                                    selection_style
                                } else {
                                    Style::default()
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
            lines.push(builder.finish());
        }
        lines
    }

    fn render_settings_difficulty_lines(
        &self,
        layout: &SettingsTableFrame,
        displays: &[SettingsRoleDisplay],
        pane_focused: bool,
    ) -> Vec<Line<'static>> {
        let inner = layout.difficulty_inner;
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let divider_style = self.palette.muted_style();
        let selection_style = self.palette.selection_style();
        let mut lines = Vec::with_capacity(usize::from(inner.height));
        for row in &layout.difficulty_rows {
            let mut builder = SettingsLineBuilder::new(inner.width);
            match *row {
                SettingsTableRow::DifficultyHeaderTop => {
                    let Some(paired) = layout.paired else {
                        lines.push(builder.finish());
                        continue;
                    };
                    let implement_block = side_block_rect(&paired.implement);
                    let implement_width = display_width("Implement") as u16;
                    builder.push_text_at(
                        centered_text_start(
                            implement_block.x,
                            implement_block.width,
                            implement_width,
                        ),
                        "Implement",
                        bold,
                    );
                    builder.push_text_at(paired.divider_x, "│", divider_style);
                    let review_block = side_block_rect(&paired.review);
                    let review_width = display_width("Review") as u16;
                    builder.push_text_at(
                        centered_text_start(review_block.x, review_block.width, review_width),
                        "Review",
                        bold,
                    );
                }
                SettingsTableRow::DifficultyHeaderFields => match layout.mode {
                    SettingsLayoutMode::Paired => {
                        if let Some(paired) = layout.paired {
                            builder.push_cell(paired.tier, "Tier", bold);
                            builder.push_cell(paired.score, "Score", bold);
                            for index in 0..5 {
                                let column = SettingsColumn::from_index(index);
                                let implement_rect = paired.implement[index];
                                let label = difficulty_header_label(
                                    column,
                                    usize::from(implement_rect.width),
                                );
                                builder.push_cell(implement_rect, &label, bold);
                            }
                            builder.push_text_at(paired.divider_x, "│", divider_style);
                            for index in 0..5 {
                                let column = SettingsColumn::from_index(index);
                                let review_rect = paired.review[index];
                                let label =
                                    difficulty_header_label(column, usize::from(review_rect.width));
                                builder.push_cell(review_rect, &label, bold);
                            }
                        }
                    }
                    SettingsLayoutMode::Stacked => {
                        if let Some(stacked) = layout.stacked {
                            builder.push_cell(stacked.tier, "Tier", bold);
                            if stacked.score_visible {
                                builder.push_cell(stacked.score, "Score", bold);
                            }
                            builder.push_cell(stacked.role, "Role", bold);
                            for index in 0..5 {
                                let column = SettingsColumn::from_index(index);
                                let rect = stacked.fields[index];
                                let label =
                                    difficulty_header_label(column, usize::from(rect.width));
                                builder.push_cell(rect, &label, bold);
                            }
                        }
                    }
                },
                SettingsTableRow::DifficultyPair {
                    difficulty,
                    implement_index,
                    review_index,
                } => {
                    if let Some(paired) = layout.paired {
                        builder.push_cell(paired.tier, difficulty.name(), Style::default());
                        builder.push_cell(paired.score, difficulty.range(), Style::default());
                        for (side_index, role_index) in
                            [implement_index, review_index].into_iter().enumerate()
                        {
                            let side_columns = if side_index == 0 {
                                paired.implement
                            } else {
                                paired.review
                            };
                            if let Some(display) = displays.get(role_index) {
                                let selected_role = pane_focused
                                    && self.settings.selection
                                        == SettingsSelection::Role(role_index);
                                for (index, rect) in side_columns.iter().copied().enumerate() {
                                    let column = SettingsColumn::from_index(index);
                                    let fitted = fit_settings_cell(
                                        display.value(column),
                                        usize::from(rect.width),
                                        settings_cell_kind(column),
                                    );
                                    let selected =
                                        selected_role && self.settings.selected_column == column;
                                    builder.push_cell(
                                        rect,
                                        &fitted,
                                        if selected {
                                            selection_style
                                        } else {
                                            Style::default()
                                        },
                                    );
                                }
                            }
                            if side_index == 0 {
                                builder.push_text_at(paired.divider_x, "│", divider_style);
                            }
                        }
                    }
                }
                SettingsTableRow::DifficultyStacked {
                    difficulty,
                    role_index,
                    side,
                    show_difficulty,
                } => {
                    if let Some(stacked) = layout.stacked {
                        if show_difficulty {
                            builder.push_cell(stacked.tier, difficulty.name(), Style::default());
                            if stacked.score_visible {
                                builder.push_cell(
                                    stacked.score,
                                    difficulty.range(),
                                    Style::default(),
                                );
                            }
                        } else {
                            builder.push_cell(stacked.tier, "", Style::default());
                            if stacked.score_visible {
                                builder.push_cell(stacked.score, "", Style::default());
                            }
                        }
                        builder.push_cell(stacked.role, side.label(), Style::default());
                        if let Some(display) = displays.get(role_index) {
                            let selected_role = pane_focused
                                && self.settings.selection == SettingsSelection::Role(role_index);
                            for (index, column) in [
                                SettingsColumn::Harness,
                                SettingsColumn::Model,
                                SettingsColumn::Effort,
                                SettingsColumn::Speed,
                                SettingsColumn::Approval,
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let rect = stacked.fields[index];
                                let fitted = fit_settings_cell(
                                    display.value(column),
                                    usize::from(rect.width),
                                    settings_cell_kind(column),
                                );
                                let selected =
                                    selected_role && self.settings.selected_column == column;
                                builder.push_cell(
                                    rect,
                                    &fitted,
                                    if selected {
                                        selection_style
                                    } else {
                                        Style::default()
                                    },
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
            lines.push(builder.finish());
        }
        lines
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
        let layout_mode = settings_layout_mode(content.width.saturating_sub(2));
        self.settings.layout_mode = layout_mode;
        self.settings_sync_selected_side();
        let displays = self.settings_role_displays();
        let layout = SettingsTableFrame::compute(
            content,
            self.settings.selection,
            self.settings.selected_side,
        );
        self.settings.layout_mode = layout.mode;
        let (general_title, difficulty_title) = self.settings_panel_titles(&layout, &displays);
        let selected_is_general = matches!(
            self.settings.selection,
            SettingsSelection::Role(index) if settings_general_role_index(index).is_some()
        );
        let selected_is_difficulty = matches!(
            self.settings.selection,
            SettingsSelection::Role(index) if settings_role_position(index).is_some()
        );
        let selected_is_preferences = !self.settings.selection.is_role();

        if layout.general_area.width > 0 && layout.general_area.height > 0 {
            frame.render_widget(
                focused_panel_block(
                    general_title,
                    pane_focused && selected_is_general,
                    self.palette,
                ),
                layout.general_area,
            );
            let lines = self.render_settings_general_lines(&layout, &displays, pane_focused);
            if layout.general_inner.width > 0 && layout.general_inner.height > 0 {
                frame.render_widget(Paragraph::new(lines), layout.general_inner);
            }
        }
        self.layout.role_panels.push(layout.general_area);

        if layout.difficulty_area.width > 0 && layout.difficulty_area.height > 0 {
            frame.render_widget(
                focused_panel_block(
                    difficulty_title,
                    pane_focused && selected_is_difficulty,
                    self.palette,
                ),
                layout.difficulty_area,
            );
            let lines = self.render_settings_difficulty_lines(&layout, &displays, pane_focused);
            if layout.difficulty_inner.width > 0 && layout.difficulty_inner.height > 0 {
                frame.render_widget(Paragraph::new(lines), layout.difficulty_inner);
            }
        }
        self.layout.role_panels.push(layout.difficulty_area);

        for cell in &layout.cells {
            self.layout.main_content_hits.push(MainContentHit {
                pane_id,
                tab_id,
                scope: TaskDetailHitScope::Tab,
                area: cell.area,
                kind: MainContentHitKind::SettingsCell {
                    role_index: cell.role_index,
                    column: cell.column,
                },
            });
        }

        let preference_area = layout.preference_area;
        self.layout.preference_panels.push(preference_area);
        let preference_block = focused_panel_block(
            "Preferences",
            pane_focused && selected_is_preferences,
            self.palette,
        );
        let preference_inner = preference_block.inner(preference_area);
        if preference_area.width > 0 && preference_area.height > 0 {
            frame.render_widget(preference_block, preference_area);
        }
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
        if layout.files_area.width > 0 && layout.files_area.height > 0 {
            frame.render_widget(
                Paragraph::new(lines)
                    .block(panel_block("Files & Status", self.palette))
                    .wrap(Wrap { trim: false }),
                layout.files_area,
            );
        }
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
        } else if let Some(warning) = &self.connector_config_projection.warning() {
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
                    let disabled = action.requires_review() && !self.settings_review_enabled();
                    let line = self.settings_action_line(
                        label,
                        action,
                        pane_focused && selected == Some(index),
                        column,
                        usize::from(inner.width),
                    );
                    if !disabled {
                        let mut area = rect;
                        if action == SettingsAction::SaveGlobalDefaults {
                            area.x = rect.x.saturating_add(2);
                            area.width =
                                line.width().min(rect.width as usize).saturating_sub(2) as u16;
                        }
                        self.layout.main_content_hits.push(MainContentHit {
                            pane_id,
                            tab_id,
                            scope: TaskDetailHitScope::Tab,
                            area,
                            kind: MainContentHitKind::SettingsAction(action),
                        });
                    }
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
        let review_disabled = action.requires_review() && !self.settings_review_enabled();
        let style = if review_disabled {
            self.palette.muted_style()
        } else {
            preference_row_style(selected, self.palette)
        };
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
            SettingsAction::AutoReviewReworks => (
                PreferenceValue::Plain(
                    AUTO_REWORK_LABELS[self.forgra_config.review.max_auto_reworks.count()]
                        .to_owned(),
                ),
                !review_disabled,
                None,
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
                !review_disabled,
                None,
            ),
            SettingsAction::MinimumReviewImpact => (
                PreferenceValue::Plain(self.forgra_config.review.minimum_impact.label().to_owned()),
                true,
                Some(if self.forgra_config.review.minimum_impact.is_disabled() {
                    "Tests proceed directly to Git."
                } else {
                    "Findings below the minimum are optional."
                }),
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
