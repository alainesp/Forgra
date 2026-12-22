use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ModelPickerQueryState {
    Browse,
    Filtered,
    NoMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct ModelPickerHint<'a> {
    pub(in crate::tui) query: &'a str,
    pub(in crate::tui) state: ModelPickerQueryState,
    pub(in crate::tui) editable: bool,
    pub(in crate::tui) typing: bool,
    pub(in crate::tui) above: bool,
    pub(in crate::tui) below: bool,
    pub(in crate::tui) ascii: bool,
}

#[derive(Clone)]
struct HintPiece {
    text: String,
    accent: bool,
}

impl HintPiece {
    fn normal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            accent: false,
        }
    }

    fn accent(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            accent: true,
        }
    }
}

#[derive(Clone, Copy)]
enum HintContent<'a> {
    Browse,
    Filtered(&'a str),
    TypingPick,
    TypingNoMatch,
    NoMatchSelected,
    SelectionNoMatch,
}

impl<'a> ModelPickerHint<'a> {
    fn content(self) -> HintContent<'a> {
        match self.state {
            ModelPickerQueryState::Browse => HintContent::Browse,
            ModelPickerQueryState::Filtered if self.editable && self.typing => {
                HintContent::TypingPick
            }
            ModelPickerQueryState::Filtered => HintContent::Filtered(self.query.trim()),
            ModelPickerQueryState::NoMatch if !self.editable => HintContent::SelectionNoMatch,
            ModelPickerQueryState::NoMatch if self.typing => HintContent::TypingNoMatch,
            ModelPickerQueryState::NoMatch => HintContent::NoMatchSelected,
        }
    }
}

impl HintContent<'_> {
    fn has_scroll_segment(self) -> bool {
        matches!(self, Self::Browse | Self::Filtered(_))
    }

    fn arrows(self, above: bool, below: bool) -> (bool, bool) {
        match self {
            Self::TypingPick => (above, true),
            Self::SelectionNoMatch => (false, false),
            _ => (above, below),
        }
    }

    fn uses_overflow_for_scroll(self, above: bool, below: bool) -> bool {
        self.has_scroll_segment() && (above || below)
    }
}

pub(in crate::tui) fn picker_query_state_for_entries(
    entries: &[PickerEntry],
    query: &str,
    editable: bool,
) -> ModelPickerQueryState {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return ModelPickerQueryState::Browse;
    }
    if !editable {
        return if entries.is_empty() {
            ModelPickerQueryState::NoMatch
        } else {
            ModelPickerQueryState::Filtered
        };
    }
    if entries
        .iter()
        .any(|entry| entry.value.eq_ignore_ascii_case(trimmed))
    {
        return ModelPickerQueryState::Browse;
    }
    let lower = trimmed.to_lowercase();
    if entries.iter().any(|entry| {
        entry.value.to_lowercase().contains(&lower) || entry.label.to_lowercase().contains(&lower)
    }) {
        ModelPickerQueryState::Filtered
    } else {
        ModelPickerQueryState::NoMatch
    }
}

fn arrow_symbols(up: bool, down: bool, ascii: bool) -> String {
    let up_symbol = if ascii { "^" } else { "↑" };
    let down_symbol = if ascii { "v" } else { "↓" };
    match (up, down) {
        (true, true) => format!("{up_symbol}{down_symbol}"),
        (true, false) => up_symbol.to_owned(),
        (false, true) => down_symbol.to_owned(),
        (false, false) => String::new(),
    }
}

fn separator(ascii: bool) -> &'static str {
    if ascii { " | " } else { " · " }
}

fn total_width(arrows: &str, segments: &[Vec<HintPiece>], sep: &str) -> usize {
    let mut width: usize = 0;
    if !arrows.is_empty() {
        width = width.saturating_add(display_width(arrows));
        if !segments.is_empty() {
            width = width.saturating_add(1);
        }
    }
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            width = width.saturating_add(display_width(sep));
        }
        width = width.saturating_add(
            segment
                .iter()
                .map(|piece| display_width(&piece.text))
                .sum::<usize>(),
        );
    }
    width
}

fn styled_spans(
    arrows: &str,
    segments: Vec<Vec<HintPiece>>,
    palette: ThemePalette,
    sep: &str,
) -> Vec<Span<'static>> {
    let accent = Style::default().fg(palette.accent);
    let text = palette.text_style();
    let mut spans = Vec::new();
    if !arrows.is_empty() {
        spans.push(Span::styled(arrows.to_owned(), accent));
        if !segments.is_empty() {
            spans.push(Span::styled(" ".to_owned(), text));
        }
    }
    for (index, segment) in segments.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(sep.to_owned(), text));
        }
        for piece in segment {
            spans.push(Span::styled(
                piece.text,
                if piece.accent { accent } else { text },
            ));
        }
    }
    spans
}

fn try_segments(
    arrows: &str,
    segments: Vec<Vec<HintPiece>>,
    sep: &str,
    max_width: usize,
) -> Option<Vec<Vec<HintPiece>>> {
    (total_width(arrows, &segments, sep) <= max_width).then_some(segments)
}

fn filter_segment(query: &str) -> Vec<HintPiece> {
    vec![HintPiece::normal("Filter: "), HintPiece::normal(query)]
}

fn full_segments(
    content: HintContent<'_>,
    include_scroll: bool,
    short: bool,
) -> Vec<Vec<HintPiece>> {
    let scroll = || vec![vec![HintPiece::normal("Scroll")]];
    match content {
        HintContent::Browse => {
            let mut segments = if include_scroll { scroll() } else { Vec::new() };
            segments.push(vec![HintPiece::normal(if short {
                "Filter"
            } else {
                "Type to filter"
            })]);
            segments
        }
        HintContent::Filtered(query) => {
            let mut segments = if include_scroll { scroll() } else { Vec::new() };
            segments.push(filter_segment(query));
            segments
        }
        HintContent::TypingPick => {
            let mut segments = vec![vec![HintPiece::normal("Pick")]];
            segments.push(if short {
                vec![HintPiece::accent("Enter")]
            } else {
                vec![HintPiece::accent("Enter"), HintPiece::normal(" uses text")]
            });
            segments
        }
        HintContent::TypingNoMatch => {
            let mut segments = vec![vec![HintPiece::normal("No match")]];
            segments.push(if short {
                vec![HintPiece::accent("Enter")]
            } else {
                vec![HintPiece::accent("Enter"), HintPiece::normal(" uses text")]
            });
            segments
        }
        HintContent::NoMatchSelected | HintContent::SelectionNoMatch => {
            vec![vec![HintPiece::normal("No match")]]
        }
    }
}

pub(in crate::tui) fn model_picker_bottom_title(
    hint: ModelPickerHint<'_>,
    palette: ThemePalette,
    popup_width: u16,
) -> Option<Line<'static>> {
    let max_width = usize::from(popup_width.saturating_sub(2));
    if max_width == 0 {
        return None;
    }
    let content = hint.content();
    let (up, down) = content.arrows(hint.above, hint.below);
    let arrows = arrow_symbols(up, down, hint.ascii);
    let sep = separator(hint.ascii);

    let render = |segments: Vec<Vec<HintPiece>>| {
        let spans = styled_spans(&arrows, segments, palette, sep);
        Some(Line::from(spans).alignment(Alignment::Center))
    };

    let scroll = content.uses_overflow_for_scroll(hint.above, hint.below);

    // Full hint.
    let segments = full_segments(content, scroll, false);
    if let Some(segments) = try_segments(&arrows, segments, sep, max_width) {
        return render(segments);
    }

    // Remove `Scroll` before shortening any instruction.
    if scroll {
        let segments = full_segments(content, false, false);
        if let Some(segments) = try_segments(&arrows, segments, sep, max_width) {
            return render(segments);
        }
    }

    // Shorten instructions. Filter queries are truncated by display width rather
    // than letting a bordered title clip a key or eat a corner.
    match content {
        HintContent::Filtered(query) => {
            let prefix_width = if arrows.is_empty() {
                0
            } else {
                display_width(&arrows).saturating_add(1)
            };
            let label_width = display_width("Filter: ");
            let available_query =
                max_width.saturating_sub(prefix_width.saturating_add(label_width));
            if available_query > 0 && !query.is_empty() {
                let truncated = truncate_display_width(query, available_query);
                let segments = vec![filter_segment(&truncated)];
                if let Some(segments) = try_segments(&arrows, segments, sep, max_width) {
                    return render(segments);
                }
            }
            let segments = vec![vec![HintPiece::normal("Filter")]];
            if let Some(segments) = try_segments(&arrows, segments, sep, max_width) {
                return render(segments);
            }
        }
        _ => {
            let segments = full_segments(content, false, true);
            if let Some(segments) = try_segments(&arrows, segments, sep, max_width) {
                return render(segments);
            }
        }
    }

    // Last resort: keep just the directional arrows.
    if arrows.is_empty() {
        return None;
    }
    let arrow_text = if display_width(&arrows) <= max_width {
        arrows
    } else if max_width == 1 && up && down {
        if hint.ascii { "v" } else { "↓" }.to_owned()
    } else {
        return None;
    };
    let spans = styled_spans(&arrow_text, Vec::new(), palette, sep);
    Some(Line::from(spans).alignment(Alignment::Center))
}

pub(in crate::tui) fn model_picker_hint_row_contains(area: Rect, column: u16, row: u16) -> bool {
    area.width > 0
        && area.height > 0
        && row == area.y.saturating_add(area.height.saturating_sub(1))
        && column >= area.x
        && column < area.x.saturating_add(area.width)
}

pub(in crate::tui) fn move_optional_picker_index(
    current: Option<usize>,
    len: usize,
    delta: isize,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if delta == 0 {
        return current.map(|index| index.min(len - 1));
    }
    let next = match current {
        Some(index) => {
            let current = index.min(len - 1);
            if delta < 0 {
                current.saturating_sub(delta.unsigned_abs())
            } else {
                current
                    .saturating_add(usize::try_from(delta).unwrap_or(usize::MAX))
                    .min(len - 1)
            }
        }
        None if delta < 0 => len.saturating_sub(delta.unsigned_abs()),
        None => usize::try_from(delta)
            .unwrap_or(usize::MAX)
            .saturating_sub(1)
            .min(len - 1),
    };
    Some(next)
}

impl TuiApp {
    pub(in crate::tui) fn model_picker_hint_click_at(&self, column: u16, row: u16) -> bool {
        self.layout.model_picker.is_some_and(|hit| {
            self.model_picker_kind_open(hit.kind)
                && model_picker_hint_row_contains(hit.area, column, row)
        })
    }

    pub(in crate::tui) fn handle_model_picker_wheel(
        &mut self,
        column: u16,
        row: u16,
        delta: isize,
    ) -> bool {
        let hit = self
            .layout
            .model_picker
            .filter(|hit| self.model_picker_kind_open(hit.kind));
        if let Some(hit) = hit {
            if point_in_rect(column, row, hit.area) {
                self.move_model_picker_selection(hit.kind, delta.signum());
            }
            // A visible model picker owns the wheel so panes behind it do not scroll.
            return true;
        }
        self.active_model_picker_kind().is_some()
    }

    fn active_model_picker_kind(&self) -> Option<crate::tui::ModelPickerKind> {
        if self
            .user_question_state
            .as_ref()
            .and_then(|state| state.draft.review.as_ref())
            .and_then(|draft| draft.picker.as_ref())
            .is_some_and(|picker| picker.kind == ReviewControl::Model)
        {
            return Some(ModelPickerKind::ReworkModel);
        }
        if self
            .user_question_state
            .as_ref()
            .is_some_and(|state| state.draft.plan_reading.editor.model_picker_open())
        {
            return Some(ModelPickerKind::PlanReviewModel);
        }
        if let Some(SettingsPopover::Model { .. }) = &self.settings.popover {
            return Some(ModelPickerKind::SettingsModel);
        }
        match &self.composer.popover {
            Some(ComposerPopover::Model { .. }) => return Some(ModelPickerKind::ComposerModel),
            Some(ComposerPopover::WorkflowModel { .. }) => {
                return Some(ModelPickerKind::ComposerWorkflowModel);
            }
            _ => {}
        }
        None
    }

    fn model_picker_kind_open(&self, kind: ModelPickerKind) -> bool {
        match kind {
            ModelPickerKind::ComposerModel => {
                matches!(self.composer.popover, Some(ComposerPopover::Model { .. }))
            }
            ModelPickerKind::ComposerWorkflowModel => matches!(
                self.composer.popover,
                Some(ComposerPopover::WorkflowModel { .. })
            ),
            ModelPickerKind::SettingsModel => {
                matches!(self.settings.popover, Some(SettingsPopover::Model { .. }))
            }
            ModelPickerKind::PlanReviewModel => self
                .user_question_state
                .as_ref()
                .is_some_and(|state| state.draft.plan_reading.editor.model_picker_open()),
            ModelPickerKind::ReworkModel => self
                .user_question_state
                .as_ref()
                .and_then(|state| state.draft.review.as_ref())
                .and_then(|draft| draft.picker.as_ref())
                .is_some_and(|picker| picker.kind == ReviewControl::Model),
        }
    }

    fn move_model_picker_selection(&mut self, kind: ModelPickerKind, delta: isize) {
        if delta == 0 {
            return;
        }
        match kind {
            ModelPickerKind::ComposerModel => {
                let Some(ComposerPopover::Model { value, .. }) = self.composer.popover.clone()
                else {
                    return;
                };
                let len = self.composer_model_entries_for_query(&value).len();
                if let Some(ComposerPopover::Model {
                    selected_preset, ..
                }) = self.composer.popover.as_mut()
                {
                    *selected_preset = move_optional_picker_index(*selected_preset, len, delta);
                }
            }
            ModelPickerKind::ComposerWorkflowModel => {
                let Some(ComposerPopover::WorkflowModel { step_id, value, .. }) =
                    self.composer.popover.clone()
                else {
                    return;
                };
                let workflow_id = self.composer.workflow_id.clone();
                let len = self
                    .composer_workflow_step(&step_id)
                    .map(|step| {
                        self.workflow_model_entries_for_query(&workflow_id, &step, &value)
                            .len()
                    })
                    .unwrap_or(0);
                if let Some(ComposerPopover::WorkflowModel { selected_entry, .. }) =
                    self.composer.popover.as_mut()
                {
                    *selected_entry = move_optional_picker_index(*selected_entry, len, delta);
                }
            }
            ModelPickerKind::SettingsModel => {
                let role = self.selected_settings_role();
                let Some(SettingsPopover::Model { value, .. }) = self.settings.popover.clone()
                else {
                    return;
                };
                let len = self.settings_model_entries_for_query(role, &value).len();
                if let Some(SettingsPopover::Model { selected_entry, .. }) =
                    self.settings.popover.as_mut()
                {
                    *selected_entry = move_optional_picker_index(*selected_entry, len, delta);
                }
            }
            ModelPickerKind::PlanReviewModel => {
                if let Some(state) = self.user_question_state.as_mut() {
                    state
                        .draft
                        .plan_reading
                        .editor
                        .move_model_picker_selection(delta);
                }
            }
            ModelPickerKind::ReworkModel => {
                if let Some(draft) = self
                    .user_question_state
                    .as_mut()
                    .and_then(|state| state.draft.review.as_mut())
                {
                    draft.move_model_picker_selection(delta);
                }
            }
        }
    }
}
