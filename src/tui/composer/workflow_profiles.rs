use super::*;
use crate::artifacts::Difficulty;
use crate::workflows::PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID;
use crate::workflows::types::HarnessKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ComposerWorkflowProfileAction {
    OpenProfiles,
    RestoreProfiles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerWorkflowProfileHit {
    pub(in crate::tui) workflow_id: String,
    pub(in crate::tui) step_id: String,
    pub(in crate::tui) action: ComposerWorkflowProfileAction,
    pub(in crate::tui) area: Rect,
}

impl TuiApp {
    pub(in crate::tui) fn composer_workflow_step_is_manual(
        &self,
        workflow_id: &str,
        step_id: &str,
    ) -> bool {
        let options = self.workflow_options(workflow_id);
        options
            .harness_override_for_step(step_id)
            .is_some_and(|override_| override_.manual())
    }

    pub(in crate::tui) fn workflow_picker_manual_hint(
        &self,
        step_id: &str,
        field: &str,
    ) -> Option<String> {
        if self.composer.workflow_id != PLAN_IMPLEMENT_REVIEW_WORKFLOW_ID
            || !matches!(step_id, "implement" | "review")
            || self.composer_workflow_step_is_manual(&self.composer.workflow_id, step_id)
        {
            return None;
        }
        let step = match step_id {
            "implement" => "Implement",
            "review" => "Review",
            _ => return None,
        };
        let article = if field == "effort" { "an" } else { "a" };
        Some(format!(
            "Choosing {article} {field} switches {step} to Manual."
        ))
    }

    pub(in crate::tui) fn open_composer_workflow_profiles_dialog(&mut self, step_id: &str) {
        self.open_composer_workflow_profiles_dialog_with_focus(step_id, self.composer.focus);
    }

    pub(in crate::tui) fn open_composer_workflow_profiles_dialog_with_focus(
        &mut self,
        step_id: &str,
        return_focus: ComposerFocus,
    ) {
        if !matches!(step_id, "implement" | "review") {
            return;
        }
        self.composer.slash_completion = None;
        self.composer.file_completion = None;
        self.composer.popover = Some(ComposerPopover::WorkflowProfiles {
            step_id: step_id.to_owned(),
            scroll: 0,
            return_focus,
        });
    }

    pub(in crate::tui) fn dismiss_composer_workflow_profiles_dialog(&mut self) -> bool {
        let Some(ComposerPopover::WorkflowProfiles { return_focus, .. }) =
            self.composer.popover.clone()
        else {
            return false;
        };
        self.composer.popover = None;
        self.restore_workflow_dialog_focus(return_focus);
        true
    }

    pub(in crate::tui) fn restore_composer_workflow_step_profiles(
        &mut self,
        workflow_id: &str,
        step_id: &str,
    ) -> bool {
        self.update_workflow_node_override(workflow_id, step_id, |node| {
            node.role_selection = Some(crate::task_options::RoleSelection::ByDifficulty);
        })
    }

    pub(in crate::tui) fn handle_composer_workflow_profiles_key(
        &mut self,
        step_id: String,
        scroll: usize,
        return_focus: ComposerFocus,
        key: KeyEvent,
    ) {
        let next_scroll = match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                self.restore_workflow_dialog_focus(return_focus);
                return;
            }
            KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::Down => scroll.saturating_add(1),
            KeyCode::PageUp => scroll.saturating_sub(5),
            KeyCode::PageDown => scroll.saturating_add(5),
            KeyCode::Home => 0,
            KeyCode::End => usize::MAX,
            _ => scroll,
        };
        self.composer.popover = Some(ComposerPopover::WorkflowProfiles {
            step_id,
            scroll: next_scroll,
            return_focus,
        });
    }

    pub(in crate::tui) fn handle_composer_workflow_profiles_mouse_down(
        &mut self,
        column: u16,
        row: u16,
    ) -> bool {
        if !matches!(
            self.composer.popover,
            Some(ComposerPopover::WorkflowProfiles { .. })
        ) {
            return false;
        }
        let inside = self
            .layout
            .composer_workflow_profiles_dialog
            .is_some_and(|area| point_in_rect(column, row, area));
        if !inside {
            self.dismiss_composer_workflow_profiles_dialog();
        }
        true
    }

    pub(in crate::tui) fn handle_composer_workflow_profiles_wheel(&mut self, delta: isize) -> bool {
        let Some(ComposerPopover::WorkflowProfiles {
            step_id,
            scroll,
            return_focus,
        }) = self.composer.popover.clone()
        else {
            return false;
        };
        let scroll = if delta < 0 {
            scroll.saturating_sub(delta.unsigned_abs())
        } else {
            scroll.saturating_add(delta as usize)
        };
        self.composer.popover = Some(ComposerPopover::WorkflowProfiles {
            step_id,
            scroll,
            return_focus,
        });
        true
    }

    fn composer_workflow_profiles_model(
        &self,
        step_id: &str,
    ) -> Option<ComposerWorkflowProfilesModel> {
        let step = self.composer_workflow_step(step_id)?;
        let workflow_id = self.composer.workflow_id.clone();
        let profiles = self.workflow_preview_profiles(&workflow_id);
        let comparison = profiles.comparison_profiles(&step);
        let fallback_profile = profiles.display_profile(&step);

        let mut model_slots = Vec::new();
        for index in 0..4 {
            let profile = comparison.get(index).unwrap_or(&fallback_profile);
            model_slots.push(
                profile
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                    .map(str::to_owned),
            );
        }
        let disambiguated = model_labels(model_slots.iter().flatten().map(String::as_str));
        let mut disambiguated = disambiguated.into_iter();
        for slot in &mut model_slots {
            if slot.is_some() {
                *slot = disambiguated.next();
            }
        }

        let mut rows = Vec::with_capacity(4);
        for (index, difficulty) in Difficulty::DESCENDING.into_iter().enumerate() {
            let profile = comparison.get(index).unwrap_or(&fallback_profile);
            let [provider, model, effort] =
                profile_comparison_labels(profile, model_slots.get(index).cloned().flatten());
            let difficulty = difficulty.range_label(self.icon_mode == IconMode::Ascii);
            rows.push([difficulty, provider, model, effort]);
        }
        Some(ComposerWorkflowProfilesModel {
            title: format!("{} profiles", composer_workflow_step_title(step_id)),
            rows,
        })
    }

    pub(in crate::tui) fn composer_workflow_profiles_dialog_rect(
        &self,
        step_id: &str,
        width: u16,
        height: u16,
        preferred_width: u16,
        preferred_height: u16,
        area: Rect,
    ) -> Rect {
        let width = width.min(area.width);
        let height = height.min(area.height);
        if width == 0 || height == 0 {
            return Rect {
                x: area.x,
                y: area.y,
                width: 0,
                height: 0,
            };
        }
        let centered = centered_rect(width, height, area);
        let anchor = self
            .layout
            .composer_workflow_title_hits
            .iter()
            .find(|hit| hit.step_id == step_id)
            .map(|hit| hit.area)
            .or_else(|| {
                self.layout
                    .composer_workflow_profile_hits
                    .iter()
                    .find(|hit| hit.step_id == step_id)
                    .map(|hit| hit.area)
            });
        let Some(anchor) = anchor else {
            return centered;
        };
        if area.width < preferred_width.saturating_add(4)
            || area.height < preferred_height.saturating_add(2)
        {
            return centered;
        }
        let space_above = anchor.y.saturating_sub(area.y);
        if space_above < height {
            return centered;
        }
        let center_x = anchor.x.saturating_add(anchor.width / 2);
        let desired_x = center_x.saturating_sub(width / 2);
        let max_x = area.x.saturating_add(area.width.saturating_sub(width));
        Rect {
            x: desired_x.clamp(area.x, max_x),
            y: anchor.y.saturating_sub(height),
            width,
            height,
        }
    }

    pub(in crate::tui) fn render_composer_workflow_profiles_dialog(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        step_id: &str,
        scroll: usize,
    ) {
        let palette = self.palette;
        let Some(model) = self.composer_workflow_profiles_model(step_id) else {
            return;
        };
        let natural_width = composer_workflow_profiles_natural_width(&model);
        let preferred_width = natural_width.min(u16::MAX as usize) as u16;
        let popup_width = preferred_width.min(area.width);
        if popup_width == 0 {
            return;
        }
        let content_width = usize::from(popup_width.saturating_sub(4)).max(1);
        let body = composer_workflow_profiles_body_lines(&model, content_width, palette);
        let preferred_height = body.len().saturating_add(2).min(u16::MAX as usize) as u16;
        let popup = self.composer_workflow_profiles_dialog_rect(
            step_id,
            popup_width,
            preferred_height,
            preferred_width,
            preferred_height,
            area,
        );
        self.layout.composer_workflow_profiles_dialog = Some(popup);
        if popup.width == 0 || popup.height == 0 {
            return;
        }
        let content_width = usize::from(popup.width.saturating_sub(4)).max(1);
        let body = composer_workflow_profiles_body_lines(&model, content_width, palette);
        let inner = inner_panel_rect(popup);
        clear_surface(frame, popup, palette);
        frame.render_widget(panel_block(model.title.clone(), palette), popup);
        self.layout.popover_hits.push(PopoverHit {
            area: popup,
            kind: PopoverHitKind::ComposerWorkflowProfilesBody,
        });
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let body_viewport = usize::from(inner.height);
        let max_scroll = body.len().saturating_sub(body_viewport);
        let scroll = scroll.min(max_scroll);
        if let Some(ComposerPopover::WorkflowProfiles {
            scroll: current, ..
        }) = &mut self.composer.popover
        {
            *current = scroll;
        }
        let content_x = inner.x.saturating_add(1);
        let content_width = inner.width.saturating_sub(2);
        for (row_index, line) in body.iter().skip(scroll).take(body_viewport).enumerate() {
            let row = inner.y.saturating_add(row_index as u16);
            frame.render_widget(
                Paragraph::new(line.clone()),
                Rect {
                    x: content_x,
                    y: row,
                    width: content_width,
                    height: 1,
                },
            );
        }
    }
}

fn composer_workflow_step_title(step_id: &str) -> &'static str {
    match step_id {
        "implement" => "Implement",
        "review" => "Review",
        _ => "Step",
    }
}

fn profile_default_label(profile: &HarnessProfile) -> &'static str {
    match profile.harness.real_kind() {
        HarnessKind::Antigravity
        | HarnessKind::Muse
        | HarnessKind::Claude
        | HarnessKind::Copilot => "Auto",
        HarnessKind::OpenCode => "Default",
        HarnessKind::Codex => "",
        HarnessKind::FakeCodex
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode
        | HarnessKind::FakeMuse
        | HarnessKind::FakeCopilot => unreachable!("real_kind normalizes fake harness variants"),
    }
}

pub(super) fn profile_comparison_labels(
    profile: &HarnessProfile,
    disambiguated_model: Option<String>,
) -> [String; 3] {
    let provider = profile.harness.display_name().to_owned();
    let default = profile_default_label(profile);
    let model = disambiguated_model.unwrap_or_else(|| {
        let raw = profile
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(default);
        if raw.is_empty() {
            String::new()
        } else {
            model_label(raw)
        }
    });
    let effort = profile
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
        .unwrap_or(default);
    let effort = if effort.is_empty() {
        String::new()
    } else {
        review_effort_label(effort).to_owned()
    };
    [provider, model, effort]
}

struct ComposerWorkflowProfilesModel {
    title: String,
    rows: Vec<[String; 4]>,
}

const PROFILE_HEADERS: [&str; 4] = ["Difficulty", "Provider", "Model", "Effort"];

fn composer_workflow_profiles_table_rows(
    model: &ComposerWorkflowProfilesModel,
) -> Vec<[String; 4]> {
    let difficulty_name_width = model
        .rows
        .iter()
        .filter_map(|row| row[0].split_once(" (").map(|(name, _)| display_width(name)))
        .max()
        .unwrap_or(0);
    model
        .rows
        .iter()
        .map(|row| {
            let difficulty = row[0]
                .split_once(" (")
                .map(|(name, rest)| {
                    format!(
                        "{} ({})",
                        pad_display_width(name, difficulty_name_width),
                        rest.trim_end_matches(')')
                    )
                })
                .unwrap_or_else(|| row[0].clone());
            [difficulty, row[1].clone(), row[2].clone(), row[3].clone()]
        })
        .collect()
}

fn profile_table_desired_widths(rows: &[[String; 4]]) -> [usize; 4] {
    std::array::from_fn(|column| {
        rows.iter()
            .map(|row| display_width(&row[column]))
            .max()
            .unwrap_or(0)
            .max(display_width(PROFILE_HEADERS[column]))
    })
}

fn composer_workflow_profiles_natural_width(model: &ComposerWorkflowProfilesModel) -> usize {
    let rows = composer_workflow_profiles_table_rows(model);
    let desired = profile_table_desired_widths(&rows);
    let table = desired.iter().copied().sum::<usize>().saturating_add(3 * 3);
    // Borders, one column of padding on each side, and room for the title.
    table
        .saturating_add(4)
        .max(display_width(&model.title).saturating_add(4))
}

fn profile_wrapped_cell_lines(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let lines = wrap_display_columns(text, width);
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

fn profile_column_widths(
    desired: [usize; 4],
    minimums: [usize; 4],
    available: usize,
) -> [usize; 4] {
    if desired.iter().sum::<usize>() <= available {
        return desired;
    }
    let minimum_total = minimums.iter().sum::<usize>();
    if available <= minimum_total {
        return minimums;
    }
    let extra = available - minimum_total;
    let deficits = [
        desired[0].saturating_sub(minimums[0]),
        desired[1].saturating_sub(minimums[1]),
        desired[2].saturating_sub(minimums[2]),
        desired[3].saturating_sub(minimums[3]),
    ];
    let total_deficit = deficits.iter().sum::<usize>();
    if total_deficit == 0 {
        return minimums;
    }
    let mut widths = minimums;
    let mut assigned = 0;
    for (width, deficit) in widths.iter_mut().zip(deficits) {
        let share = extra.saturating_mul(deficit) / total_deficit;
        *width += share;
        assigned += share;
    }
    let mut leftover = extra - assigned;
    for (width, desired) in widths.iter_mut().zip(desired) {
        let add = leftover.min(desired.saturating_sub(*width));
        *width += add;
        leftover -= add;
    }
    widths
}

fn push_profile_wrapped_line(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    style: Style,
) {
    for part in profile_wrapped_cell_lines(text, width.max(1)) {
        lines.push(Line::from(Span::styled(part, style)));
    }
}

fn push_profile_hanging_line(
    lines: &mut Vec<Line<'static>>,
    prefix: &str,
    value: &str,
    width: usize,
    label_style: Style,
    value_style: Style,
) {
    if width == 0 {
        return;
    }
    let prefix_width = display_width(prefix);
    if prefix_width.saturating_add(1) >= width {
        push_profile_wrapped_line(lines, prefix.trim(), width, label_style);
        let value_width = width.saturating_sub(2).max(1);
        for part in profile_wrapped_cell_lines(value, value_width) {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(part, value_style),
            ]));
        }
        return;
    }
    let value_width = width - prefix_width;
    for (index, part) in profile_wrapped_cell_lines(value, value_width)
        .into_iter()
        .enumerate()
    {
        let mut spans = Vec::new();
        if index == 0 {
            spans.push(Span::styled(prefix.to_owned(), label_style));
        } else {
            spans.push(Span::raw(" ".repeat(prefix_width)));
        }
        spans.push(Span::styled(part, value_style));
        lines.push(Line::from(spans));
    }
}

fn profile_table_line(
    cells: &[String; 4],
    widths: [usize; 4],
    gap: usize,
    style: Style,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (column, cell) in cells.iter().enumerate() {
        if column > 0 {
            spans.push(Span::raw(" ".repeat(gap)));
        }
        let padded = pad_display_width(cell, widths[column]);
        let padded = if column == 3 {
            padded.trim_end().to_owned()
        } else {
            padded
        };
        spans.push(Span::styled(padded, style));
    }
    Line::from(spans)
}

fn push_profile_table_lines(
    lines: &mut Vec<Line<'static>>,
    header_strings: &[String; 4],
    rows: &[[String; 4]],
    widths: [usize; 4],
    gap: usize,
    muted_style: Style,
    text_style: Style,
) {
    lines.push(profile_table_line(header_strings, widths, gap, muted_style));
    for row in rows {
        let cell_lines: [Vec<String>; 4] =
            std::array::from_fn(|column| profile_wrapped_cell_lines(&row[column], widths[column]));
        let height = cell_lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_index in 0..height {
            let cells: [String; 4] = std::array::from_fn(|column| {
                cell_lines[column]
                    .get(line_index)
                    .cloned()
                    .unwrap_or_default()
            });
            lines.push(profile_table_line(&cells, widths, gap, text_style));
        }
    }
}

fn composer_workflow_profiles_body_lines(
    model: &ComposerWorkflowProfilesModel,
    width: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let text_style = palette.text_style();
    let muted_style = palette.muted_style();
    let mut lines = Vec::new();
    let header_strings: [String; 4] =
        std::array::from_fn(|column| PROFILE_HEADERS[column].to_owned());
    let table_rows = composer_workflow_profiles_table_rows(model);
    let desired = profile_table_desired_widths(&table_rows);
    let desired_total = desired.iter().sum::<usize>();
    let fitting_gap = [3, 2, 1]
        .into_iter()
        .find(|gap| desired_total.saturating_add(gap * 3) <= width);
    if let Some(gap) = fitting_gap {
        lines.push(profile_table_line(
            &header_strings,
            desired,
            gap,
            muted_style,
        ));
        for row in &table_rows {
            lines.push(profile_table_line(row, desired, gap, text_style));
        }
    } else {
        let gap = 1;
        let minimums = [
            desired[0],
            display_width(PROFILE_HEADERS[1]),
            display_width(PROFILE_HEADERS[2]),
            display_width(PROFILE_HEADERS[3]),
        ];
        let minimum_total = minimums.iter().sum::<usize>() + gap * 3;
        if width >= minimum_total {
            let available = width - gap * 3;
            let widths = profile_column_widths(desired, minimums, available);
            push_profile_table_lines(
                &mut lines,
                &header_strings,
                &table_rows,
                widths,
                gap,
                muted_style,
                text_style,
            );
        } else {
            for row in &model.rows {
                push_profile_wrapped_line(&mut lines, &row[0], width, text_style);
                for (label, value) in [
                    ("Provider", &row[1]),
                    ("Model", &row[2]),
                    ("Effort", &row[3]),
                ] {
                    let prefix = format!("  {label}: ");
                    push_profile_hanging_line(
                        &mut lines,
                        &prefix,
                        value,
                        width,
                        muted_style,
                        text_style,
                    );
                }
            }
        }
    }
    lines
}
