use super::*;

use crate::artifacts::Difficulty;

pub(in crate::tui) const PAIRED_MIN_USABLE_WIDTH: u16 = 80;
pub(in crate::tui) const DIFFICULTY_HEADER_ROWS: usize = 2;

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
pub(in crate::tui) struct SettingsGeneralColumns {
    pub(in crate::tui) cells: [SettingsColumnRect; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsPairedColumns {
    pub(in crate::tui) tier: SettingsColumnRect,
    pub(in crate::tui) implement: [SettingsColumnRect; 5],
    pub(in crate::tui) review: [SettingsColumnRect; 5],
    pub(in crate::tui) divider_x: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SettingsStackedColumns {
    pub(in crate::tui) tier: SettingsColumnRect,
    pub(in crate::tui) role: SettingsColumnRect,
    pub(in crate::tui) fields: [SettingsColumnRect; 5],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum SettingsTableRow {
    GeneralHeader,
    GeneralRole {
        role_index: usize,
    },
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
    pub(in crate::tui) inner: Rect,
    pub(in crate::tui) mode: SettingsLayoutMode,
    pub(in crate::tui) general: SettingsGeneralColumns,
    pub(in crate::tui) paired: Option<SettingsPairedColumns>,
    pub(in crate::tui) stacked: Option<SettingsStackedColumns>,
    pub(in crate::tui) rows: Vec<SettingsTableRow>,
    pub(in crate::tui) cells: Vec<SettingsCellLayout>,
}

pub(in crate::tui) fn settings_layout_mode(usable_width: u16) -> SettingsLayoutMode {
    if usable_width >= PAIRED_MIN_USABLE_WIDTH {
        SettingsLayoutMode::Paired
    } else {
        SettingsLayoutMode::Stacked
    }
}

pub(in crate::tui) fn settings_general_role_indices() -> Vec<usize> {
    settings_roles()
        .iter()
        .enumerate()
        .filter_map(|(index, info)| {
            crate::harness_config::role_difficulty(info.role)
                .is_none()
                .then_some(index)
        })
        .collect()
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

fn grow_stacked_column(widths: &mut [u16; 7], column: usize, target: u16, remaining: &mut u16) {
    if *remaining == 0 || widths[column] >= target {
        return;
    }
    widths[column] += 1;
    *remaining -= 1;
}

fn paired_columns(width: u16) -> SettingsPairedColumns {
    // Compact 80-column layout:
    // Tier(6) Harn.(5) Model(9) Effort(6) Spd(4) Appr.(7) │ ...
    let mut tier_width = 6u16;
    let mut widths = [5u16, 9, 6, 4, 7];
    let mut remaining = width.saturating_sub(PAIRED_MIN_USABLE_WIDTH);
    let mut stopped = false;
    // Grow monotonically as width increases: restore full field headers,
    // score ranges, and compact value labels, then grow the Model columns
    // while finishing the longest approval labels.
    for _ in 0..2 {
        grow_paired_column(&mut widths, 0, 7, &mut remaining, &mut stopped);
    }
    grow_paired_column(&mut widths, 3, 5, &mut remaining, &mut stopped);
    grow_paired_column(&mut widths, 4, 8, &mut remaining, &mut stopped);
    if !stopped {
        for _ in 0..6 {
            if tier_width >= 12 || remaining == 0 {
                stopped = true;
                break;
            }
            tier_width += 1;
            remaining -= 1;
        }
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

    let tier = SettingsColumnRect::new(0, tier_width);
    let mut x = tier_width.saturating_add(1);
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
        tier,
        implement,
        review,
        divider_x,
    }
}

fn fit_stacked_widths(width: u16) -> ([u16; 7], u16) {
    const BASE: [u16; 7] = [6, 9, 5, 9, 6, 4, 7];
    const GAP: u16 = 1;
    const BASE_TOTAL: u16 = 52;
    const BASE_WIDTHS_TOTAL: u16 = 46;
    if width >= BASE_TOTAL {
        let mut widths = BASE;
        let mut remaining = width - BASE_TOTAL;
        for (column, target, steps) in [
            (2usize, 7u16, 2u16),
            (5, 5, 1),
            (6, 8, 1),
            (0, 12, 6),
            (2, 11, 4),
            (5, 9, 4),
        ] {
            for _ in 0..steps {
                grow_stacked_column(&mut widths, column, target, &mut remaining);
            }
        }
        let mut prefer_model = true;
        while remaining > 0 {
            if prefer_model || widths[6] >= 21 {
                widths[3] += 1;
            } else {
                widths[6] += 1;
            }
            remaining -= 1;
            if widths[6] >= 21 {
                prefer_model = true;
            } else {
                prefer_model = !prefer_model;
            }
        }
        return (widths, GAP);
    }
    let available = width.saturating_sub(6).min(BASE_WIDTHS_TOTAL);
    let mut widths = BASE;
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
    SettingsStackedColumns {
        tier: rects[0],
        role: rects[1],
        fields: [rects[2], rects[3], rects[4], rects[5], rects[6]],
    }
}

pub(in crate::tui) fn settings_table_full_height(mode: SettingsLayoutMode) -> u16 {
    let general = settings_general_role_indices().len();
    let body_rows = general
        + DIFFICULTY_HEADER_ROWS
        + match mode {
            SettingsLayoutMode::Paired => Difficulty::DESCENDING.len(),
            SettingsLayoutMode::Stacked => Difficulty::DESCENDING.len() * 2,
        };
    // General header + body rows + top/bottom borders.
    (body_rows + 3) as u16
}

fn settings_content_rows(mode: SettingsLayoutMode) -> Vec<SettingsTableRow> {
    let mut rows = settings_general_role_indices()
        .into_iter()
        .map(|role_index| SettingsTableRow::GeneralRole { role_index })
        .collect::<Vec<_>>();
    rows.push(SettingsTableRow::DifficultyHeaderTop);
    rows.push(SettingsTableRow::DifficultyHeaderFields);
    match mode {
        SettingsLayoutMode::Paired => {
            for difficulty in Difficulty::DESCENDING {
                let (implement_index, review_index) = settings_difficulty_role_indices(difficulty);
                rows.push(SettingsTableRow::DifficultyPair {
                    difficulty,
                    implement_index,
                    review_index,
                });
            }
        }
        SettingsLayoutMode::Stacked => {
            for difficulty in Difficulty::DESCENDING {
                let implement_index =
                    settings_difficulty_role_index(difficulty, PlanDifficultySide::Implement);
                let review_index =
                    settings_difficulty_role_index(difficulty, PlanDifficultySide::Review);
                rows.push(SettingsTableRow::DifficultyStacked {
                    difficulty,
                    role_index: implement_index,
                    side: PlanDifficultySide::Implement,
                    show_difficulty: true,
                });
                rows.push(SettingsTableRow::DifficultyStacked {
                    difficulty,
                    role_index: review_index,
                    side: PlanDifficultySide::Review,
                    show_difficulty: false,
                });
            }
        }
    }
    rows
}

fn content_row_for_role(role_index: usize, mode: SettingsLayoutMode) -> usize {
    if let Some(general_index) = settings_general_role_index(role_index) {
        return general_index;
    }
    let general_count = settings_general_role_indices().len();
    if let Some((difficulty, side)) = settings_role_position(role_index) {
        let rank = settings_difficulty_rank(difficulty);
        return general_count
            + DIFFICULTY_HEADER_ROWS
            + match mode {
                SettingsLayoutMode::Paired => rank,
                SettingsLayoutMode::Stacked => rank * 2 + side.index(),
            };
    }
    general_count.saturating_sub(1)
}

impl SettingsTableFrame {
    pub(in crate::tui) fn compute(
        inner: Rect,
        selection: SettingsSelection,
        _selected_side: PlanDifficultySide,
    ) -> Self {
        let mode = settings_layout_mode(inner.width);
        let general = settings_general_columns(inner.width);
        let paired = (mode == SettingsLayoutMode::Paired).then(|| paired_columns(inner.width));
        let stacked = (mode == SettingsLayoutMode::Stacked).then(|| stacked_columns(inner.width));
        let content = settings_content_rows(mode);
        let general_count = settings_general_role_indices().len();
        let selected_role_index = selection.selected_role_index(settings_roles().len());
        let selected_is_difficulty = settings_role_position(selected_role_index).is_some();
        let selected_content_row = content_row_for_role(selected_role_index, mode);
        let body_height = usize::from(inner.height.saturating_sub(1));
        let total_rows = content.len();

        let selected_body = if inner.height == 0 || body_height == 0 {
            Vec::new()
        } else if body_height >= total_rows {
            content
        } else {
            let raw_scroll = (selected_content_row + 1).saturating_sub(body_height);
            let scroll = raw_scroll.min(total_rows.saturating_sub(body_height));
            let pin_headers = selected_is_difficulty && scroll > general_count;
            if pin_headers {
                let data_start = general_count + DIFFICULTY_HEADER_ROWS;
                let data = &content[data_start..];
                let selected_data = selected_content_row.saturating_sub(data_start);
                let pinned_headers = DIFFICULTY_HEADER_ROWS.min(body_height.saturating_sub(1));
                let mut rows = Vec::with_capacity(body_height);
                if pinned_headers >= 1 {
                    rows.push(SettingsTableRow::DifficultyHeaderTop);
                }
                if pinned_headers >= 2 {
                    rows.push(SettingsTableRow::DifficultyHeaderFields);
                }
                let available_data = body_height.saturating_sub(rows.len());
                if available_data > 0 {
                    let data_scroll = (selected_data + 1).saturating_sub(available_data);
                    rows.extend(data.iter().skip(data_scroll).take(available_data).copied());
                }
                rows
            } else {
                content
                    .iter()
                    .skip(scroll)
                    .take(body_height)
                    .copied()
                    .collect()
            }
        };

        let mut rows = Vec::with_capacity(usize::from(inner.height));
        if inner.height > 0 {
            rows.push(SettingsTableRow::GeneralHeader);
            rows.extend(selected_body);
        }

        let mut cells = Vec::new();
        if inner.height > 0 && inner.width > 0 {
            for (offset, row) in rows.iter().copied().enumerate().skip(1) {
                let y = inner.y.saturating_add(offset as u16);
                match row {
                    SettingsTableRow::GeneralRole { role_index } => {
                        for (column, rect) in [
                            (SettingsColumn::Harness, general.cells[1]),
                            (SettingsColumn::Model, general.cells[2]),
                            (SettingsColumn::Effort, general.cells[3]),
                            (SettingsColumn::Speed, general.cells[4]),
                            (SettingsColumn::Approval, general.cells[5]),
                        ] {
                            if rect.width > 0 && rect.x < inner.width {
                                let area = rect.rect(inner, y);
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
                                    if rect.width > 0 && rect.x < inner.width {
                                        let area = rect.rect(inner, y);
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
                                if rect.width > 0 && rect.x < inner.width {
                                    let area = rect.rect(inner, y);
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
                    | SettingsTableRow::DifficultyHeaderTop
                    | SettingsTableRow::DifficultyHeaderFields => {}
                }
            }
        }

        Self {
            inner,
            mode,
            general,
            paired,
            stacked,
            rows,
            cells,
        }
    }
}
