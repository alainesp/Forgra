use super::*;
use crate::prompt_catalog::{
    PromptTemplateTokenKind, classify_template_tokens, referenced_variables_in_template,
};

pub(super) fn format_char_limit(max_chars: usize, icon_mode: IconMode) -> String {
    let le = if icon_mode == IconMode::Ascii {
        "<="
    } else {
        "≤"
    };
    if max_chars >= 1024 && max_chars.is_multiple_of(1024) {
        format!("{le}{}k", max_chars / 1024)
    } else if max_chars >= 1000 && max_chars.is_multiple_of(1000) {
        format!("{le}{}k", max_chars / 1000)
    } else if max_chars >= 1000 {
        format!("{le}{:.1}k", max_chars as f64 / 1000.0)
    } else {
        format!("{le}{max_chars}")
    }
}

pub(super) fn draft_referenced_variables(
    draft: &str,
    allowed: &BTreeSet<String>,
) -> BTreeSet<String> {
    if let Some(referenced) = referenced_variables_in_template(draft, allowed) {
        return referenced;
    }
    classify_template_tokens(draft, allowed)
        .into_iter()
        .filter(|token| {
            matches!(
                token.kind,
                PromptTemplateTokenKind::VariableValid | PromptTemplateTokenKind::ConditionalValid
            )
        })
        .filter_map(|token| token.variable_name)
        .collect()
}

pub(super) fn member_call_site_label(member: &crate::prompt_catalog::PromptFamilyMember) -> &str {
    member
        .definition
        .call_sites
        .first()
        .map(String::as_str)
        .unwrap_or(member.definition.title.as_str())
}

enum PromptBanner {
    ExternalConflict,
    ValidationError(String),
    InvalidFallback(String),
    MixedFamily,
    Drifted { can_clear_drift: bool },
    Warnings(String),
    PassiveReadOnly,
    OrphanedReadOnly,
}

const PASSIVE_READ_ONLY_BANNER: &str =
    "Read-only window — switch to the owning window to edit prompts.";
const ORPHANED_READ_ONLY_BANNER: &str =
    "Read-only orphaned override — edit or remove it directly in .forgra/prompts.json.";

impl TuiApp {
    fn current_prompt_banner(&self) -> Option<PromptBanner> {
        let entry = self.selected_prompt_family_entry()?;
        if entry.definition.is_none() {
            return Some(PromptBanner::OrphanedReadOnly);
        }
        if self.settings.prompts.external_conflict {
            return Some(PromptBanner::ExternalConflict);
        }
        if let Some(error) = &self.settings.prompts.validation_error {
            return Some(PromptBanner::ValidationError(error.clone()));
        }
        if self.settings.prompts.source_mixed {
            return Some(PromptBanner::MixedFamily);
        }
        if entry.status == PromptEntryStatus::InvalidFallback
            && !self.settings.prompts.dirty()
            && let Some(warning) = entry.warning
        {
            return Some(PromptBanner::InvalidFallback(warning));
        }
        if entry.status == PromptEntryStatus::Drifted {
            return Some(PromptBanner::Drifted {
                can_clear_drift: !self.settings.prompts.dirty() && self.owns_workspace(),
            });
        }
        if !self.settings.prompts.draft_warnings.is_empty() && self.settings.prompts.dirty() {
            return Some(PromptBanner::Warnings(
                self.settings.prompts.draft_warnings.join("; "),
            ));
        }
        if !self.owns_workspace() {
            return Some(PromptBanner::PassiveReadOnly);
        }
        None
    }

    pub(super) fn prompt_workspace_header_height(&self, width: u16) -> u16 {
        let Some(entry) = self.selected_prompt_family_entry() else {
            return 1;
        };
        let mut height = 1_u16; // Title + pills + actions
        let description = entry
            .definition
            .as_ref()
            .map(|def| def.description.clone())
            .unwrap_or_else(|| {
                "Preserved from .forgra/prompts.json, but its prompt ID no longer matches any compiled definition."
                    .to_owned()
            });
        if width > 0 {
            let desc_lines = soft_wrap_line(&Line::raw(description), width).len().min(2) as u16;
            height = height.saturating_add(desc_lines);
        }
        if let Some(banner) = self.current_prompt_banner() {
            let banner_height = self.prompt_banner_height(&banner, width);
            height = height.saturating_add(banner_height);
        }
        height
    }

    fn prompt_banner_height(&self, banner: &PromptBanner, width: u16) -> u16 {
        if width == 0 {
            return 0;
        }
        match banner {
            PromptBanner::ExternalConflict => {
                let text = "prompts.json changed on disk.  [Reload] [Overwrite]";
                if display_width(text) <= usize::from(width) {
                    1
                } else {
                    2
                }
            }
            PromptBanner::ValidationError(error) => {
                soft_wrap_line(&Line::raw(format!("Cannot save: {error}")), width)
                    .len()
                    .min(2) as u16
            }
            PromptBanner::InvalidFallback(warning) => soft_wrap_line(
                &Line::raw(format!(
                    "Stored override invalid (using default): {warning}"
                )),
                width,
            )
            .len()
            .min(2) as u16,
            PromptBanner::MixedFamily => {
                let text = "Call sites currently use different templates. Select a variant in Uses, then Save to unify.  [Inspect uses]";
                soft_wrap_line(&Line::raw(text), width).len().min(2) as u16
            }
            PromptBanner::Drifted { .. } => {
                let text = "Built-in default changed since this override was saved.  [Compare diff] [Keep & clear drift] [Reset]";
                if display_width(text) <= usize::from(width) {
                    1
                } else {
                    2
                }
            }
            PromptBanner::Warnings(warnings) => soft_wrap_line(
                &Line::raw(format!("{warnings} — Save will ask for confirmation.")),
                width,
            )
            .len()
            .min(2) as u16,
            PromptBanner::PassiveReadOnly => {
                soft_wrap_line(&Line::raw(PASSIVE_READ_ONLY_BANNER), width)
                    .len()
                    .min(2) as u16
            }
            PromptBanner::OrphanedReadOnly => {
                soft_wrap_line(&Line::raw(ORPHANED_READ_ONLY_BANNER), width)
                    .len()
                    .min(2) as u16
            }
        }
    }

    pub(super) fn render_prompt_workspace_header(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let Some(entry) = self.selected_prompt_family_entry() else {
            return;
        };
        let mut y = area.y;

        // Line 1: Title + status pill + optional risk/shared pills + right-aligned action buttons.
        let title_row = Rect {
            x: area.x,
            y,
            width: area.width,
            height: 1,
        };
        self.render_prompt_header_title_row(frame, title_row, pane_id, tab_id, &entry);
        y = y.saturating_add(1);
        if y >= area.bottom() {
            return;
        }

        // Line 2..=3: Wrapped plain-English description (up to 2 lines).
        let description = entry
            .definition
            .as_ref()
            .map(|def| def.description.as_str())
            .unwrap_or(
                "Preserved from .forgra/prompts.json, but its prompt ID no longer matches any compiled definition.",
            );
        let desc_lines = soft_wrap_line(
            &Line::styled(description.to_owned(), self.palette.muted_style()),
            area.width,
        );
        let take_desc = desc_lines
            .len()
            .min(2)
            .min(usize::from(area.bottom().saturating_sub(y)));
        if take_desc > 0 {
            frame.render_widget(
                Paragraph::new(desc_lines.into_iter().take(take_desc).collect::<Vec<_>>()),
                Rect {
                    x: area.x,
                    y,
                    width: area.width,
                    height: take_desc as u16,
                },
            );
            y = y.saturating_add(take_desc as u16);
        }
        if y >= area.bottom() {
            return;
        }

        // Optional contextual banner.
        if let Some(banner) = self.current_prompt_banner() {
            let banner_rect = Rect {
                x: area.x,
                y,
                width: area.width,
                height: area.bottom().saturating_sub(y),
            };
            self.render_prompt_banner(frame, banner_rect, pane_id, tab_id, &banner);
        }
    }

    fn render_prompt_header_title_row(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        entry: &PromptFamilyEntry,
    ) {
        let dirty = self.settings.prompts.dirty();
        let pending = self.settings.prompts.pending_family_draft();
        let editable = entry.definition.is_some();
        let owns = self.owns_workspace();

        let mut buttons: Vec<(&'static str, PromptHeaderAction, Style)> = Vec::new();
        if editable {
            let save_enabled = owns && pending && self.settings.prompts.validation_error.is_none();
            let save_style = if save_enabled {
                primary_dialog_button_style(self.palette)
            } else {
                self.palette.muted_style()
            };
            buttons.push(("[Save]", PromptHeaderAction::Save, save_style));
            if dirty {
                buttons.push((
                    "[Discard]",
                    PromptHeaderAction::Discard,
                    if owns {
                        Style::default().fg(self.palette.warning)
                    } else {
                        self.palette.muted_style()
                    },
                ));
            }
            if catalog_list::prompt_entry_is_resettable_override(entry) {
                buttons.push((
                    "[Reset]",
                    PromptHeaderAction::Reset,
                    if owns {
                        Style::default().fg(self.palette.error)
                    } else {
                        self.palette.muted_style()
                    },
                ));
            }
        }
        let buttons_width: usize = buttons
            .iter()
            .map(|(label, _, _)| display_width(label))
            .sum::<usize>()
            .saturating_add(buttons.len().saturating_sub(1));

        let mut left_spans: Vec<Span<'static>> = Vec::new();
        let title = catalog_list::prompt_entry_title(entry);
        let max_left = usize::from(area.width).saturating_sub(if buttons_width > 0 {
            buttons_width + 1
        } else {
            0
        });

        let mut pills: Vec<(String, Style)> = Vec::new();
        if dirty {
            pills.push((
                "Unsaved".to_owned(),
                Style::default()
                    .fg(self.palette.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if entry.mixed {
            pills.push((
                "Mixed".to_owned(),
                Style::default()
                    .fg(self.palette.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        } else if entry.status != PromptEntryStatus::Default {
            pills.push((
                entry.status.label().to_owned(),
                prompt_status_style(entry.status, self.palette),
            ));
        } else if editable {
            pills.push(("Saved".to_owned(), self.palette.muted_style()));
        }

        if let Some(def) = entry.definition.as_ref() {
            if def.risk_level != PromptRiskLevel::Low {
                pills.push((
                    if def.risk_level == PromptRiskLevel::Critical {
                        "Critical".to_owned()
                    } else {
                        "Elevated".to_owned()
                    },
                    catalog_list::prompt_risk_style(def.risk_level, self.palette),
                ));
            }
            if entry.members.len() > 1 {
                pills.push((
                    format!("Shared · {} uses", entry.members.len()),
                    self.palette.muted_style(),
                ));
            }
        }

        let pills_width: usize = pills
            .iter()
            .map(|(label, _)| display_width(label) + 2)
            .sum();
        let title_budget = if pills_width + 8 <= max_left {
            max_left.saturating_sub(pills_width)
        } else {
            max_left
        };
        let fitted_title =
            catalog_list::truncate_with_ellipsis(title, title_budget, self.icon_mode);
        let mut used = display_width(&fitted_title);
        left_spans.push(Span::styled(
            fitted_title,
            self.palette.text_style().add_modifier(Modifier::BOLD),
        ));

        for (label, style) in pills {
            let need = display_width(&label) + 2;
            if used + need > max_left {
                break;
            }
            left_spans.push(Span::raw("  "));
            left_spans.push(Span::styled(label, style));
            used += need;
        }

        let mut spans = left_spans;
        if !buttons.is_empty() && used + 1 + buttons_width <= usize::from(area.width) {
            let pad = usize::from(area.width).saturating_sub(used + buttons_width);
            spans.push(Span::raw(" ".repeat(pad)));
            let mut x = area.x.saturating_add((used + pad) as u16);
            for (index, (label, action, style)) in buttons.into_iter().enumerate() {
                if index > 0 {
                    spans.push(Span::raw(" "));
                    x = x.saturating_add(1);
                }
                let width = display_width(label) as u16;
                spans.push(Span::styled(label, style));
                self.push_prompt_hit(
                    pane_id,
                    tab_id,
                    Rect {
                        x,
                        y: area.y,
                        width,
                        height: 1,
                    },
                    PromptHitKind::HeaderAction(action),
                );
                x = x.saturating_add(width);
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_prompt_banner(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        banner: &PromptBanner,
    ) {
        match banner {
            PromptBanner::ExternalConflict => {
                let mut actions = vec![(
                    "[Reload]",
                    PromptHeaderAction::ReloadExternal,
                    primary_dialog_button_style(self.palette),
                )];
                if self.owns_workspace() {
                    actions.push((
                        "[Overwrite]",
                        PromptHeaderAction::OverwriteExternal,
                        Style::default()
                            .fg(self.palette.warning)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                self.render_banner_with_actions(
                    frame,
                    area,
                    pane_id,
                    tab_id,
                    "prompts.json changed on disk.",
                    Style::default()
                        .fg(self.palette.warning)
                        .add_modifier(Modifier::BOLD),
                    &actions,
                );
            }
            PromptBanner::ValidationError(error) => {
                self.render_wrapped_banner_text(
                    frame,
                    area,
                    format!("Cannot save: {error}"),
                    Style::default()
                        .fg(self.palette.error)
                        .add_modifier(Modifier::BOLD),
                );
            }
            PromptBanner::InvalidFallback(warning) => {
                self.render_wrapped_banner_text(
                    frame,
                    area,
                    format!("Stored override invalid (using default): {warning}"),
                    Style::default().fg(self.palette.error),
                );
            }
            PromptBanner::MixedFamily => {
                self.render_banner_with_actions(
                    frame,
                    area,
                    pane_id,
                    tab_id,
                    "Call sites currently use different templates. Select a variant in Uses, then Save to unify.",
                    Style::default().fg(self.palette.warning),
                    &[(
                        "[Inspect uses]",
                        PromptHeaderAction::InspectUses,
                        primary_dialog_button_style(self.palette),
                    )],
                );
            }
            PromptBanner::Drifted { can_clear_drift } => {
                let mut actions = vec![(
                    "[Compare diff]",
                    PromptHeaderAction::CompareDiff,
                    Style::default().fg(self.palette.accent),
                )];
                if *can_clear_drift {
                    actions.push((
                        "[Keep & clear drift]",
                        PromptHeaderAction::KeepDrift,
                        primary_dialog_button_style(self.palette),
                    ));
                }
                if self.owns_workspace() {
                    actions.push((
                        "[Reset]",
                        PromptHeaderAction::Reset,
                        Style::default().fg(self.palette.error),
                    ));
                }
                self.render_banner_with_actions(
                    frame,
                    area,
                    pane_id,
                    tab_id,
                    "Built-in default changed since this override was saved.",
                    Style::default().fg(self.palette.warning),
                    &actions,
                );
            }
            PromptBanner::Warnings(warnings) => {
                self.render_wrapped_banner_text(
                    frame,
                    area,
                    format!("{warnings} — Save will ask for confirmation."),
                    Style::default().fg(self.palette.warning),
                );
            }
            PromptBanner::PassiveReadOnly => {
                self.render_wrapped_banner_text(
                    frame,
                    area,
                    PASSIVE_READ_ONLY_BANNER.to_owned(),
                    self.palette.muted_style(),
                );
            }
            PromptBanner::OrphanedReadOnly => {
                self.render_wrapped_banner_text(
                    frame,
                    area,
                    ORPHANED_READ_ONLY_BANNER.to_owned(),
                    self.palette.muted_style(),
                );
            }
        }
    }

    fn render_wrapped_banner_text(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        text: String,
        style: Style,
    ) {
        let lines = soft_wrap_line(&Line::styled(text, style), area.width);
        frame.render_widget(
            Paragraph::new(
                lines
                    .into_iter()
                    .take(usize::from(area.height))
                    .collect::<Vec<_>>(),
            ),
            area,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_banner_with_actions(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        message: &str,
        message_style: Style,
        actions: &[(&'static str, PromptHeaderAction, Style)],
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let actions_width: usize = actions
            .iter()
            .map(|(label, _, _)| display_width(label))
            .sum::<usize>()
            .saturating_add(actions.len().saturating_sub(1));
        let single_line_fits =
            display_width(message) + 2 + actions_width <= usize::from(area.width);
        if single_line_fits || area.height == 1 {
            let msg_budget = usize::from(area.width).saturating_sub(if actions_width > 0 {
                actions_width + 2
            } else {
                0
            });
            let fitted = catalog_list::truncate_with_ellipsis(message, msg_budget, self.icon_mode);
            let mut spans = vec![Span::styled(fitted.clone(), message_style)];
            let mut x = area.x.saturating_add(display_width(&fitted) as u16);
            if !actions.is_empty() && x.saturating_add(2) < area.right() {
                spans.push(Span::raw("  "));
                x = x.saturating_add(2);
                self.append_banner_action_spans(
                    &mut spans,
                    &mut x,
                    area.y,
                    area.right(),
                    pane_id,
                    tab_id,
                    actions,
                );
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect { height: 1, ..area },
            );
        } else {
            let msg = catalog_list::truncate_with_ellipsis(
                message,
                usize::from(area.width),
                self.icon_mode,
            );
            frame.render_widget(
                Paragraph::new(Line::styled(msg, message_style)),
                Rect { height: 1, ..area },
            );
            let mut spans = Vec::new();
            let mut x = area.x;
            let action_y = area.y.saturating_add(1);
            self.append_banner_action_spans(
                &mut spans,
                &mut x,
                action_y,
                area.right(),
                pane_id,
                tab_id,
                actions,
            );
            frame.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect {
                    x: area.x,
                    y: action_y,
                    width: area.width,
                    height: 1,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn append_banner_action_spans(
        &mut self,
        spans: &mut Vec<Span<'static>>,
        x: &mut u16,
        y: u16,
        right: u16,
        pane_id: u64,
        tab_id: u64,
        actions: &[(&'static str, PromptHeaderAction, Style)],
    ) {
        for (index, (label, action, style)) in actions.iter().enumerate() {
            if index > 0 {
                if x.saturating_add(1) >= right {
                    break;
                }
                spans.push(Span::raw(" "));
                *x = x.saturating_add(1);
            }
            let width = display_width(label) as u16;
            if x.saturating_add(width) > right {
                break;
            }
            spans.push(Span::styled(*label, *style));
            self.push_prompt_hit(
                pane_id,
                tab_id,
                Rect {
                    x: *x,
                    y,
                    width,
                    height: 1,
                },
                PromptHitKind::HeaderAction(*action),
            );
            *x = x.saturating_add(width);
        }
    }

    pub(super) fn render_prompt_reference_body(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
        tab: PromptReferenceTab,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let body = if tab == PromptReferenceTab::Preview {
            self.render_preview_context_header(frame, area, pane_id, tab_id)
        } else {
            area
        };
        if body.width == 0 || body.height == 0 {
            return;
        }

        let visual_lines = self.prompt_reference_visual_lines(tab, body.width);
        let mode = tab.index();
        let max_scroll = visual_lines.len().saturating_sub(body.height as usize);
        self.settings.prompts.reference_scrolls[mode] =
            self.settings.prompts.reference_scrolls[mode].min(max_scroll);
        let offset = self.settings.prompts.reference_scrolls[mode];
        let lines = visual_lines
            .iter()
            .skip(offset)
            .take(body.height as usize)
            .map(|(line, _)| line.clone())
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), body);
        self.push_prompt_hit(pane_id, tab_id, body, PromptHitKind::ReferenceViewport);

        for (visible_row, (line, item_index)) in visual_lines
            .iter()
            .skip(offset)
            .take(body.height as usize)
            .enumerate()
        {
            if let Some(index) = item_index {
                let kind = match tab {
                    PromptReferenceTab::Uses => PromptHitKind::MemberRow(*index),
                    PromptReferenceTab::Variables => PromptHitKind::VariableRow(*index),
                    _ => continue,
                };
                let y = body.y.saturating_add(visible_row as u16);
                self.push_prompt_hit(
                    pane_id,
                    tab_id,
                    Rect {
                        x: body.x,
                        y,
                        width: body.width,
                        height: 1,
                    },
                    kind,
                );
                if tab == PromptReferenceTab::Variables
                    && *index == self.settings.prompts.variable_selected
                    && let Some((offset_x, insert_width)) =
                        line_inline_token_bounds(line, "[+ Insert]")
                {
                    let x = body.x.saturating_add(offset_x);
                    let width = insert_width.min(body.right().saturating_sub(x));
                    if width > 0 {
                        self.push_prompt_hit(
                            pane_id,
                            tab_id,
                            Rect {
                                x,
                                y,
                                width,
                                height: 1,
                            },
                            PromptHitKind::VariableInsert(*index),
                        );
                    }
                }
            }
        }
    }

    fn render_preview_context_header(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        pane_id: u64,
        tab_id: u64,
    ) -> Rect {
        let Some(entry) = self.selected_prompt_family_entry() else {
            return area;
        };
        if entry.definition.is_none() || area.height < 2 {
            return area;
        }
        let header_row = Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: 1,
        };
        let mut spans = vec![Span::styled("Sample preview", self.palette.muted_style())];
        let mut x = header_row
            .x
            .saturating_add(display_width("Sample preview") as u16);

        if entry.members.len() > 1 {
            let member = entry
                .members
                .get(self.settings.prompts.member_selected)
                .or_else(|| entry.members.first());
            if let Some(member) = member {
                let arrow = if self.icon_mode == IconMode::Ascii {
                    "v"
                } else {
                    "▾"
                };
                let label = format!("[{} {arrow}]", member_call_site_label(member));
                let prefix = "  Context: ";
                if x.saturating_add(display_width(prefix) as u16) < header_row.right() {
                    spans.push(Span::styled(prefix, self.palette.muted_style()));
                    x = x.saturating_add(display_width(prefix) as u16);
                    let remaining = usize::from(header_row.right().saturating_sub(x));
                    let fitted = truncate_display_width(&label, remaining);
                    let pill_width = display_width(&fitted) as u16;
                    spans.push(Span::styled(
                        fitted,
                        Style::default()
                            .fg(self.palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ));
                    self.push_prompt_hit(
                        pane_id,
                        tab_id,
                        Rect {
                            x,
                            y: header_row.y,
                            width: pill_width,
                            height: 1,
                        },
                        PromptHitKind::PreviewMemberCycle,
                    );
                }
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), header_row);
        Rect {
            x: area.x,
            y: area.y.saturating_add(1),
            width: area.width,
            height: area.height.saturating_sub(1),
        }
    }

    pub(super) fn prompt_reference_visual_lines(
        &self,
        tab: PromptReferenceTab,
        width: u16,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        let tagged = self.prompt_reference_lines(tab);
        tagged
            .into_iter()
            .flat_map(|(line, item_index)| {
                soft_wrap_line(&line, width)
                    .into_iter()
                    .map(move |wrapped| (wrapped, item_index))
            })
            .collect()
    }

    fn prompt_reference_lines(
        &self,
        tab: PromptReferenceTab,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        let Some(entry) = self.selected_prompt_family_entry() else {
            return vec![(
                Line::styled("No prompt selected.", self.palette.muted_style()),
                None,
            )];
        };
        let Some(family) = entry.definition.as_ref() else {
            return match tab {
                PromptReferenceTab::Details => {
                    let id = self
                        .settings
                        .prompts
                        .selected_entry_row_id()
                        .map(PromptFamilyRowId::persisted_id)
                        .unwrap_or("unknown");
                    let mut lines = vec![
                        (
                            Line::styled(
                                "Preserved orphaned override from .forgra/prompts.json.",
                                self.palette.text_style().add_modifier(Modifier::BOLD),
                            ),
                            None,
                        ),
                        (Line::default(), None),
                        (
                            Line::styled(format!("Persisted ID: {id}"), self.palette.text_style()),
                            None,
                        ),
                        (
                            Line::styled("Group: Orphaned", self.palette.text_style()),
                            None,
                        ),
                        (
                            Line::styled(
                                "Status: Orphaned (read-only)",
                                Style::default().fg(self.palette.error),
                            ),
                            None,
                        ),
                        (
                            Line::styled(
                                "Storage: .forgra/prompts.json",
                                self.palette.muted_style(),
                            ),
                            None,
                        ),
                    ];
                    if let Some(warning) = &entry.warning {
                        lines.push((Line::default(), None));
                        lines.push((
                            Line::styled(
                                warning.clone(),
                                Style::default().fg(self.palette.warning),
                            ),
                            None,
                        ));
                    }
                    lines
                }
                _ => vec![(
                    Line::styled(
                        "This orphaned override is preserved read-only and has no active definition.",
                        self.palette.muted_style(),
                    ),
                    None,
                )],
            };
        };

        let Some(definition) = self.selected_prompt_definition() else {
            return vec![(
                Line::styled(
                    "This prompt family has no available members.",
                    self.palette.muted_style(),
                ),
                None,
            )];
        };

        match tab {
            PromptReferenceTab::Variables => self.build_variables_lines(&definition),
            PromptReferenceTab::Preview => self.build_preview_lines(family, &definition),
            PromptReferenceTab::Diff => self.build_diff_lines(family),
            PromptReferenceTab::Details => self.build_details_lines(family, &entry),
            PromptReferenceTab::Uses => self.build_uses_lines(&entry),
        }
    }

    fn build_variables_lines(
        &self,
        definition: &crate::prompt_catalog::PromptDefinition,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        if definition.supported_variables.is_empty() {
            return vec![(
                Line::styled(
                    "This prompt does not accept template variables.",
                    self.palette.muted_style(),
                ),
                None,
            )];
        }
        let allowed = definition.supported_variable_names();
        let referenced = draft_referenced_variables(&self.settings.prompts.draft, &allowed);
        let mut lines = Vec::new();
        for (index, variable) in definition.supported_variables.iter().enumerate() {
            let selected = index == self.settings.prompts.variable_selected;
            let in_use = referenced.contains(&variable.name);
            let required = definition
                .required_structural_variables
                .contains(&variable.name);
            let recommended = definition.recommended_variables.contains(&variable.name);

            let (badge_text, badge_style) = if required {
                if in_use {
                    (
                        "Required · Present",
                        Style::default().fg(self.palette.success),
                    )
                } else {
                    (
                        "Required · Missing",
                        Style::default()
                            .fg(self.palette.error)
                            .add_modifier(Modifier::BOLD),
                    )
                }
            } else if recommended {
                if in_use {
                    (
                        "Recommended · Present",
                        Style::default().fg(self.palette.success),
                    )
                } else {
                    (
                        "Recommended · Missing",
                        Style::default().fg(self.palette.warning),
                    )
                }
            } else if in_use {
                ("In use", Style::default().fg(self.palette.accent))
            } else {
                ("Unused", self.palette.muted_style())
            };

            let mut header_spans = vec![
                Span::styled(
                    format!("{{{{{}}}}}", variable.name),
                    if selected {
                        self.palette.selection_style()
                    } else {
                        Style::default()
                            .fg(self.palette.accent)
                            .add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("  "),
                Span::styled(badge_text, badge_style),
                Span::styled(
                    format!(
                        "  {}",
                        format_char_limit(variable.max_chars, self.icon_mode)
                    ),
                    self.palette.muted_style(),
                ),
            ];
            if selected && self.owns_workspace() {
                header_spans.push(Span::raw("  "));
                header_spans.push(Span::styled(
                    "[+ Insert]",
                    Style::default().fg(self.palette.accent),
                ));
            }
            lines.push((Line::from(header_spans), Some(index)));
            lines.push((
                Line::styled(
                    format!("  {}", variable.description),
                    self.palette.text_style(),
                ),
                Some(index),
            ));
            let sample = variable
                .sample_value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !sample.is_empty() {
                let sample_preview =
                    catalog_list::truncate_with_ellipsis(&sample, 56, self.icon_mode);
                lines.push((
                    Line::styled(
                        format!("  Sample: {sample_preview}"),
                        self.palette.muted_style(),
                    ),
                    Some(index),
                ));
            }
        }
        lines
    }

    fn build_preview_lines(
        &self,
        family: &PromptFamilyDefinition,
        definition: &crate::prompt_catalog::PromptDefinition,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        if let Some(error) = &self.settings.prompts.validation_error {
            return vec![
                (
                    Line::styled(
                        "Preview unavailable — template has a syntax or variable error:",
                        Style::default()
                            .fg(self.palette.error)
                            .add_modifier(Modifier::BOLD),
                    ),
                    None,
                ),
                (
                    Line::styled(error.clone(), Style::default().fg(self.palette.error)),
                    None,
                ),
            ];
        }
        let preview = self.settings.prompts.catalog.as_ref().and_then(|catalog| {
            catalog
                .render_family_preview(&family.id, &definition.id, &self.settings.prompts.draft)
                .ok()
        });
        match preview {
            Some(text) if text.trim().is_empty() => vec![(
                Line::styled(
                    "(Sample rendering is empty)",
                    Style::default().fg(self.palette.warning),
                ),
                None,
            )],
            Some(text) => text
                .lines()
                .map(|line| {
                    (
                        Line::styled(line.to_owned(), self.palette.text_style()),
                        None,
                    )
                })
                .collect(),
            None => vec![(
                Line::styled("Preview unavailable.", self.palette.muted_style()),
                None,
            )],
        }
    }

    fn build_diff_lines(
        &self,
        family: &PromptFamilyDefinition,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        if self.settings.prompts.draft == family.default_template {
            return vec![
                (Line::default(), None),
                (
                    Line::styled(
                        "No differences — template matches the built-in default.",
                        self.palette.muted_style(),
                    ),
                    None,
                ),
            ];
        }

        let diff =
            similar::TextDiff::from_lines(&family.default_template, &self.settings.prompts.draft);
        let mut added = 0_usize;
        let mut deleted = 0_usize;
        let mut change_lines = Vec::new();
        let add_token_tint = self.palette.diff_add_tint == DiffTint::Token;
        let delete_token_tint = self.palette.diff_delete_tint == DiffTint::Token;
        let groups = diff.grouped_ops(2);
        let show_hunk_headers = groups.len() > 1
            || groups.first().is_some_and(|ops| {
                ops.first()
                    .is_some_and(|op| op.old_range().start > 0 || op.new_range().start > 0)
            });

        for group in groups {
            if show_hunk_headers && let (Some(first), Some(last)) = (group.first(), group.last()) {
                let old_start = first.old_range().start + 1;
                let old_len = last.old_range().end.saturating_sub(first.old_range().start);
                let new_start = first.new_range().start + 1;
                let new_len = last.new_range().end.saturating_sub(first.new_range().start);
                change_lines.push((
                    Line::styled(
                        format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@"),
                        Style::default().fg(self.palette.accent),
                    ),
                    None,
                ));
            }
            for op in group {
                for change in diff.iter_changes(&op) {
                    let text = change.to_string();
                    let text = text.trim_end_matches(['\r', '\n']).to_owned();
                    match change.tag() {
                        similar::ChangeTag::Insert => {
                            added += 1;
                            let prefix_fg = if add_token_tint {
                                self.palette.text
                            } else {
                                self.palette.success
                            };
                            let body_fg = self.palette.text;
                            let bg = self.palette.diff_add_bg;
                            change_lines.push((
                                Line::from(vec![
                                    Span::styled(
                                        "+ ",
                                        Style::default()
                                            .fg(prefix_fg)
                                            .bg(bg)
                                            .add_modifier(Modifier::BOLD),
                                    ),
                                    Span::styled(text, Style::default().fg(body_fg).bg(bg)),
                                ]),
                                None,
                            ));
                        }
                        similar::ChangeTag::Delete => {
                            deleted += 1;
                            let prefix_fg = if delete_token_tint {
                                self.palette.text
                            } else {
                                self.palette.error
                            };
                            let body_fg = self.palette.text;
                            let bg = self.palette.diff_delete_bg;
                            change_lines.push((
                                Line::from(vec![
                                    Span::styled(
                                        "- ",
                                        Style::default()
                                            .fg(prefix_fg)
                                            .bg(bg)
                                            .add_modifier(Modifier::BOLD),
                                    ),
                                    Span::styled(text, Style::default().fg(body_fg).bg(bg)),
                                ]),
                                None,
                            ));
                        }
                        similar::ChangeTag::Equal => {
                            change_lines.push((
                                Line::styled(format!("  {text}"), self.palette.muted_style()),
                                None,
                            ));
                        }
                    }
                }
            }
        }

        let mut lines = vec![
            (
                Line::from(vec![
                    Span::styled(
                        format!("+{added}"),
                        Style::default()
                            .fg(self.palette.success)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" / ", self.palette.muted_style()),
                    Span::styled(
                        format!("-{deleted}"),
                        Style::default()
                            .fg(self.palette.error)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" lines vs built-in default", self.palette.muted_style()),
                ]),
                None,
            ),
            (Line::default(), None),
        ];
        lines.extend(change_lines);
        lines
    }

    fn build_details_lines(
        &self,
        family: &PromptFamilyDefinition,
        entry: &PromptFamilyEntry,
    ) -> Vec<(Line<'static>, Option<usize>)> {
        let risk_explanation = match family.risk_level {
            PromptRiskLevel::Low => "Low — standard editable prompt.",
            PromptRiskLevel::Elevated => {
                "Elevated — affects structured output contracts or repository mutations; saving requires confirmation."
            }
            PromptRiskLevel::Critical => {
                "Critical — enforces security, trust-boundary, or protocol invariants; required structural variables cannot be removed."
            }
        };
        let status_text = if entry.mixed {
            format!("{} · Mixed", entry.status.label())
        } else {
            entry.status.label().to_owned()
        };
        let storage = if family.configured {
            ".forgra/config.json (automation rule)"
        } else {
            ".forgra/prompts.json"
        };
        let short_hash = &family.default_hash[..family.default_hash.len().min(12)];

        let mut lines = vec![
            (
                Line::styled(
                    family.description.clone(),
                    self.palette.text_style().add_modifier(Modifier::BOLD),
                ),
                None,
            ),
            (Line::default(), None),
            (
                Line::from(vec![
                    Span::styled("Group: ", self.palette.muted_style()),
                    Span::styled(family.category.clone(), self.palette.text_style()),
                ]),
                None,
            ),
            (
                Line::from(vec![
                    Span::styled("Status: ", self.palette.muted_style()),
                    Span::styled(status_text, prompt_status_style(entry.status, self.palette)),
                ]),
                None,
            ),
            (
                Line::from(vec![
                    Span::styled("Risk: ", self.palette.muted_style()),
                    Span::styled(
                        risk_explanation,
                        catalog_list::prompt_risk_style(family.risk_level, self.palette),
                    ),
                ]),
                None,
            ),
            (
                Line::from(vec![
                    Span::styled("Storage: ", self.palette.muted_style()),
                    Span::styled(storage, self.palette.text_style()),
                ]),
                None,
            ),
            (
                Line::from(vec![
                    Span::styled("Default hash: ", self.palette.muted_style()),
                    Span::styled(short_hash.to_owned(), self.palette.muted_style()),
                ]),
                None,
            ),
            (Line::default(), None),
            (
                Line::styled(
                    "Call sites:",
                    self.palette.text_style().add_modifier(Modifier::BOLD),
                ),
                None,
            ),
        ];

        let bullet = if self.icon_mode == IconMode::Ascii {
            "-"
        } else {
            "•"
        };
        for member in &entry.members {
            lines.push((
                Line::styled(
                    format!("{bullet} {}", member_call_site_label(member)),
                    self.palette.text_style(),
                ),
                None,
            ));
            lines.push((
                Line::styled(
                    format!("  {}", member.definition.id),
                    self.palette.muted_style(),
                ),
                None,
            ));
        }

        if let Some(warning) = &entry.warning {
            lines.push((Line::default(), None));
            lines.push((
                Line::styled(warning.clone(), Style::default().fg(self.palette.warning)),
                None,
            ));
        }
        lines
    }

    fn build_uses_lines(&self, entry: &PromptFamilyEntry) -> Vec<(Line<'static>, Option<usize>)> {
        let mut lines = Vec::new();
        let intro = if entry.mixed {
            "Call sites currently have differing templates. Select a member below to load its variant into the draft, then Save to unify."
        } else {
            "Shared prompt controlling multiple call sites. Saving updates all uses together; select a use to preview with its sample context."
        };
        lines.push((Line::styled(intro, self.palette.muted_style()), None));
        lines.push((Line::default(), None));

        let dot = if self.icon_mode == IconMode::Ascii {
            "*"
        } else {
            "●"
        };
        for (index, member) in entry.members.iter().enumerate() {
            let selected = index == self.settings.prompts.member_selected;
            let mut row_spans = vec![
                Span::styled(
                    member_call_site_label(member).to_owned(),
                    if selected {
                        self.palette.selection_style()
                    } else {
                        self.palette.text_style().add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("  "),
                Span::styled(
                    member.entry.status.label(),
                    prompt_status_style(member.entry.status, self.palette),
                ),
            ];
            if selected {
                row_spans.push(Span::styled(
                    format!("  {dot} Previewing"),
                    Style::default().fg(self.palette.accent),
                ));
            }
            lines.push((Line::from(row_spans), Some(index)));

            let hash = prompt_content_hash(&member.entry.effective_template);
            let short_hash = &hash[..hash.len().min(12)];
            lines.push((
                Line::styled(
                    format!("  {} · {short_hash}", member.definition.id),
                    self.palette.muted_style(),
                ),
                Some(index),
            ));
        }
        lines
    }
}

fn line_inline_token_bounds(line: &Line<'_>, needle: &str) -> Option<(u16, u16)> {
    let mut x = 0_usize;
    for span in &line.spans {
        let text = span.content.as_ref();
        if let Some(byte_pos) = text.find(needle) {
            let prefix_width = display_width(&text[..byte_pos]);
            let needle_width = display_width(needle);
            return Some((
                x.saturating_add(prefix_width).min(usize::from(u16::MAX)) as u16,
                needle_width.min(usize::from(u16::MAX)) as u16,
            ));
        }
        x = x.saturating_add(display_width(text));
    }
    None
}

pub(super) fn prompt_status_style(status: PromptEntryStatus, palette: ThemePalette) -> Style {
    match status {
        PromptEntryStatus::Default => palette.muted_style(),
        PromptEntryStatus::Modified => Style::default().fg(palette.success),
        PromptEntryStatus::Configured => Style::default().fg(palette.accent),
        PromptEntryStatus::Drifted => Style::default().fg(palette.warning),
        PromptEntryStatus::InvalidFallback | PromptEntryStatus::Orphaned => {
            Style::default().fg(palette.error)
        }
    }
}
