use super::*;
use unicode_width::UnicodeWidthChar;

pub(in crate::tui) const FOOTER_HEIGHT: u16 = 1;

pub(in crate::tui) fn auto_open_axis(area: Rect) -> PaneAxis {
    let horizontal_capacity = u32::from(area.width) * u32::from(MIN_PANE_HEIGHT);
    let vertical_capacity = u32::from(area.height) * u32::from(MIN_PANE_WIDTH);
    if horizontal_capacity >= vertical_capacity {
        PaneAxis::Horizontal
    } else {
        PaneAxis::Vertical
    }
}

pub(in crate::tui) fn alternate_pane_axis(axis: PaneAxis) -> PaneAxis {
    match axis {
        PaneAxis::Horizontal => PaneAxis::Vertical,
        PaneAxis::Vertical => PaneAxis::Horizontal,
    }
}

pub(in crate::tui) fn align_activity_rail_icon(item: ActivityRailItem, icon: &str) -> String {
    let width = display_width(icon);
    let rail_width = usize::from(ACTIVITY_RAIL_WIDTH);
    if width >= rail_width {
        return icon.to_owned();
    }
    let remaining = rail_width - width;
    let left = match item {
        ActivityRailItem::Explorer => remaining.saturating_sub(1),
        ActivityRailItem::Git
        | ActivityRailItem::Backlog
        | ActivityRailItem::ArchivedTasks
        | ActivityRailItem::Charts => remaining / 2,
        ActivityRailItem::Settings => 0,
    };
    let right = remaining - left;
    format!("{}{}{}", " ".repeat(left), icon, " ".repeat(right))
}

pub(in crate::tui) fn point_in_rect(x: u16, y: u16, rect: Rect) -> bool {
    x >= rect.x
        && y >= rect.y
        && x < rect.x.saturating_add(rect.width)
        && y < rect.y.saturating_add(rect.height)
}

pub(in crate::tui) fn point_in_area(area: Option<Rect>, x: u16, y: u16) -> bool {
    area.is_some_and(|rect| point_in_rect(x, y, rect))
}

pub(in crate::tui) fn anchored_rect(anchor: Rect, width: u16, height: u16, area: Rect) -> Rect {
    let Some((width, height)) = clamped_popup_size(width, height, area) else {
        return Rect {
            x: area.x,
            y: area.y,
            width: 0,
            height: 0,
        };
    };
    let max_x = area.x.saturating_add(area.width.saturating_sub(width));
    let x = anchor.x.clamp(area.x, max_x);
    let anchor_bottom = anchor.y.saturating_add(anchor.height);
    let area_bottom = area.y.saturating_add(area.height);
    let above = anchor.y.saturating_sub(area.y);
    let below = area_bottom.saturating_sub(anchor_bottom);
    let max_y = area.y.saturating_add(area.height.saturating_sub(height));
    let y = if below >= above {
        anchor_bottom.min(max_y)
    } else {
        anchor.y.saturating_sub(height).max(area.y)
    };
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn clamped_popup_size(width: u16, height: u16, area: Rect) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        None
    } else {
        Some((width.min(area.width), height.min(area.height)))
    }
}

pub(in crate::tui) fn inner_panel_rect(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

pub(in crate::tui) fn inset_rect(area: Rect, horizontal: u16, vertical: u16) -> Rect {
    Rect {
        x: area.x.saturating_add(horizontal.min(area.width)),
        y: area.y.saturating_add(vertical.min(area.height)),
        width: area.width.saturating_sub(horizontal.saturating_mul(2)),
        height: area.height.saturating_sub(vertical.saturating_mul(2)),
    }
}

pub(in crate::tui) fn workspace_name(path: &Utf8Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string(), str::to_owned)
}

pub(in crate::tui) fn truncate_spans_to_width(
    spans: Vec<Span<'static>>,
    width: u16,
) -> Vec<Span<'static>> {
    let mut remaining = usize::from(width);
    let mut truncated = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let text = span.content.to_string();
        let width = display_width(text.as_str());
        if width <= remaining {
            remaining -= width;
            truncated.push(span);
        } else {
            let mut content = String::new();
            let mut used = 0;
            for ch in text.chars() {
                let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
                if used + char_width > remaining {
                    break;
                }
                content.push(ch);
                used += char_width;
            }
            truncated.push(Span::styled(content, span.style));
            break;
        }
    }
    truncated
}

pub(in crate::tui) fn spans_width(spans: &[Span<'_>]) -> u16 {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum::<usize>()
        .min(usize::from(u16::MAX)) as u16
}

pub(in crate::tui) fn is_ctrl_char(key: KeyEvent, expected: char) -> bool {
    matches!(key.code, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&expected))
        && key.modifiers.contains(KeyModifiers::CONTROL)
}

pub(in crate::tui) fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let Some((width, height)) = clamped_popup_size(width, height, area) else {
        return Rect {
            x: area.x,
            y: area.y,
            width: 0,
            height: 0,
        };
    };
    Rect {
        x: area.x.saturating_add(area.width.saturating_sub(width) / 2),
        y: area
            .y
            .saturating_add(area.height.saturating_sub(height) / 2),
        width,
        height,
    }
}

pub(in crate::tui) fn next_index(current: usize, len: usize) -> usize {
    move_index(current, len, 1)
}

pub(in crate::tui) fn previous_index(current: usize, len: usize) -> usize {
    move_index(current, len, -1)
}

pub(in crate::tui) fn move_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let max = len - 1;
    let current = current.min(max);
    match delta.cmp(&0) {
        std::cmp::Ordering::Greater => current.saturating_add(delta as usize).min(max),
        std::cmp::Ordering::Equal => current,
        std::cmp::Ordering::Less => current.saturating_sub(delta.unsigned_abs()),
    }
}

pub(in crate::tui) fn tab_index_visible_in_strip(
    titles: &[String],
    target_index: usize,
    scroll: usize,
    width: u16,
) -> bool {
    if titles.is_empty() || target_index >= titles.len() || scroll >= titles.len() {
        return false;
    }
    let total_width = usize::from(width);
    let mut used = if scroll > 0 { 2 } else { 0 };
    if used >= total_width {
        return false;
    }
    for (index, title) in titles.iter().enumerate().skip(scroll) {
        let remaining_for_title = total_width.saturating_sub(used.saturating_add(4));
        if remaining_for_title == 0 {
            return false;
        }
        let title_width = display_width(title.as_str()).min(remaining_for_title);
        let label_width = title_width.saturating_add(4);
        if used.saturating_add(label_width) > total_width {
            return false;
        }
        if index == target_index {
            return true;
        }
        used = used.saturating_add(label_width);
    }
    false
}

pub(in crate::tui) fn focus_border(active: bool, palette: ThemePalette) -> Style {
    if active {
        palette.focus_border_style()
    } else {
        palette.border_style()
    }
}

pub(in crate::tui) fn panel_block(
    title: impl Into<String>,
    palette: ThemePalette,
) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(title.into())
        .border_style(palette.border_style())
}

pub(in crate::tui) fn focused_panel_block(
    title: impl Into<String>,
    active: bool,
    palette: ThemePalette,
) -> Block<'static> {
    panel_block(title, palette).border_style(focus_border(active, palette))
}
