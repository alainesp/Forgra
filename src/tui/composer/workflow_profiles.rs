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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ComposerWorkflowHeaderNode {
    pub(in crate::tui) content_start: usize,
    pub(in crate::tui) content_end: usize,
    pub(in crate::tui) content_center: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ComposerWorkflowHeaderGeometry {
    pub(in crate::tui) scroll_x: usize,
    pub(in crate::tui) preview_width: usize,
    pub(in crate::tui) implement: Option<ComposerWorkflowHeaderNode>,
    pub(in crate::tui) review: Option<ComposerWorkflowHeaderNode>,
}

pub(in crate::tui) fn composer_workflow_header_geometry(
    graph: &WorkflowGraph,
    composer_layout: &ComposerWorkflowGraphLayout,
    scroll_x: usize,
    preview_width: usize,
) -> ComposerWorkflowHeaderGeometry {
    let node = |step_id: &str| {
        let step_index = graph.steps().iter().position(|step| step.id == step_id)?;
        let node = composer_layout
            .layout
            .nodes
            .iter()
            .find(|node| node.step_index == step_index)?;
        let content_start = node.x;
        let content_end = node.x.saturating_add(node.width);
        if node.width == 0
            || content_end <= scroll_x
            || content_start >= scroll_x.saturating_add(preview_width)
        {
            return None;
        }
        Some(ComposerWorkflowHeaderNode {
            content_start,
            content_end,
            content_center: node.x.saturating_add(node.width / 2),
        })
    };
    ComposerWorkflowHeaderGeometry {
        scroll_x,
        preview_width,
        implement: node("implement"),
        review: node("review"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderProfileControl {
    AutoProfiles,
    ManualFull,
    ManualOnly,
}

impl HeaderProfileControl {
    fn width(self) -> usize {
        match self {
            Self::AutoProfiles => display_width("[4 profiles]"),
            Self::ManualFull => display_width("Manual") + 1 + display_width("[Use profiles]"),
            Self::ManualOnly => display_width("Manual"),
        }
    }
}

#[derive(Debug, Clone)]
struct HeaderControlSpec {
    step_id: &'static str,
    kind: HeaderProfileControl,
    width: usize,
    desired_center: i64,
}

fn composer_profile_button_style(focused: bool, palette: ThemePalette) -> Style {
    let style = Style::default().fg(palette.accent);
    if focused {
        style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        style
    }
}

fn composer_manual_label_style(palette: ThemePalette) -> Style {
    Style::default().fg(palette.renamed)
}

impl TuiApp {
    fn composer_workflow_step_is_manual(&self, workflow_id: &str, step_id: &str) -> bool {
        let options = self.workflow_options(workflow_id);
        options
            .harness_override_for_step(step_id)
            .is_some_and(|override_| override_.manual())
    }

    fn header_control_choices(
        &self,
        step_id: &str,
        workflow_id: &str,
        node: Option<ComposerWorkflowHeaderNode>,
    ) -> Vec<Option<HeaderProfileControl>> {
        if node.is_none() {
            return vec![None];
        }
        let manual = self.composer_workflow_step_is_manual(workflow_id, step_id);
        let mut choices = Vec::new();
        if manual {
            choices.push(Some(HeaderProfileControl::ManualFull));
            choices.push(Some(HeaderProfileControl::ManualOnly));
        } else {
            choices.push(Some(HeaderProfileControl::AutoProfiles));
        }
        choices.push(None);
        choices
    }

    fn layout_header_profile_controls(
        area_x: u16,
        area_width: u16,
        prefix_before_name: usize,
        min_name_width: usize,
        specs: &[HeaderControlSpec],
    ) -> Option<(Vec<i64>, usize)> {
        const GAP: usize = 1;
        let area_left = i64::from(area_x);
        let area_right = area_left.checked_add(i64::from(area_width))?;
        let name_start = area_left.checked_add(prefix_before_name as i64)?;
        if specs.is_empty() {
            let allowed = area_right.saturating_sub(name_start).max(0) as usize;
            if area_width as usize <= prefix_before_name {
                return None;
            }
            return Some((Vec::new(), allowed));
        }
        let controls_width: i64 = specs
            .iter()
            .map(|spec| spec.width as i64)
            .sum::<i64>()
            .saturating_add(GAP as i64 * specs.len().saturating_sub(1) as i64);
        let min_controls_start = name_start
            .checked_add(min_name_width as i64)?
            .checked_add(GAP as i64)?;
        if min_controls_start.saturating_add(controls_width) > area_right {
            return None;
        }
        let mut after_widths = vec![0_i64; specs.len()];
        let mut suffix = 0_i64;
        for index in (0..specs.len()).rev() {
            after_widths[index] = suffix;
            suffix = suffix
                .saturating_add(specs[index].width as i64)
                .saturating_add(GAP as i64);
        }
        let mut xs = vec![0_i64; specs.len()];
        for index in 0..specs.len() {
            let lower = if index == 0 {
                min_controls_start
            } else {
                xs[index - 1] + specs[index - 1].width as i64 + GAP as i64
            };
            let upper = area_right
                .saturating_sub(specs[index].width as i64)
                .saturating_sub(after_widths[index]);
            if lower > upper {
                return None;
            }
            let desired_left = specs[index].desired_center - specs[index].width as i64 / 2;
            xs[index] = desired_left.clamp(lower, upper);
        }
        // Pull earlier controls left when a later desired center was displaced.
        for index in (0..specs.len()).rev() {
            let lower = if index == 0 {
                min_controls_start
            } else {
                xs[index - 1] + specs[index - 1].width as i64 + GAP as i64
            };
            let desired_left = specs[index].desired_center - specs[index].width as i64 / 2;
            if xs[index] > desired_left && xs[index] > lower {
                let target = xs[index]
                    .saturating_sub(xs[index] - desired_left)
                    .max(lower);
                let max_target = if index + 1 < specs.len() {
                    xs[index + 1] - specs[index].width as i64 - GAP as i64
                } else {
                    area_right - specs[index].width as i64
                };
                xs[index] = target.min(max_target).max(lower);
            }
        }
        let allowed_name_width = xs[0]
            .saturating_sub(GAP as i64)
            .saturating_sub(name_start)
            .max(0) as usize;
        Some((xs, allowed_name_width))
    }

    pub(in crate::tui) fn composer_workflow_header_line(
        &mut self,
        area: Rect,
        y: u16,
        geometry: &ComposerWorkflowHeaderGeometry,
    ) -> Line<'static> {
        let palette = self.palette;
        let focus_active = self.focus_pane == FocusPane::Composer;
        let workflow_id = self.composer.workflow_id.clone();
        const MODE_LABEL: &str = "Workflow";
        let prefix_before_name = display_width(" ")
            .saturating_add(display_width(MODE_LABEL))
            .saturating_add(display_width(": "));
        let min_name_width = 1usize;
        let control_specs = |kind: Option<HeaderProfileControl>,
                             step_id: &'static str,
                             node: Option<ComposerWorkflowHeaderNode>| {
            match (kind, node) {
                (Some(kind), Some(node)) => Some(HeaderControlSpec {
                    step_id,
                    kind,
                    width: kind.width(),
                    desired_center: i64::from(area.x)
                        .saturating_add(node.content_center as i64)
                        .saturating_sub(geometry.scroll_x as i64),
                }),
                _ => None,
            }
        };
        let implement_manual = self.composer_workflow_step_is_manual(&workflow_id, "implement");
        let review_manual = self.composer_workflow_step_is_manual(&workflow_id, "review");
        let implement_choices =
            self.header_control_choices("implement", &workflow_id, geometry.implement);
        let review_choices = self.header_control_choices("review", &workflow_id, geometry.review);
        let mut candidates = Vec::new();
        for (implement_order, implement_choice) in implement_choices.iter().enumerate() {
            for (review_order, review_choice) in review_choices.iter().enumerate() {
                let mut manual_omitted = 0usize;
                let mut manual_fallback = 0usize;
                let mut auto_omitted = 0usize;
                for (manual, choice) in [
                    (implement_manual, implement_choice),
                    (review_manual, review_choice),
                ] {
                    match (manual, choice) {
                        (true, Some(HeaderProfileControl::ManualFull))
                        | (false, Some(HeaderProfileControl::AutoProfiles)) => {}
                        (true, Some(HeaderProfileControl::ManualOnly)) => {
                            manual_fallback += 1;
                        }
                        (true, None) => manual_omitted += 1,
                        (false, None) => auto_omitted += 1,
                        _ => {}
                    }
                }
                candidates.push((
                    manual_omitted,
                    auto_omitted,
                    manual_fallback,
                    implement_order + review_order,
                    *implement_choice,
                    *review_choice,
                ));
            }
        }
        candidates.sort_by_key(
            |(manual_omitted, auto_omitted, manual_fallback, order, _, _)| {
                (*manual_omitted, *auto_omitted, *manual_fallback, *order)
            },
        );
        let mut chosen: Option<(Vec<(i64, HeaderControlSpec)>, usize)> = None;
        for (_, _, _, _, implement_choice, review_choice) in candidates {
            let mut specs = Vec::new();
            if let Some(spec) = control_specs(implement_choice, "implement", geometry.implement) {
                specs.push(spec);
            }
            if let Some(spec) = control_specs(review_choice, "review", geometry.review) {
                specs.push(spec);
            }
            specs.sort_by_key(|spec| spec.desired_center);
            if let Some((xs, allowed_name_width)) = Self::layout_header_profile_controls(
                area.x,
                area.width,
                prefix_before_name,
                min_name_width,
                &specs,
            ) {
                let placements = xs.into_iter().zip(specs).collect::<Vec<_>>();
                chosen = Some((placements, allowed_name_width));
                break;
            }
        }
        let (placements, allowed_name_width) = chosen.unwrap_or_else(|| (Vec::new(), 0));

        let mut spans = Vec::new();
        let mut x = area.x;
        push_raw(&mut spans, &mut x, " ");
        let mode_focused = focus_active && self.composer.focus == ComposerFocus::Mode;
        let mode_style = composer_chip_style(ComposerChip::Mode, mode_focused, palette);
        spans.push(Span::styled(MODE_LABEL.to_owned(), mode_style));
        self.layout.composer_control_hits.push(ComposerControlHit {
            control: ComposerChip::Mode,
            x_start: x,
            x_end: x
                .saturating_add(display_width(MODE_LABEL) as u16)
                .saturating_sub(1),
            y,
        });
        x = x.saturating_add(display_width(MODE_LABEL) as u16);
        push_raw(&mut spans, &mut x, ": ");

        let target_label = if display_width(&workflow_id) > allowed_name_width {
            truncate_display_width(&workflow_id, allowed_name_width)
        } else {
            workflow_id.clone()
        };
        let target_width = display_width(&target_label);
        if target_width > 0 {
            let target_focused = focus_active && self.composer.focus == ComposerFocus::Target;
            let target_style = composer_chip_style(ComposerChip::Target, target_focused, palette);
            spans.push(Span::styled(target_label, target_style));
            self.layout.composer_control_hits.push(ComposerControlHit {
                control: ComposerChip::Target,
                x_start: x,
                x_end: x
                    .saturating_add(target_width.min(usize::from(u16::MAX)) as u16)
                    .saturating_sub(1),
                y,
            });
            x = x.saturating_add(target_width.min(usize::from(u16::MAX)) as u16);
        }

        let mut placements = placements;
        placements.sort_by_key(|(x, _)| *x);
        for (placement_x, spec) in placements {
            let placement_x = placement_x.clamp(i64::from(area.x), i64::from(area.right())) as u16;
            if placement_x > x {
                spans.push(Span::raw(" ".repeat(usize::from(placement_x - x))));
                x = placement_x;
            }
            let focused = focus_active
                && match spec.step_id {
                    "implement" => self.composer.focus == ComposerFocus::Implement,
                    "review" => self.composer.focus == ComposerFocus::Review,
                    _ => false,
                };
            match spec.kind {
                HeaderProfileControl::AutoProfiles => {
                    let label = "[4 profiles]";
                    let width = display_width(label) as u16;
                    spans.push(Span::styled(
                        label.to_owned(),
                        composer_profile_button_style(focused, palette),
                    ));
                    self.layout
                        .composer_workflow_profile_hits
                        .push(ComposerWorkflowProfileHit {
                            workflow_id: workflow_id.clone(),
                            step_id: spec.step_id.to_owned(),
                            action: ComposerWorkflowProfileAction::OpenProfiles,
                            area: Rect {
                                x,
                                y,
                                width,
                                height: 1,
                            },
                        });
                    x = x.saturating_add(width);
                }
                HeaderProfileControl::ManualFull => {
                    let label = "Manual";
                    let label_width = display_width(label) as u16;
                    spans.push(Span::styled(
                        label.to_owned(),
                        composer_manual_label_style(palette),
                    ));
                    x = x.saturating_add(label_width);
                    spans.push(Span::raw(" "));
                    x = x.saturating_add(1);
                    let button = "[Use profiles]";
                    let button_width = display_width(button) as u16;
                    let button_x = x;
                    spans.push(Span::styled(
                        button.to_owned(),
                        composer_profile_button_style(focused, palette),
                    ));
                    self.layout
                        .composer_workflow_profile_hits
                        .push(ComposerWorkflowProfileHit {
                            workflow_id: workflow_id.clone(),
                            step_id: spec.step_id.to_owned(),
                            action: ComposerWorkflowProfileAction::RestoreProfiles,
                            area: Rect {
                                x: button_x,
                                y,
                                width: button_width,
                                height: 1,
                            },
                        });
                    x = x.saturating_add(button_width);
                }
                HeaderProfileControl::ManualOnly => {
                    let label = "Manual";
                    let width = display_width(label) as u16;
                    spans.push(Span::styled(
                        label.to_owned(),
                        composer_manual_label_style(palette),
                    ));
                    x = x.saturating_add(width);
                }
            }
        }
        Line::from(spans)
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

    fn restore_composer_focus_after_profiles_dialog(&mut self, return_focus: ComposerFocus) {
        if self.composer_visible() {
            self.focus_pane = FocusPane::Composer;
        }
        self.composer.focus = return_focus;
        self.composer.reset_caret_blink();
    }

    pub(in crate::tui) fn dismiss_composer_workflow_profiles_dialog(&mut self) -> bool {
        let Some(ComposerPopover::WorkflowProfiles { return_focus, .. }) =
            self.composer.popover.clone()
        else {
            return false;
        };
        self.composer.popover = None;
        self.restore_composer_focus_after_profiles_dialog(return_focus);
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
                self.restore_composer_focus_after_profiles_dialog(return_focus);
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
        let close = self.layout.popover_hits.iter().rev().any(|hit| {
            hit.kind == PopoverHitKind::ComposerWorkflowProfilesClose
                && point_in_rect(column, row, hit.area)
        });
        if close {
            self.dismiss_composer_workflow_profiles_dialog();
            return true;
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
        let manual = profiles.is_manual_step(&step);
        let comparison = profiles.comparison_profiles(&step);
        let manual_profile = manual.then(|| profiles.display_profile(&step));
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
        let manual_model_slot = manual_profile.as_ref().map(|profile| {
            let slot = model_slots.len();
            model_slots.push(
                profile
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                    .map(str::to_owned),
            );
            slot
        });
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
            let difficulty = format!("{} ({})", difficulty.name(), difficulty.range());
            rows.push([difficulty, provider, model, effort]);
        }
        let manual = manual_profile.map(|profile| {
            let model = manual_model_slot.and_then(|slot| model_slots.get(slot).cloned().flatten());
            profile_comparison_labels(&profile, model)
        });
        Some(ComposerWorkflowProfilesModel {
            title: format!("{} profiles", composer_workflow_step_title(step_id)),
            manual,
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
        let Some(anchor) = self
            .layout
            .composer_workflow_title_hits
            .iter()
            .find(|hit| hit.step_id == step_id)
            .map(|hit| hit.area)
        else {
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
        let preferred_content_width = natural_width.clamp(48, 92);
        let preferred_width = preferred_content_width
            .saturating_add(4)
            .min(u16::MAX as usize) as u16;
        let popup_width = preferred_width.min(area.width);
        if popup_width == 0 {
            return;
        }
        let content_width = usize::from(popup_width.saturating_sub(4)).max(1);
        let body = composer_workflow_profiles_body_lines(&model, content_width, palette);
        let preferred_height = body.len().saturating_add(3).min(u16::MAX as usize) as u16;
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
        frame.render_widget(Clear, popup);
        frame.render_widget(panel_block(model.title.clone(), palette), popup);
        self.layout.popover_hits.push(PopoverHit {
            area: popup,
            kind: PopoverHitKind::ComposerWorkflowProfilesBody,
        });
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let close_reserved = inner.height.min(1);
        let body_viewport = usize::from(inner.height.saturating_sub(close_reserved));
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
        let close_label = "[Close]";
        let close_width = display_width(close_label) as u16;
        if inner.height >= 1 && content_width >= close_width {
            let close_x = content_x.saturating_add(content_width.saturating_sub(close_width));
            let close_y = inner.y.saturating_add(inner.height.saturating_sub(1));
            let close_rect = Rect {
                x: close_x,
                y: close_y,
                width: close_width,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(Span::styled(
                    close_label.to_owned(),
                    primary_dialog_button_style(palette),
                )),
                close_rect,
            );
            self.layout.popover_hits.push(PopoverHit {
                area: close_rect,
                kind: PopoverHitKind::ComposerWorkflowProfilesClose,
            });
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

fn profile_default_model_label(profile: &HarnessProfile) -> &'static str {
    match profile.harness.real_kind() {
        HarnessKind::Antigravity => "Auto",
        HarnessKind::OpenCode => "Default",
        _ => "",
    }
}

fn profile_default_effort_label(profile: &HarnessProfile) -> &'static str {
    match profile.harness.real_kind() {
        HarnessKind::Antigravity => "Auto",
        HarnessKind::OpenCode => "Default",
        _ => "",
    }
}

fn profile_comparison_labels(
    profile: &HarnessProfile,
    disambiguated_model: Option<String>,
) -> [String; 3] {
    let provider = profile.harness.display_name().to_owned();
    let model = disambiguated_model.unwrap_or_else(|| {
        let raw = profile
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| profile_default_model_label(profile));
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
        .unwrap_or_else(|| profile_default_effort_label(profile));
    let effort = if effort.is_empty() {
        String::new()
    } else {
        review_effort_label(effort).to_owned()
    };
    [provider, model, effort]
}

struct ComposerWorkflowProfilesModel {
    title: String,
    manual: Option<[String; 3]>,
    rows: Vec<[String; 4]>,
}

fn composer_workflow_profiles_natural_width(model: &ComposerWorkflowProfilesModel) -> usize {
    let mut width = display_width("Plan difficulty selects one profile.")
        .max(display_width("Missing score uses XHigh."));
    width = width.max(display_width(&model.title).saturating_add(2));
    if let Some(manual) = &model.manual {
        let line = format!(
            "Current manual: {} / {} / {}",
            manual[0], manual[1], manual[2]
        );
        width = width.max(display_width(&line)).max(display_width(
            "Difficulty profiles are inactive. Choose Use profiles to restore them.",
        ));
    }
    let headers = ["Difficulty", "Provider", "Model", "Effort"];
    let mut table = 0usize;
    for column in 0..4 {
        let cell = model
            .rows
            .iter()
            .map(|row| display_width(&row[column]))
            .max()
            .unwrap_or(0)
            .max(display_width(headers[column]));
        table = table.saturating_add(cell);
    }
    width.max(table.saturating_add(3 * 3))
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

fn composer_workflow_profiles_body_lines(
    model: &ComposerWorkflowProfilesModel,
    width: usize,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let text_style = palette.text_style();
    let muted_style = palette.muted_style();
    let mut lines = Vec::new();
    lines.push(Line::from(""));
    push_profile_wrapped_line(
        &mut lines,
        "Plan difficulty selects one profile.",
        width,
        text_style,
    );
    push_profile_wrapped_line(&mut lines, "Missing score uses XHigh.", width, text_style);
    lines.push(Line::from(""));
    if let Some(manual) = &model.manual {
        let manual_line = format!(
            "Current manual: {} / {} / {}",
            manual[0], manual[1], manual[2]
        );
        push_profile_wrapped_line(&mut lines, &manual_line, width, text_style);
        push_profile_wrapped_line(
            &mut lines,
            "Difficulty profiles are inactive. Choose Use profiles to restore them.",
            width,
            text_style,
        );
        lines.push(Line::from(""));
    }
    let headers = ["Difficulty", "Provider", "Model", "Effort"];
    let header_strings: [String; 4] = std::array::from_fn(|column| headers[column].to_owned());
    let difficulty_name_width = model
        .rows
        .iter()
        .filter_map(|row| row[0].split_once(" (").map(|(name, _)| display_width(name)))
        .max()
        .unwrap_or(0);
    let table_rows: Vec<[String; 4]> = model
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
        .collect();
    let desired: [usize; 4] = std::array::from_fn(|column| {
        table_rows
            .iter()
            .map(|row| display_width(&row[column]))
            .max()
            .unwrap_or(0)
            .max(display_width(headers[column]))
    });
    let minimums = [
        desired[0].max(display_width(headers[0])),
        display_width(headers[1]),
        display_width(headers[2]),
        display_width(headers[3]),
    ];
    let gap = 3;
    let minimum_total = minimums.iter().sum::<usize>() + gap * 3;
    if width >= minimum_total {
        let available = width - gap * 3;
        let widths = profile_column_widths(desired, minimums, available);
        lines.push(profile_table_line(
            &header_strings,
            widths,
            gap,
            muted_style,
        ));
        for row in &table_rows {
            let cell_lines: [Vec<String>; 4] = std::array::from_fn(|column| {
                profile_wrapped_cell_lines(&row[column], widths[column])
            });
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
    lines.push(Line::from(""));
    lines
}
