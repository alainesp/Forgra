use super::*;

use crate::artifacts::Difficulty;

pub(in crate::tui) const PAIRED_MIN_USABLE_WIDTH: u16 = 80;

const SCORE_COLUMN_WIDTH: u16 = 5;
const ROLE_COLUMN_WIDTH: u16 = 9;
const PAIRED_BASE_WIDTH: u16 = 73;
const PAIRED_BASE_FIELD_WIDTHS: [u16; 5] = [5, 8, 6, 4, 5];
const STACKED_BASE_WIDTH: u16 = 48;
const STACKED_BASE_FIELD_WIDTHS: [u16; 5] = [5, 8, 6, 4, 5];
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) struct SettingsColumnRect {
    pub(in crate::tui) x: u16,
    pub(in crate::tui) width: u16,
}

impl SettingsColumnRect {
    const fn new(x: u16, width: u16) -> Self {
        Self { x, width }
    }

    pub(in crate::tui) fn rect(self, inner: Rect, y: u16) -> Rect {
        Rect {
            x: inner.x.saturating_add(self.x),
            y,
            width: self.width.min(inner.width.saturating_sub(self.x)),
            height: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsGroupRequirements {
    pub(in crate::tui) general: [usize; 4],
    pub(in crate::tui) implement: [usize; 4],
    pub(in crate::tui) review: [usize; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsGeneralColumns {
    pub(in crate::tui) cells: [SettingsColumnRect; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsPairedColumns {
    pub(in crate::tui) score: SettingsColumnRect,
    pub(in crate::tui) implement: [SettingsColumnRect; 5],
    pub(in crate::tui) review: [SettingsColumnRect; 5],
    pub(in crate::tui) divider_x: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsStackedColumns {
    pub(in crate::tui) score: SettingsColumnRect,
    pub(in crate::tui) role: SettingsColumnRect,
    pub(in crate::tui) fields: [SettingsColumnRect; 5],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsTableRow {
    GeneralHeader,
    GeneralRole {
        role_index: usize,
    },
    GeneralDivider,
    DifficultyHeaderTop,
    DifficultyHeaderFields,
    DifficultyPair {
        difficulty: Difficulty,
        implement_index: usize,
        review_index: usize,
    },
    DifficultyStacked {
        difficulty: Difficulty,
        role_index: usize,
        side: PlanDifficultySide,
        show_difficulty: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsCellLayout {
    pub(in crate::tui) role_index: usize,
    pub(in crate::tui) column: SettingsColumn,
    pub(in crate::tui) area: Rect,
    pub(in crate::tui) width: u16,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SettingsTableFrame {
    pub(in crate::tui) mode: SettingsLayoutMode,
    pub(in crate::tui) general_area: Rect,
    pub(in crate::tui) difficulty_area: Rect,
    pub(in crate::tui) preference_area: Rect,
    pub(in crate::tui) general_inner: Rect,
    pub(in crate::tui) difficulty_inner: Rect,
    pub(in crate::tui) general: SettingsGeneralColumns,
    pub(in crate::tui) paired: Option<SettingsPairedColumns>,
    pub(in crate::tui) stacked: Option<SettingsStackedColumns>,
    pub(in crate::tui) general_rows: Vec<SettingsTableRow>,
    pub(in crate::tui) difficulty_rows: Vec<SettingsTableRow>,
    pub(in crate::tui) cells: Vec<SettingsCellLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSelectedPanel {
    General,
    Difficulty,
    Preferences,
}

impl SettingsSelectedPanel {
    const fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::Difficulty => 1,
            Self::Preferences => 2,
        }
    }
}

fn selected_settings_panel(selection: SettingsSelection) -> SettingsSelectedPanel {
    match selection {
        SettingsSelection::Role(role_index) => {
            if settings_general_role_index(role_index).is_some() {
                SettingsSelectedPanel::General
            } else if settings_role_position(role_index).is_some() {
                SettingsSelectedPanel::Difficulty
            } else {
                SettingsSelectedPanel::General
            }
        }
        SettingsSelection::Action(_) => SettingsSelectedPanel::Preferences,
    }
}

pub(in crate::tui) fn settings_layout_mode(usable_width: u16) -> SettingsLayoutMode {
    if usable_width >= PAIRED_MIN_USABLE_WIDTH {
        SettingsLayoutMode::Paired
    } else {
        SettingsLayoutMode::Stacked
    }
}

fn settings_role_index(role: HarnessRole) -> usize {
    settings_roles()
        .iter()
        .position(|info| info.role == role)
        .expect("role is listed in Settings")
}

pub(in crate::tui) fn settings_general_role_indices() -> Vec<usize> {
    GENERAL_ROLE_GROUPS
        .iter()
        .flat_map(|group| group.iter().copied())
        .map(settings_role_index)
        .collect()
}

pub(in crate::tui) fn settings_first_general_role_index() -> usize {
    settings_general_role_indices()
        .into_iter()
        .next()
        .expect("Settings General has roles")
}

fn settings_general_visual_rows() -> Vec<SettingsTableRow> {
    let mut rows = Vec::new();
    for (group_index, group) in GENERAL_ROLE_GROUPS.iter().enumerate() {
        if group_index > 0 {
            rows.push(SettingsTableRow::GeneralDivider);
        }
        rows.extend(
            group
                .iter()
                .copied()
                .map(|role| SettingsTableRow::GeneralRole {
                    role_index: settings_role_index(role),
                }),
        );
    }
    rows
}

pub(in crate::tui) fn settings_difficulty_role_indices(difficulty: Difficulty) -> (usize, usize) {
    let rank = Difficulty::DESCENDING
        .iter()
        .position(|candidate| *candidate == difficulty)
        .expect("difficulty rank");
    let resolve = |family: [HarnessRole; 4]| {
        let role = family[rank];
        settings_roles()
            .iter()
            .position(|info| info.role == role)
            .expect("difficulty role is listed in Settings")
    };
    let implement = resolve(crate::harness_config::DIFFICULTY_ROLES[0].1);
    let review = resolve(crate::harness_config::DIFFICULTY_ROLES[1].1);
    (implement, review)
}

pub(in crate::tui) fn settings_difficulty_role_index(
    difficulty: Difficulty,
    side: PlanDifficultySide,
) -> usize {
    let (implement, review) = settings_difficulty_role_indices(difficulty);
    match side {
        PlanDifficultySide::Implement => implement,
        PlanDifficultySide::Review => review,
    }
}

pub(in crate::tui) fn settings_role_position(
    role_index: usize,
) -> Option<(Difficulty, PlanDifficultySide)> {
    settings_roles().get(role_index)?;
    for difficulty in Difficulty::DESCENDING {
        let (implement, review) = settings_difficulty_role_indices(difficulty);
        if role_index == implement {
            return Some((difficulty, PlanDifficultySide::Implement));
        }
        if role_index == review {
            return Some((difficulty, PlanDifficultySide::Review));
        }
    }
    None
}

pub(in crate::tui) fn settings_difficulty_rank(difficulty: Difficulty) -> usize {
    Difficulty::DESCENDING
        .iter()
        .position(|candidate| *candidate == difficulty)
        .expect("difficulty rank")
}

pub(in crate::tui) fn settings_general_role_index(role_index: usize) -> Option<usize> {
    settings_general_role_indices()
        .iter()
        .position(|index| *index == role_index)
}

fn settings_general_columns(width: u16) -> SettingsGeneralColumns {
    let rects = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(1)
        .constraints(settings_table_columns(width))
        .split(Rect::new(0, 0, width, 1));
    let mut cells = [SettingsColumnRect::default(); 6];
    for (target, rect) in cells.iter_mut().zip(rects.iter()) {
        *target = SettingsColumnRect::new(rect.x, rect.width);
    }
    SettingsGeneralColumns { cells }
}

fn grow_paired_column(
    widths: &mut [u16; 5],
    column: usize,
    target: u16,
    remaining: &mut u16,
    stopped: &mut bool,
) {
    if *stopped {
        return;
    }
    if widths[column] >= target || *remaining < 2 {
        *stopped = true;
        return;
    }
    widths[column] += 1;
    *remaining -= 2;
}

fn grow_stacked_column(widths: &mut [u16], column: usize, target: u16, remaining: &mut u16) {
    if *remaining == 0 || widths[column] >= target {
        return;
    }
    widths[column] += 1;
    *remaining -= 1;
}

fn grow_stacked_profile_columns(widths: &mut [u16], remaining: &mut u16) {
    // Indices are relative to the first profile column: Harness, Model,
    // Effort, Speed and Approval.
    for (column, target, steps) in [
        (0usize, 7u16, 2u16),
        (3, 5, 1),
        (4, 8, 3),
        (0, 11, 4),
        (3, 9, 4),
    ] {
        for _ in 0..steps {
            grow_stacked_column(widths, column, target, remaining);
        }
    }
    let mut prefer_model = true;
    while *remaining > 0 {
        if prefer_model || widths[4] >= 21 {
            widths[1] += 1;
        } else {
            widths[4] += 1;
        }
        *remaining -= 1;
        if widths[4] >= 21 {
            prefer_model = true;
        } else {
            prefer_model = !prefer_model;
        }
    }
}

fn compact_settings_columns(columns: &mut [SettingsColumnRect], requirements: [usize; 4]) {
    debug_assert_eq!(columns.len(), requirements.len());
    let requirements = requirements.map(|width| u16::try_from(width).unwrap_or(u16::MAX));

    // The pool is bounded by the original group span. Leave any surplus after Approval.
    let mut reclaimed = 0;
    for (column, required) in columns.iter_mut().zip(requirements) {
        reclaimed += column.width.saturating_sub(required);
        column.width = column.width.min(required);
    }

    for (column, required) in columns.iter_mut().zip(requirements) {
        let extra = (required - column.width).min(reclaimed);
        reclaimed -= extra;
        column.width += extra;
    }

    // At wide widths, spend any remaining reclaimed space widening gaps to
    // two columns, left to right starting with the gap after Harness. The
    // pool is bounded by the original group span, so any surplus beyond the
    // four gaps stays blank after Approval and divider padding is preserved.
    let mut x = columns[0].x;
    for column in columns.iter_mut() {
        if reclaimed > 0 {
            x = x.saturating_add(1);
            reclaimed -= 1;
        }
        column.x = x;
        x = x.saturating_add(column.width).saturating_add(1);
    }
}

fn paired_columns(width: u16) -> SettingsPairedColumns {
    // Compact 73-column layout:
    // Score(5) Harn.(5) Model(8) Effort(6) Spd(4) Appr.(5) │ ...
    let mut widths = PAIRED_BASE_FIELD_WIDTHS;
    let mut remaining = width.saturating_sub(PAIRED_BASE_WIDTH);
    let mut stopped = false;
    // Grow monotonically as width increases: restore full field headers and
    // compact value labels, then expand the Model columns and approvals.
    for _ in 0..2 {
        grow_paired_column(&mut widths, 0, 7, &mut remaining, &mut stopped);
    }
    grow_paired_column(&mut widths, 3, 5, &mut remaining, &mut stopped);
    for _ in 0..3 {
        grow_paired_column(&mut widths, 4, 8, &mut remaining, &mut stopped);
    }
    for _ in 0..4 {
        grow_paired_column(&mut widths, 0, 11, &mut remaining, &mut stopped);
    }
    for _ in 0..4 {
        grow_paired_column(&mut widths, 3, 9, &mut remaining, &mut stopped);
    }
    for _ in 0..4 {
        grow_paired_column(&mut widths, 4, 12, &mut remaining, &mut stopped);
    }
    let mut prefer_model = true;
    while !stopped && remaining >= 2 {
        if prefer_model || widths[4] >= 21 {
            widths[1] += 1;
        } else {
            widths[4] += 1;
        }
        remaining -= 2;
        if widths[4] >= 21 {
            prefer_model = true;
        } else {
            prefer_model = !prefer_model;
        }
    }

    let score = SettingsColumnRect::new(0, SCORE_COLUMN_WIDTH);
    let mut x = score.x.saturating_add(score.width).saturating_add(1);
    let mut implement = [SettingsColumnRect::default(); 5];
    for (index, rect) in implement.iter_mut().enumerate() {
        *rect = SettingsColumnRect::new(x, widths[index]);
        x = x.saturating_add(widths[index]).saturating_add(1);
    }
    // x points one column beyond the last cell's gap.
    let divider_x = x;
    let mut review = [SettingsColumnRect::default(); 5];
    let mut review_x = divider_x.saturating_add(2);
    for (index, rect) in review.iter_mut().enumerate() {
        *rect = SettingsColumnRect::new(review_x, widths[index]);
        review_x = review_x.saturating_add(widths[index]).saturating_add(1);
    }
    SettingsPairedColumns {
        score,
        implement,
        review,
        divider_x,
    }
}

fn fit_stacked_widths(width: u16) -> ([u16; 7], u16) {
    const GAP: u16 = 1;
    let mut widths = [
        SCORE_COLUMN_WIDTH,
        ROLE_COLUMN_WIDTH,
        STACKED_BASE_FIELD_WIDTHS[0],
        STACKED_BASE_FIELD_WIDTHS[1],
        STACKED_BASE_FIELD_WIDTHS[2],
        STACKED_BASE_FIELD_WIDTHS[3],
        STACKED_BASE_FIELD_WIDTHS[4],
    ];
    let mut remaining = width.saturating_sub(STACKED_BASE_WIDTH);
    let mut profile = [widths[2], widths[3], widths[4], widths[5], widths[6]];
    grow_stacked_profile_columns(&mut profile, &mut remaining);
    widths[2..].copy_from_slice(&profile);
    let gaps = 6u16;
    let available = width.saturating_sub(gaps);
    let mut total: u16 = widths.iter().sum();
    while total > available {
        let mut widest = 0usize;
        for index in 1..widths.len() {
            if widths[index] > widths[widest] {
                widest = index;
            }
        }
        if widths[widest] == 0 {
            break;
        }
        widths[widest] -= 1;
        total -= 1;
    }
    (widths, GAP)
}

fn stacked_columns(width: u16) -> SettingsStackedColumns {
    let (widths, gap) = fit_stacked_widths(width);
    let mut x = 0u16;
    let mut rects = [SettingsColumnRect::default(); 7];
    for (rect, width) in rects.iter_mut().zip(widths) {
        *rect = SettingsColumnRect::new(x, width);
        x = x.saturating_add(width).saturating_add(gap);
    }
    let fields = [rects[2], rects[3], rects[4], rects[5], rects[6]];
    SettingsStackedColumns {
        score: rects[0],
        role: rects[1],
        fields,
    }
}

fn difficulty_header_count(mode: SettingsLayoutMode) -> usize {
    match mode {
        SettingsLayoutMode::Paired => 2,
        SettingsLayoutMode::Stacked => 1,
    }
}

fn difficulty_data_rows(mode: SettingsLayoutMode) -> usize {
    match mode {
        SettingsLayoutMode::Paired => Difficulty::DESCENDING.len(),
        SettingsLayoutMode::Stacked => Difficulty::DESCENDING.len() * 2,
    }
}

fn general_panel_want_height() -> u16 {
    (settings_general_visual_rows().len() as u16).saturating_add(3)
}

fn difficulty_panel_want_height(mode: SettingsLayoutMode) -> u16 {
    (difficulty_header_count(mode) + difficulty_data_rows(mode) + 2) as u16
}

fn preferences_panel_want_height() -> u16 {
    (PREFERENCES.len() as u16).saturating_add(2)
}

fn general_panel_min_height() -> u16 {
    // Borders, the pinned header and one visible role row.
    4u16.min(general_panel_want_height())
}

fn difficulty_panel_min_height(mode: SettingsLayoutMode) -> u16 {
    (difficulty_header_count(mode) + 1 + 2) as u16
}

fn preferences_panel_min_height() -> u16 {
    // Borders, the first group heading and its first control.
    if PREFERENCES.is_empty() { 2 } else { 4 }
}

fn allocate_panel_heights(
    total_height: u16,
    selection: SettingsSelection,
    mode: SettingsLayoutMode,
) -> [u16; 3] {
    let wants = [
        general_panel_want_height(),
        difficulty_panel_want_height(mode),
        preferences_panel_want_height(),
    ];
    let mins = [
        general_panel_min_height(),
        difficulty_panel_min_height(mode),
        preferences_panel_min_height(),
    ];
    let selected = selected_settings_panel(selection).index();
    let mut heights = [0u16; 3];
    if total_height == 0 {
        return heights;
    }
    let mins_sum: u16 = mins.iter().sum();
    if total_height >= mins_sum {
        heights[..3].copy_from_slice(&mins);
        let mut remaining = total_height - mins_sum;
        let selected_growth = wants[selected]
            .saturating_sub(mins[selected])
            .min(remaining);
        heights[selected] += selected_growth;
        remaining -= selected_growth;
        for index in 0..3 {
            if index == selected || remaining == 0 {
                continue;
            }
            let growth = wants[index].saturating_sub(mins[index]).min(remaining);
            heights[index] += growth;
            remaining -= growth;
        }
        // Panels are capped at their natural content heights; any surplus
        // height stays unallocated below Preferences.
        return heights;
    }

    // Extremely short terminals: keep the selected panel usable first, then
    // give neighboring panels whatever room remains.
    let mut remaining = total_height;
    let selected_height = wants[selected].min(remaining);
    heights[selected] = selected_height;
    remaining -= selected_height;
    for index in 0..3 {
        if index == selected || remaining == 0 {
            continue;
        }
        let growth = mins[index].min(remaining);
        heights[index] += growth;
        remaining -= growth;
    }
    heights
}

fn general_scroll_start(capacity: usize, selection: SettingsSelection) -> usize {
    let visual_rows = settings_general_visual_rows();
    let total_rows = visual_rows.len();
    if capacity >= total_rows {
        return 0;
    }
    let selected = match selection {
        SettingsSelection::Role(role_index) => visual_rows.iter().position(|row| {
            matches!(
                *row,
                SettingsTableRow::GeneralRole {
                    role_index: candidate
                } if candidate == role_index
            )
        }),
        SettingsSelection::Action(_) => None,
    };
    selected
        .map(|position| {
            (position + 1)
                .saturating_sub(capacity)
                .min(total_rows.saturating_sub(capacity))
        })
        .unwrap_or(0)
}

fn difficulty_scroll_start(
    capacity: usize,
    selection: SettingsSelection,
    mode: SettingsLayoutMode,
) -> usize {
    let data_rows = difficulty_data_rows(mode);
    if capacity >= data_rows {
        return 0;
    }
    let selected = match selection {
        SettingsSelection::Role(role_index) => {
            settings_role_position(role_index).map(|(difficulty, side)| match mode {
                SettingsLayoutMode::Paired => settings_difficulty_rank(difficulty),
                SettingsLayoutMode::Stacked => {
                    settings_difficulty_rank(difficulty) * 2 + side.index()
                }
            })
        }
        SettingsSelection::Action(_) => None,
    };
    selected
        .map(|position| {
            (position + 1)
                .saturating_sub(capacity)
                .min(data_rows.saturating_sub(capacity))
        })
        .unwrap_or(0)
}

fn general_rows(inner: Rect, selection: SettingsSelection) -> Vec<SettingsTableRow> {
    if inner.height == 0 {
        return Vec::new();
    }
    let mut rows = vec![SettingsTableRow::GeneralHeader];
    let capacity = usize::from(inner.height.saturating_sub(1));
    let visual_rows = settings_general_visual_rows();
    let start = general_scroll_start(capacity, selection);
    rows.extend(visual_rows.into_iter().skip(start).take(capacity));
    rows
}

fn difficulty_rows(
    inner: Rect,
    selection: SettingsSelection,
    mode: SettingsLayoutMode,
) -> Vec<SettingsTableRow> {
    if inner.height == 0 {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let header_count = difficulty_header_count(mode);
    let visible_headers = header_count.min(usize::from(inner.height));
    if visible_headers >= 1 {
        match mode {
            SettingsLayoutMode::Paired => rows.push(SettingsTableRow::DifficultyHeaderTop),
            SettingsLayoutMode::Stacked => rows.push(SettingsTableRow::DifficultyHeaderFields),
        }
    }
    if visible_headers >= 2 {
        rows.push(SettingsTableRow::DifficultyHeaderFields);
    }
    let capacity = usize::from(inner.height).saturating_sub(visible_headers);
    if capacity == 0 {
        return rows;
    }
    let start = difficulty_scroll_start(capacity, selection, mode);
    match mode {
        SettingsLayoutMode::Paired => {
            for difficulty in Difficulty::DESCENDING
                .into_iter()
                .skip(start)
                .take(capacity)
            {
                let (implement_index, review_index) = settings_difficulty_role_indices(difficulty);
                rows.push(SettingsTableRow::DifficultyPair {
                    difficulty,
                    implement_index,
                    review_index,
                });
            }
        }
        SettingsLayoutMode::Stacked => {
            for absolute in start..start.saturating_add(capacity) {
                let rank = absolute / 2;
                let Some(difficulty) = Difficulty::DESCENDING.get(rank).copied() else {
                    break;
                };
                let side = if absolute.is_multiple_of(2) {
                    PlanDifficultySide::Implement
                } else {
                    PlanDifficultySide::Review
                };
                let role_index = settings_difficulty_role_index(difficulty, side);
                let show_difficulty = side == PlanDifficultySide::Implement
                    || absolute == 0
                    || absolute.saturating_sub(1) < start;
                rows.push(SettingsTableRow::DifficultyStacked {
                    difficulty,
                    role_index,
                    side,
                    show_difficulty,
                });
            }
        }
    }
    rows
}

impl SettingsTableFrame {
    pub(in crate::tui) fn compute(
        content: Rect,
        selection: SettingsSelection,
        requirements: Option<SettingsGroupRequirements>,
    ) -> Self {
        let usable_width = content.width.saturating_sub(2);
        let mode = settings_layout_mode(usable_width);
        let mut general = settings_general_columns(usable_width);
        let mut paired = (mode == SettingsLayoutMode::Paired).then(|| paired_columns(usable_width));
        let stacked = (mode == SettingsLayoutMode::Stacked).then(|| stacked_columns(usable_width));
        if let Some(requirements) = requirements {
            compact_settings_columns(&mut general.cells[2..], requirements.general);
            if let Some(columns) = paired.as_mut() {
                compact_settings_columns(&mut columns.implement[1..], requirements.implement);
                compact_settings_columns(&mut columns.review[1..], requirements.review);
            }
        }
        let heights = allocate_panel_heights(content.height, selection, mode);
        let mut y = content.y;
        let general_area = Rect {
            x: content.x,
            y,
            width: content.width,
            height: heights[0],
        };
        y = y.saturating_add(heights[0]);
        let difficulty_area = Rect {
            x: content.x,
            y,
            width: content.width,
            height: heights[1],
        };
        y = y.saturating_add(heights[1]);
        let preference_area = Rect {
            x: content.x,
            y,
            width: content.width,
            height: heights[2],
        };
        let general_inner = inner_panel_rect(general_area);
        let difficulty_inner = inner_panel_rect(difficulty_area);
        let rows_general = general_rows(general_inner, selection);
        let rows_difficulty = difficulty_rows(difficulty_inner, selection, mode);

        let mut cells = Vec::new();
        for (offset, row) in rows_general.iter().copied().enumerate() {
            let y = general_inner.y.saturating_add(offset as u16);
            if let SettingsTableRow::GeneralRole { role_index } = row {
                for (column, rect) in [
                    (SettingsColumn::Harness, general.cells[1]),
                    (SettingsColumn::Model, general.cells[2]),
                    (SettingsColumn::Effort, general.cells[3]),
                    (SettingsColumn::Speed, general.cells[4]),
                    (SettingsColumn::Approval, general.cells[5]),
                ] {
                    if rect.width > 0 && rect.x < general_inner.width {
                        let area = rect.rect(general_inner, y);
                        if area.width > 0 {
                            cells.push(SettingsCellLayout {
                                role_index,
                                column,
                                area,
                                width: area.width,
                            });
                        }
                    }
                }
            }
        }
        for (offset, row) in rows_difficulty.iter().copied().enumerate() {
            let y = difficulty_inner.y.saturating_add(offset as u16);
            match row {
                SettingsTableRow::DifficultyPair {
                    implement_index,
                    review_index,
                    ..
                } => {
                    if let Some(columns) = paired {
                        for (side_index, role_index) in
                            [implement_index, review_index].into_iter().enumerate()
                        {
                            let side_columns = if side_index == 0 {
                                columns.implement
                            } else {
                                columns.review
                            };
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
                                let rect = side_columns[index];
                                if rect.width > 0 && rect.x < difficulty_inner.width {
                                    let area = rect.rect(difficulty_inner, y);
                                    if area.width > 0 {
                                        cells.push(SettingsCellLayout {
                                            role_index,
                                            column,
                                            area,
                                            width: area.width,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                SettingsTableRow::DifficultyStacked { role_index, .. } => {
                    if let Some(columns) = stacked {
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
                            let rect = columns.fields[index];
                            if rect.width > 0 && rect.x < difficulty_inner.width {
                                let area = rect.rect(difficulty_inner, y);
                                if area.width > 0 {
                                    cells.push(SettingsCellLayout {
                                        role_index,
                                        column,
                                        area,
                                        width: area.width,
                                    });
                                }
                            }
                        }
                    }
                }
                SettingsTableRow::GeneralHeader
                | SettingsTableRow::GeneralRole { .. }
                | SettingsTableRow::GeneralDivider
                | SettingsTableRow::DifficultyHeaderTop
                | SettingsTableRow::DifficultyHeaderFields => {}
            }
        }

        Self {
            mode,
            general_area,
            difficulty_area,
            preference_area,
            general_inner,
            difficulty_inner,
            general,
            paired,
            stacked,
            general_rows: rows_general,
            difficulty_rows: rows_difficulty,
            cells,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects(origin: u16, widths: [u16; 4]) -> [SettingsColumnRect; 4] {
        let mut x = origin;
        widths.map(|width| {
            let rect = SettingsColumnRect::new(x, width);
            x = x.saturating_add(width).saturating_add(1);
            rect
        })
    }

    #[test]
    fn compact_settings_columns_reclaims_and_redistributes_in_column_order() {
        let mut columns = rects(25, [8, 6, 9, 9]);
        compact_settings_columns(&mut columns, [10, 9, 5, 12]);
        assert_eq!(columns.map(|column| column.width), [10, 8, 5, 9]);
        assert_eq!(
            columns.map(|column| column.x),
            [25, 36, 45, 51],
            "origin stays fixed and gaps remain one column because Approval is still short"
        );
    }

    #[test]
    fn compact_settings_columns_keeps_existing_widths_without_reclaimable_padding() {
        let baseline = rects(25, [8, 6, 9, 9]);
        let mut columns = baseline;
        compact_settings_columns(&mut columns, [10, 10, 10, 10]);
        assert_eq!(columns, baseline);
    }

    #[test]
    fn compact_settings_columns_uses_requirements_when_they_all_fit() {
        let mut columns = rects(25, [8, 6, 9, 9]);
        compact_settings_columns(&mut columns, [5, 6, 5, 8]);
        assert_eq!(columns.map(|column| column.width), [5, 6, 5, 8]);
        assert_eq!(
            columns.map(|column| column.x),
            [26, 33, 41, 48],
            "surplus reclaimed space widens every gap to two columns"
        );
    }

    #[test]
    fn compact_settings_columns_widens_gaps_left_to_right_from_spare_spaces() {
        // Gaps are Harness-Model, Model-Effort, Effort-Speed and
        // Speed-Approval. The first column starts at the original Model
        // position, so its offset is the widened Harness-Model gap.
        let cases: [([usize; 4], [u16; 4], [u16; 4]); 6] = [
            ([10, 10, 10, 10], [25, 36, 47, 58], [1, 1, 1, 1]),
            ([9, 10, 10, 10], [26, 36, 47, 58], [2, 1, 1, 1]),
            ([9, 9, 10, 10], [26, 37, 47, 58], [2, 2, 1, 1]),
            ([9, 9, 9, 10], [26, 37, 48, 58], [2, 2, 2, 1]),
            ([9, 9, 9, 9], [26, 37, 48, 59], [2, 2, 2, 2]),
            ([8, 9, 9, 9], [26, 36, 47, 58], [2, 2, 2, 2]),
        ];
        for (requirements, expected_x, expected_gaps) in cases {
            let mut columns = rects(25, [10, 10, 10, 10]);
            compact_settings_columns(&mut columns, requirements);
            assert_eq!(
                columns.map(|column| column.width),
                requirements.map(|width| width as u16),
                "widths fit their requirements before gaps widen: {requirements:?}"
            );
            assert_eq!(
                columns.map(|column| column.x),
                expected_x,
                "{requirements:?}"
            );
            let gaps = [
                columns[0].x - 24,
                columns[1].x - (columns[0].x + columns[0].width),
                columns[2].x - (columns[1].x + columns[1].width),
                columns[3].x - (columns[2].x + columns[2].width),
            ];
            assert_eq!(gaps, expected_gaps, "{requirements:?}");
            assert!(
                columns[3].x + columns[3].width <= 68,
                "Approval stays within the original group span: {requirements:?}"
            );
        }
    }

    #[test]
    fn compact_settings_columns_clamps_oversized_requirements_without_wrapping() {
        let baseline = rects(25, [8, 6, 9, 9]);
        let mut columns = baseline;
        compact_settings_columns(
            &mut columns,
            [usize::MAX, usize::MAX, usize::MAX, usize::MAX],
        );
        assert_eq!(columns, baseline);
    }

    #[test]
    fn compact_settings_columns_does_not_consume_extra_odd_paired_column() {
        let baseline = paired_columns(111);
        let mut implement = baseline.implement;
        compact_settings_columns(&mut implement[1..], [10, 6, 5, 12]);
        assert_eq!(implement.map(|column| column.width), [11, 10, 6, 5, 12]);
    }

    #[test]
    fn compact_settings_columns_preserves_fixed_geometry_across_widths() {
        for width in [110u16, 111, 120, 140, 200] {
            let baseline_general = settings_general_columns(width);
            let mut general = baseline_general;
            compact_settings_columns(&mut general.cells[2..], [18, 6, 9, 12]);
            assert_eq!(general.cells[..2], baseline_general.cells[..2]);
            for index in 2..6 {
                let previous = general.cells[index - 1];
                let gap = general.cells[index]
                    .x
                    .saturating_sub(previous.x.saturating_add(previous.width));
                assert!(
                    matches!(gap, 1 | 2),
                    "general gap before column {index} at usable {width}: {gap}"
                );
            }
            assert!(
                general.cells[5].x.saturating_add(general.cells[5].width)
                    <= baseline_general.cells[5]
                        .x
                        .saturating_add(baseline_general.cells[5].width),
                "general Approval stays within its original span at usable {width}"
            );

            let baseline_paired = paired_columns(width);
            let mut paired = baseline_paired;
            compact_settings_columns(&mut paired.implement[1..], [9, 6, 5, 12]);
            compact_settings_columns(&mut paired.review[1..], [5, 6, 8, 12]);
            assert_eq!(paired.score, baseline_paired.score);
            assert_eq!(paired.divider_x, baseline_paired.divider_x);
            assert_eq!(paired.implement[0], baseline_paired.implement[0]);
            assert_eq!(paired.review[0], baseline_paired.review[0]);
            for side in [&paired.implement, &paired.review] {
                for index in 1..5 {
                    let previous = side[index - 1];
                    let gap = side[index]
                        .x
                        .saturating_sub(previous.x.saturating_add(previous.width));
                    assert!(
                        matches!(gap, 1 | 2),
                        "paired gap before column {index} at usable {width}: {gap}"
                    );
                }
            }
            assert!(
                paired.implement[4]
                    .x
                    .saturating_add(paired.implement[4].width)
                    < paired.divider_x,
                "implement Approval keeps its divider padding at usable {width}"
            );
            assert!(
                paired.review[4].x.saturating_add(paired.review[4].width)
                    <= baseline_paired.review[4]
                        .x
                        .saturating_add(baseline_paired.review[4].width),
                "review Approval stays within its original span at usable {width}"
            );
        }
    }

    #[test]
    fn general_role_groups_exhaustively_partition_non_difficulty_roles_in_order() {
        assert_eq!(
            GENERAL_ROLE_GROUPS,
            [
                &[
                    HarnessRole::WorkflowPlan,
                    HarnessRole::Classification,
                    HarnessRole::Labeling,
                    HarnessRole::Replan,
                    HarnessRole::Refactor,
                ][..],
                &[
                    HarnessRole::WorkflowAsk,
                    HarnessRole::Explain,
                    HarnessRole::UiPreview,
                ][..],
                &[HarnessRole::Git, HarnessRole::ConflictResolution][..],
            ]
        );

        let flattened: Vec<HarnessRole> = GENERAL_ROLE_GROUPS
            .iter()
            .flat_map(|group| group.iter().copied())
            .collect();
        let expected_set: BTreeSet<HarnessRole> = HARNESS_ROLE_INFOS
            .iter()
            .filter(|info| crate::harness_config::role_difficulty(info.role).is_none())
            .map(|info| info.role)
            .collect();
        let actual_set: BTreeSet<HarnessRole> = flattened.iter().copied().collect();
        assert_eq!(
            flattened.len(),
            actual_set.len(),
            "GENERAL_ROLE_GROUPS must not contain duplicates"
        );
        assert_eq!(
            actual_set, expected_set,
            "GENERAL_ROLE_GROUPS must cover every non-difficulty role in HARNESS_ROLE_INFOS"
        );
        assert_eq!(
            settings_roles()[settings_first_general_role_index()].role,
            HarnessRole::WorkflowPlan
        );
    }

    #[test]
    fn general_panel_height_dividers_scrolling_and_hits() {
        assert_eq!(general_panel_want_height(), 15);
        assert_eq!(general_panel_min_height(), 4);

        let plan_index = settings_role_index(HarnessRole::WorkflowPlan);
        let refactor_index = settings_role_index(HarnessRole::Refactor);
        let ask_index = settings_role_index(HarnessRole::WorkflowAsk);
        let ui_preview_index = settings_role_index(HarnessRole::UiPreview);
        let git_index = settings_role_index(HarnessRole::Git);
        let conflict_index = settings_role_index(HarnessRole::ConflictResolution);

        // Full inner height (header + 12 visual rows = 13) renders exact group/divider sequence.
        let full = general_rows(
            Rect::new(0, 0, 100, 13),
            SettingsSelection::Role(plan_index),
        );
        assert_eq!(
            full,
            vec![
                SettingsTableRow::GeneralHeader,
                SettingsTableRow::GeneralRole {
                    role_index: plan_index,
                },
                SettingsTableRow::GeneralRole {
                    role_index: settings_role_index(HarnessRole::Classification),
                },
                SettingsTableRow::GeneralRole {
                    role_index: settings_role_index(HarnessRole::Labeling),
                },
                SettingsTableRow::GeneralRole {
                    role_index: settings_role_index(HarnessRole::Replan),
                },
                SettingsTableRow::GeneralRole {
                    role_index: refactor_index,
                },
                SettingsTableRow::GeneralDivider,
                SettingsTableRow::GeneralRole {
                    role_index: ask_index,
                },
                SettingsTableRow::GeneralRole {
                    role_index: settings_role_index(HarnessRole::Explain),
                },
                SettingsTableRow::GeneralRole {
                    role_index: ui_preview_index,
                },
                SettingsTableRow::GeneralDivider,
                SettingsTableRow::GeneralRole {
                    role_index: git_index,
                },
                SettingsTableRow::GeneralRole {
                    role_index: conflict_index,
                },
            ]
        );

        // Short-terminal invariant: capacity == 1 (inner height 2) never shows an isolated divider.
        for role_index in settings_general_role_indices() {
            let rows = general_rows(Rect::new(0, 0, 100, 2), SettingsSelection::Role(role_index));
            assert_eq!(
                rows,
                vec![
                    SettingsTableRow::GeneralHeader,
                    SettingsTableRow::GeneralRole { role_index },
                ]
            );
        }
        // When another panel is selected at capacity == 1, the first role (`plan`) stays visible.
        assert_eq!(
            general_rows(
                Rect::new(0, 0, 100, 2),
                SettingsSelection::Action(settings_first_action()),
            ),
            vec![
                SettingsTableRow::GeneralHeader,
                SettingsTableRow::GeneralRole {
                    role_index: plan_index,
                },
            ]
        );

        // Scrolling with capacity < 12 keeps the selected role visible across group boundaries.
        for capacity in 2..12 {
            let inner = Rect::new(0, 0, 100, (capacity + 1) as u16);
            for role_index in [
                plan_index,
                refactor_index,
                ask_index,
                ui_preview_index,
                git_index,
                conflict_index,
            ] {
                let rows = general_rows(inner, SettingsSelection::Role(role_index));
                assert_eq!(rows.len(), capacity + 1);
                assert_eq!(rows[0], SettingsTableRow::GeneralHeader);
                assert!(
                    rows.contains(&SettingsTableRow::GeneralRole { role_index }),
                    "capacity {capacity} dropped selected role {role_index}: {rows:?}"
                );
            }
        }

        // SettingsTableFrame emits zero cell hits on divider rows.
        let frame = SettingsTableFrame::compute(
            Rect::new(0, 0, 120, 48),
            SettingsSelection::Role(plan_index),
            None,
        );
        assert_eq!(frame.general_area.height, 15);
        let divider_ys: Vec<u16> = frame
            .general_rows
            .iter()
            .enumerate()
            .filter_map(|(offset, row)| {
                (*row == SettingsTableRow::GeneralDivider)
                    .then_some(frame.general_inner.y + offset as u16)
            })
            .collect();
        assert_eq!(divider_ys.len(), 2);
        for divider_y in divider_ys {
            assert!(
                !frame.cells.iter().any(|cell| cell.area.y == divider_y),
                "divider row y={divider_y} must not emit cell hits"
            );
        }
    }
}
