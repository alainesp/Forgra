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

pub(in crate::tui) fn align_activity_rail_icon(
    icon: &str,
    indicator: Option<&str>,
    width: u16,
) -> String {
    let padding = usize::from(width).saturating_sub(display_width(icon));
    let Some(indicator) = indicator else {
        return format!("{icon}{}", " ".repeat(padding));
    };
    if padding == 0 {
        return icon.to_owned();
    }
    format!("{indicator}{icon}{}", " ".repeat(padding - 1))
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

pub(in crate::tui) fn picker_width(
    labels: &[&str],
    title: &str,
    fixed_texts: &[&str],
    marker_width: u16,
) -> u16 {
    let content = labels
        .iter()
        .map(|label| display_width(label).saturating_add(usize::from(marker_width)))
        .max()
        .unwrap_or(0)
        .max(display_width(title))
        .max(
            fixed_texts
                .iter()
                .map(|text| display_width(text))
                .max()
                .unwrap_or(0),
        );
    content.saturating_add(2).min(56) as u16
}

pub(in crate::tui) fn anchored_picker_rect(
    anchor: Option<Rect>,
    width: u16,
    height: u16,
    minimum_height: u16,
    area: Rect,
) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect {
            x: area.x,
            y: area.y,
            width: 0,
            height: 0,
        };
    }
    let width = width.min(area.width);
    let height = height.min(area.height);
    let Some(anchor) = anchor.filter(|rect| rect.width > 0 && rect.height > 0) else {
        return centered_rect(width, height, area);
    };
    let above = anchor.y.saturating_sub(area.y);
    let anchor_bottom = anchor.y.saturating_add(anchor.height);
    let below = area
        .y
        .saturating_add(area.height)
        .saturating_sub(anchor_bottom);
    let available = above.max(below);
    let fitted_height = height.min(available.max(minimum_height.min(area.height)));
    anchored_rect(anchor, width, fitted_height, area)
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

pub(in crate::tui) fn clear_surface(frame: &mut Frame<'_>, area: Rect, palette: ThemePalette) {
    frame.render_widget(Clear, area);
    if palette.background != Color::Reset || palette.text != Color::Reset {
        frame.buffer_mut().set_style(area, palette.surface_style());
    }
}

pub(in crate::tui) fn panel_block(
    title: impl Into<String>,
    palette: ThemePalette,
) -> Block<'static> {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title.into())
        .border_style(palette.border_style());
    if palette.background != Color::Reset || palette.text != Color::Reset {
        block.style(palette.surface_style())
    } else {
        block
    }
}

pub(in crate::tui) fn focused_panel_block(
    title: impl Into<String>,
    active: bool,
    palette: ThemePalette,
) -> Block<'static> {
    panel_block(title, palette).border_style(focus_border(active, palette))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_activity_rail_icon_omits_indicator_at_the_left_column() {
        for (width, expected) in [(1, "⚙︎"), (2, "⚙︎ "), (3, "⚙︎  ")] {
            assert_eq!(
                align_activity_rail_icon("⚙︎", None, width),
                expected,
                "width {width}"
            );
        }
        assert_eq!(align_activity_rail_icon("⚙︎", None, 0), "⚙︎");
    }

    #[test]
    fn align_activity_rail_icon_places_indicator_before_icon() {
        for indicator in [" ", "▎", "|"] {
            for (width, expected) in [
                (1, "⚙︎".to_owned()),
                (2, format!("{indicator}⚙︎")),
                (3, format!("{indicator}⚙︎ ")),
            ] {
                assert_eq!(
                    align_activity_rail_icon("⚙︎", Some(indicator), width),
                    expected,
                    "indicator {indicator:?} width {width}"
                );
            }
            for (width, expected) in [
                (1, "◫".to_owned()),
                (2, format!("{indicator}◫")),
                (3, format!("{indicator}◫ ")),
            ] {
                assert_eq!(
                    align_activity_rail_icon("◫", Some(indicator), width),
                    expected,
                    "indicator {indicator:?} width {width}"
                );
            }
        }
    }

    #[test]
    fn anchored_picker_rect_places_below_above_and_on_ties() {
        let area = Rect::new(0, 0, 100, 30);
        assert_eq!(
            anchored_picker_rect(Some(Rect::new(10, 5, 10, 2)), 20, 5, 3, area),
            Rect::new(10, 7, 20, 5)
        );
        assert_eq!(
            anchored_picker_rect(Some(Rect::new(10, 20, 10, 2)), 20, 5, 3, area),
            Rect::new(10, 15, 20, 5)
        );
        assert_eq!(
            anchored_picker_rect(Some(Rect::new(10, 14, 10, 2)), 20, 5, 3, area),
            Rect::new(10, 16, 20, 5),
            "ties prefer below"
        );
    }

    #[test]
    fn anchored_picker_rect_clamps_shortens_and_keeps_minimum() {
        let area = Rect::new(0, 0, 100, 30);
        assert_eq!(
            anchored_picker_rect(Some(Rect::new(95, 5, 10, 2)), 20, 5, 3, area),
            Rect::new(80, 7, 20, 5),
            "clamped to the terminal edge"
        );
        assert_eq!(
            anchored_picker_rect(
                Some(Rect::new(10, 9, 10, 2)),
                20,
                12,
                3,
                Rect::new(0, 0, 100, 20)
            ),
            Rect::new(10, 11, 20, 9),
            "shortened to the roomier side"
        );
        let tiny = Rect::new(0, 0, 100, 10);
        let rect = anchored_picker_rect(Some(Rect::new(10, 4, 10, 2)), 20, 12, 5, tiny);
        assert_eq!(
            rect.height, 5,
            "minimum picker height is preserved with overlap"
        );
        assert!(rect.y >= tiny.y && rect.bottom() <= tiny.bottom());
    }

    #[test]
    fn anchored_picker_rect_centers_without_an_anchor() {
        let area = Rect::new(0, 0, 100, 30);
        assert_eq!(
            anchored_picker_rect(None, 20, 5, 3, area),
            centered_rect(20, 5, area)
        );
        assert_eq!(
            anchored_picker_rect(Some(Rect::new(10, 5, 0, 2)), 20, 5, 3, area),
            centered_rect(20, 5, area)
        );
    }

    #[test]
    fn picker_width_uses_contents_and_caps_at_56() {
        assert_eq!(
            picker_width(&["short", "longer label"], " Title ", &["help"], 2),
            16
        );
        assert_eq!(
            picker_width(&["x".repeat(80).as_str()], " Title ", &["help"], 2),
            56
        );
        assert_eq!(
            picker_width(&["label"], " Title ", &["a longer help text"], 0),
            20
        );
    }
}
