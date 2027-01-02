use super::*;
use crate::artifacts::ModelSelection;
use crate::harness_catalog::{ANTIGRAVITY_DEFAULT_EFFORT, ANTIGRAVITY_DEFAULT_MODEL};
use crate::task_runner::plan_models::{Change, Choices, Submission};
use crate::tui::shell::settings::{
    PickerEntry, effort_picker_entries, effort_picker_value, model_picker_entries,
};
use std::sync::Arc;

type Control = (usize, usize);
pub(in crate::tui) type CellHit = (usize, u16, u16, Control);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct Editor {
    pub(in crate::tui) choices: Option<Arc<Choices>>,
    pub(in crate::tui) changes: Vec<Change>,
    pub(in crate::tui) refactor: Option<bool>,
    focus: Option<Control>,
    reveal_focus: bool,
    pub(in crate::tui) hits: Vec<(Rect, Control)>,
    press: Option<(u16, u16, Control)>,
    picker: Option<Picker>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Picker {
    entries: Vec<PickerEntry>,
    query: String,
    selected: usize,
    hits: Vec<(Rect, usize)>,
}

impl Picker {
    fn matches(&self) -> Vec<&PickerEntry> {
        let query = self.query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                e.label.to_lowercase().contains(&query) || e.value.to_lowercase().contains(&query)
            })
            .collect()
    }

    fn move_by(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.matches().len().saturating_sub(1));
    }
}

impl PlanDocument {
    pub(in crate::tui) fn editable_body(
        &self,
        editor: &Editor,
        width: u16,
        palette: ThemePalette,
        icons: IconMode,
    ) -> (SelectableDialogBody, Vec<CellHit>) {
        let Some(choices) = &editor.choices else {
            return (self.rating_body(width, palette, icons), vec![]);
        };

        let reason = self.reason().unwrap_or_default();
        let mut forecast =
            if editor.changes.is_empty() && choices.refactor.is_none() && self.origin.is_none() {
                self.forecast.clone()
            } else {
                model_execution::Forecast::from_rows(choices.original.iter().map(|s| {
                    choices
                        .expected
                        .iter()
                        .find(|v| v.step == s.step)
                        .unwrap_or(s)
                }))
            };
        for (i, row) in choices.original.iter().enumerate() {
            if row.step == "refactor"
                && let Some((min, auto)) = choices.refactor
            {
                forecast.set_refactor(
                    i,
                    min,
                    editor.refactor,
                    auto,
                    editor.change("refactor").map(|c| &c.selection),
                );
                continue;
            }
            if let Some(change) = editor.change(&row.step) {
                forecast.mark_manual(i, &change.selection);
            }
        }
        if choices
            .refactor
            .is_some_and(|(min, _)| min == crate::harness_config::RefactorMinimum::Disabled)
            && !choices.original.iter().any(|row| row.step == "refactor")
        {
            forecast.push_disabled_refactor();
        }
        forecast_body(
            false,
            &model_execution::ascii(reason, icons),
            &forecast,
            width,
            palette,
            icons,
            Some(editor),
        )
    }
}

impl PlanReading {
    pub(in crate::tui) fn submission<'a>(
        &'a self,
        plan: &'a PlanDocument,
    ) -> Option<Submission<'a>> {
        let execution = self.execution?;
        Some(Submission {
            refactor: self.editor.refactor,
            sequence: plan.origin.as_ref().map_or(execution, |(id, _)| *id),
            revision: plan
                .origin
                .as_ref()
                .map(|(_, original)| (execution, original.as_str())),
            markdown: &plan.markdown,
            changes: &self.editor.changes,
        })
    }
}

impl Editor {
    fn runs(&self) -> bool {
        self.choices
            .as_ref()
            .and_then(|c| c.refactor)
            .is_some_and(|(min, auto)| {
                min != crate::harness_config::RefactorMinimum::Disabled
                    && self.refactor.unwrap_or(auto)
            })
    }

    fn refactor_row(&self) -> Option<usize> {
        let choices = self.choices.as_ref()?;
        let (min, _) = choices.refactor?;
        if min == crate::harness_config::RefactorMinimum::Disabled {
            return None;
        }
        choices.original.iter().position(|s| s.step == "refactor")
    }

    pub(super) fn cycle_refactor(&mut self) -> bool {
        let Some(row) = self.refactor_row() else {
            return false;
        };
        self.refactor = match self.refactor {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
        if !self.runs() {
            self.changes.retain(|c| c.selection.step != "refactor");
        }
        self.focus = Some((row, 0));
        self.reveal_focus = true;
        true
    }

    fn change(&self, step: &str) -> Option<&Change> {
        self.changes.iter().find(|c| c.selection.step == step)
    }

    pub(in crate::tui) fn active(&self, row: usize, col: usize) -> bool {
        let Some(choices) = &self.choices else {
            return false;
        };
        choices.original.get(row).is_some_and(|s| {
            if s.step == "refactor" && col == 0 {
                return choices.refactor.is_some_and(|(min, _)| {
                    min != crate::harness_config::RefactorMinimum::Disabled
                });
            }
            (s.step != "refactor" || self.runs())
                && choices.editable(&s.step)
                && ((1..=3).contains(&col) || (col == 4 && self.change(&s.step).is_some()))
        })
    }

    pub(super) fn cycle(&mut self, forward: bool) {
        let Some(choices) = &self.choices else { return };
        let controls: Vec<_> = (0..choices.original.len())
            .flat_map(|i| (0..=4).map(move |j| (i, j)))
            .filter(|&(i, j)| self.active(i, j))
            .collect();
        let n = controls.len();
        if n == 0 {
            return;
        }
        let current = controls.iter().position(|&c| Some(c) == self.focus);
        let next = if forward {
            current.map_or(0, |i| (i + 1) % n)
        } else {
            (current.unwrap_or(0) + n - 1) % n
        };
        self.focus = Some(controls[next]);
        self.reveal_focus = true;
    }

    pub(super) fn reveal(&mut self, hits: &[CellHit], scroll: &mut usize, height: u16, max: usize) {
        if std::mem::take(&mut self.reveal_focus)
            && let Some(&(y, ..)) = hits.iter().find(|h| Some(h.3) == self.focus)
            && (y < *scroll || y >= *scroll + height as usize)
        {
            *scroll = y.min(max);
        }
    }

    pub(super) fn decorate(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        scroll: usize,
        hits: &[CellHit],
        focused: bool,
    ) {
        for &(row, x, width, control) in hits {
            if row < scroll || row >= scroll + area.height as usize || x >= area.width {
                continue;
            }
            let rect = Rect::new(
                area.x + x,
                area.y + (row - scroll) as u16,
                width.min(area.width - x),
                1,
            );
            let mut style = Style::default().add_modifier(Modifier::UNDERLINED);
            if focused && self.focus == Some(control) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            frame.buffer_mut().set_style(rect, style);
            self.hits.push((rect, control));
        }
    }

    fn displayed(&self, i: usize) -> Option<ModelSelection> {
        let choices = self.choices.as_ref()?;
        let original = choices.original.get(i)?;
        if let Some(change) = self.change(&original.step) {
            return Some(change.selection.clone());
        }
        let mut row = if self.changes.is_empty() && choices.refactor.is_none() {
            original.clone()
        } else {
            choices
                .expected
                .iter()
                .find(|s| s.step == original.step)?
                .clone()
        };
        if row.harness == HarnessKind::Antigravity && row.model.is_none() {
            row.model = Some(ANTIGRAVITY_DEFAULT_MODEL.into());
            row.effort
                .get_or_insert_with(|| ANTIGRAVITY_DEFAULT_EFFORT.into());
            choices
                .catalog
                .preview_antigravity_selection(&mut row.model, &mut row.effort);
        }
        Some(row)
    }

    pub(super) fn open(&mut self) {
        let Some((i, col)) = self.focus else { return };
        if !self.active(i, col) {
            return;
        }
        if col == 0 {
            self.cycle_refactor();
            return;
        }
        let Some(row) = self.displayed(i) else {
            return;
        };
        let choices = self.choices.as_ref().unwrap();
        let h = row.harness;
        let (entries, current) = match col {
            1 => (
                choices
                    .providers_for(&row.step)
                    .iter()
                    .map(|v| PickerEntry {
                        value: v.harness_id().into(),
                        label: v.display_name().into(),
                    })
                    .collect(),
                h.harness_id().to_owned(),
            ),
            2 => (
                model_picker_entries(
                    &choices.catalog,
                    h,
                    row.role,
                    choices
                        .saved
                        .iter()
                        .filter(|(kind, _)| *kind == h)
                        .map(|(_, m)| m.clone()),
                ),
                row.model.unwrap_or_default(),
            ),
            3 => (
                effort_picker_entries(
                    &choices.catalog,
                    h,
                    row.model.as_deref(),
                    row.effort.as_deref(),
                ),
                effort_picker_value(h, row.effort.as_deref()),
            ),
            _ => {
                self.changes.retain(|c| c.selection.step != row.step);
                self.focus = Some((i, 1));
                self.reveal_focus = true;
                return;
            }
        };
        let selected = entries.iter().position(|e| e.value == current).unwrap_or(0);
        self.picker = Some(Picker {
            entries,
            selected,
            query: String::new(),
            hits: vec![],
        });
    }

    fn commit(&mut self) {
        let Some(p) = &self.picker else { return };
        let Some(value) = p.matches().get(p.selected).map(|e| e.value.clone()) else {
            return;
        };
        self.picker = None;
        let Some((i, col)) = self.focus else { return };
        let Some(mut row) = self.displayed(i) else {
            return;
        };
        let choices = self.choices.as_ref().unwrap();
        let mut pinned = self
            .change(&row.step)
            .map_or(row.step == "implement" && choices.pinned, |c| c.pinned);
        match col {
            1 => {
                let Some(default) = choices
                    .defaults
                    .iter()
                    .find(|s| s.step == row.step && s.harness.harness_id() == value)
                else {
                    return;
                };
                if default.harness == row.harness {
                    return;
                }
                row = default.clone();
                pinned = false;
            }
            2 => {
                let automatic = value.is_empty();
                row.model = (!automatic).then_some(value);
                if automatic && row.effort.is_some() {
                    row.effort = None;
                    pinned = false;
                }
                let levels = choices.efforts(&row);
                if row
                    .effort
                    .as_ref()
                    .is_some_and(|e| !levels.iter().any(|v| v.eq_ignore_ascii_case(e)))
                {
                    row.effort = choices
                        .catalog
                        .selectable_models_for_harness(row.harness, row.role)
                        .into_iter()
                        .find(|m| Some(&m.value) == row.model.as_ref())
                        .and_then(|m| m.default_effort)
                        .filter(|e| levels.contains(e));
                    if row.effort.is_none() && row.harness == HarnessKind::Codex {
                        let preferred = choices
                            .defaults
                            .iter()
                            .find(|s| s.step == row.step && s.harness == row.harness)
                            .and_then(|s| s.effort.as_deref())
                            .or_else(|| {
                                choices
                                    .defaults
                                    .iter()
                                    .find(|s| s.step == row.step)
                                    .and_then(|s| s.role)
                                    .map(crate::harness_config::codex_default_effort_for_role)
                            })
                            .unwrap_or(crate::harness_catalog::DEFAULT_REASONING_EFFORT);
                        let default = choices
                            .catalog
                            .codex_default_effort_for_model(row.model.as_deref(), preferred);
                        row.effort = levels
                            .iter()
                            .find(|e| e.eq_ignore_ascii_case(&default))
                            .or_else(|| levels.first())
                            .cloned();
                    }
                    pinned = false;
                }
            }
            _ => {
                row.effort = (!value.is_empty() && value != "default").then_some(value);
                pinned = true;
            }
        }
        self.changes.retain(|c| c.selection.step != row.step);
        self.changes.push(Change {
            selection: row,
            pinned,
        });
        self.reveal_focus = true;
    }

    pub(in crate::tui) fn model_picker_open(&self) -> bool {
        self.picker.is_some() && self.focus.is_some_and(|(_, column)| column == 2)
    }

    pub(in crate::tui) fn move_model_picker_selection(&mut self, delta: isize) -> bool {
        if !self.model_picker_open() {
            return false;
        }
        if let Some(p) = &mut self.picker {
            p.move_by(delta);
        }
        true
    }

    pub(in crate::tui) fn filter(&mut self, text: &str) -> bool {
        let Some(p) = &mut self.picker else {
            return false;
        };
        p.query.extend(text.chars().filter(|c| !c.is_control()));
        p.selected = 0;
        p.hits.clear();
        true
    }

    pub(super) fn picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(p) = &mut self.picker else {
            return false;
        };
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Enter => self.commit(),
            KeyCode::Up => p.move_by(-1),
            KeyCode::Down => p.move_by(1),
            KeyCode::Home => p.selected = 0,
            KeyCode::End => p.move_by(isize::MAX),
            KeyCode::Backspace => {
                p.query.pop();
                self.filter("");
            }
            KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => {
                self.filter(&c.to_string());
            }
            _ => {}
        }
        true
    }

    pub(super) fn mouse(&mut self, x: u16, y: u16, delta: Option<isize>) -> bool {
        if let Some(p) = &mut self.picker {
            if let Some(delta) = delta {
                p.move_by(delta);
            } else if let Some(&(_, i)) = p.hits.iter().find(|(a, _)| point_in_rect(x, y, *a)) {
                p.selected = i;
                self.commit();
            } else {
                self.picker = None;
            }
            return true;
        }
        if delta.is_none() {
            self.press = self
                .hits
                .iter()
                .find(|(a, _)| point_in_rect(x, y, *a))
                .map(|&(_, c)| (x, y, c));
        }
        false
    }

    fn picker_anchor(&self) -> Option<Rect> {
        let focus = self.focus?;
        let mut rects = self
            .hits
            .iter()
            .filter(|(_, control)| *control == focus)
            .map(|(rect, _)| *rect);
        let first = rects.next()?;
        let mut anchor = first;
        for rect in rects {
            let right = anchor.right().max(rect.right());
            let bottom = anchor.bottom().max(rect.bottom());
            anchor.x = anchor.x.min(rect.x);
            anchor.y = anchor.y.min(rect.y);
            anchor.width = right.saturating_sub(anchor.x);
            anchor.height = bottom.saturating_sub(anchor.y);
        }
        (anchor.width > 0 && anchor.height > 0).then_some(anchor)
    }

    pub(in crate::tui) fn render_picker(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> Option<ModelPickerHit> {
        let column = self.focus.map(|(_, column)| column);
        let anchor = self.picker_anchor();
        let Some(p) = &mut self.picker else {
            return None;
        };
        let count = p.matches().len();
        if count > 0 {
            p.selected = p.selected.min(count - 1);
        }
        let entries = p.matches();
        let title = model_execution::Forecast::HEADERS[column.unwrap_or(0)];
        let width_labels = p
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect::<Vec<_>>();
        let fixed_texts: &[&str] = if column == Some(2) {
            &["Type to filter", "No matches"]
        } else {
            &["No matches"]
        };
        let width = picker_width(&width_labels, &format!(" {title}   "), fixed_texts, 0);
        let height = entries.len().clamp(1, 10) as u16 + 2;
        let menu = anchored_picker_rect(anchor, width, height, 3, area);
        let inner = inner_panel_rect(menu);
        let capacity = usize::from(inner.height);
        let start = (p.selected + 1).saturating_sub(capacity);
        let visible_count = entries.len().saturating_sub(start).min(capacity);
        let mut block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {title}  {} ", p.query))
            .style(palette.text_style());
        let mut model_picker = None;
        if column == Some(2) {
            let above = start > 0 && !entries.is_empty();
            let below = start.saturating_add(visible_count) < entries.len();
            let state = if p.query.is_empty() {
                ModelPickerQueryState::Browse
            } else if entries.is_empty() {
                ModelPickerQueryState::NoMatch
            } else {
                ModelPickerQueryState::Filtered
            };
            let hint = ModelPickerHint {
                query: &p.query,
                state,
                editable: false,
                typing: false,
                above,
                below,
                ascii: icon_mode == IconMode::Ascii,
            };
            if let Some(line) = model_picker_bottom_title(hint, palette, menu.width) {
                block = block.title_bottom(line);
            }
            if menu.width > 0 && menu.height > 0 {
                model_picker = Some(ModelPickerHit {
                    kind: ModelPickerKind::PlanReviewModel,
                    area: menu,
                });
            }
        }
        clear_surface(frame, menu, palette);
        frame.render_widget(block, menu);
        let mut hits = vec![];
        if entries.is_empty() {
            frame.render_widget(Span::raw("No matches"), inner);
        }
        for (i, e) in entries.iter().enumerate().skip(start).take(capacity) {
            let rect = Rect::new(inner.x, inner.y + (i - start) as u16, inner.width, 1);
            let style = if i == p.selected {
                palette.selection_style()
            } else {
                palette.text_style()
            };
            frame.render_widget(Span::styled(e.label.as_str(), style), rect);
            hits.push((rect, i));
        }
        p.hits = hits;
        model_picker
    }
}

impl TuiApp {
    pub(in crate::tui) fn cancel_plan_press(&mut self) {
        if let Some(r) = self.plan_state_mut(false) {
            r.editor.press = None;
        }
    }

    pub(in crate::tui) fn release_plan_control(&mut self, x: u16, y: u16) {
        if let Some(r) = self.plan_state_mut(false)
            && let Some((px, py, c)) = r.editor.press.take()
            && (px, py) == (x, y)
            && r.editor
                .hits
                .iter()
                .any(|(a, v)| *v == c && point_in_rect(x, y, *a))
        {
            r.focus_rating = true;
            r.editor.focus = Some(c);
            r.editor.open();
            self.clear_dialog_body_selection();
        }
    }
}
