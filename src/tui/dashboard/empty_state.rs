use super::super::diff_view::color_rgb;
use super::*;
use unicode_width::UnicodeWidthChar;

const WORDMARK: &str = "Forgra";
const WORDMARK_LETTER_COUNT: usize = 6;
const WORDMARK_LETTER_GAP: usize = 1;
const BLOCK_CELL: char = '█';
const ASCII_CELL: char = '#';

const FULL_GLYPH_WIDTH: usize = 5;
const FULL_HEIGHT: usize = 5;
const COMPACT_GLYPH_WIDTH: usize = 3;
const COMPACT_HEIGHT: usize = 3;

const FULL_F: [&str; FULL_HEIGHT] = ["#####", "#    ", "#### ", "#    ", "#    "];
const FULL_O: [&str; FULL_HEIGHT] = ["#####", "#   #", "#   #", "#   #", "#####"];
const FULL_R: [&str; FULL_HEIGHT] = ["#### ", "#   #", "#### ", "#  # ", "#   #"];
const FULL_G: [&str; FULL_HEIGHT] = ["#####", "#    ", "#  ##", "#   #", "#####"];
const FULL_A: [&str; FULL_HEIGHT] = ["#####", "#   #", "#####", "#   #", "#   #"];

const COMPACT_F: [&str; COMPACT_HEIGHT] = ["###", "## ", "#  "];
const COMPACT_O: [&str; COMPACT_HEIGHT] = ["###", "# #", "###"];
const COMPACT_R: [&str; COMPACT_HEIGHT] = ["###", "## ", "# #"];
const COMPACT_G: [&str; COMPACT_HEIGHT] = ["###", "#  ", "###"];
const COMPACT_A: [&str; COMPACT_HEIGHT] = ["###", "# #", "# #"];

const PULSE_CYCLE_MS: u128 = 2_400;
const PULSE_STEPS: u128 = 10;
const PULSE_STEP_MS: u128 = PULSE_CYCLE_MS / PULSE_STEPS;
const PULSE_MIN_BRIGHTNESS_PERCENT: u16 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum WordmarkTier {
    Full,
    Compact,
    SingleLine,
}

impl WordmarkTier {
    const ORDER: [Self; 3] = [Self::Full, Self::Compact, Self::SingleLine];

    fn height(self) -> u16 {
        match self {
            Self::Full => FULL_HEIGHT as u16,
            Self::Compact => COMPACT_HEIGHT as u16,
            Self::SingleLine => 1,
        }
    }

    fn width(self) -> u16 {
        match self {
            Self::Full => wordmark_block_width(FULL_GLYPH_WIDTH),
            Self::Compact => wordmark_block_width(COMPACT_GLYPH_WIDTH),
            Self::SingleLine => WORDMARK.chars().count() as u16,
        }
    }
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct EmptyDashboardStack {
    pub(in crate::tui) lines: Vec<Line<'static>>,
    pub(in crate::tui) tier: Option<WordmarkTier>,
    pub(in crate::tui) top_offset: u16,
    pub(in crate::tui) height: u16,
}

impl EmptyDashboardStack {
    fn empty() -> Self {
        Self {
            lines: Vec::new(),
            tier: None,
            top_offset: 0,
            height: 0,
        }
    }
}

fn wordmark_block_width(glyph_width: usize) -> u16 {
    (glyph_width * WORDMARK_LETTER_COUNT + WORDMARK_LETTER_GAP * (WORDMARK_LETTER_COUNT - 1)) as u16
}

fn full_glyph(ch: char) -> &'static [&'static str] {
    match ch {
        'F' => &FULL_F,
        'o' | 'O' => &FULL_O,
        'r' | 'R' => &FULL_R,
        'g' | 'G' => &FULL_G,
        'a' | 'A' => &FULL_A,
        _ => &FULL_F,
    }
}

fn compact_glyph(ch: char) -> &'static [&'static str] {
    match ch {
        'F' => &COMPACT_F,
        'o' | 'O' => &COMPACT_O,
        'r' | 'R' => &COMPACT_R,
        'g' | 'G' => &COMPACT_G,
        'a' | 'A' => &COMPACT_A,
        _ => &COMPACT_F,
    }
}

fn render_block_wordmark(
    glyphs: fn(char) -> &'static [&'static str],
    height: usize,
    icon_mode: IconMode,
) -> Vec<String> {
    let fill = if icon_mode == IconMode::Ascii {
        ASCII_CELL
    } else {
        BLOCK_CELL
    };
    (0..height)
        .map(|row| {
            let mut line = String::new();
            for (index, ch) in WORDMARK.chars().enumerate() {
                if index > 0 {
                    line.push(' ');
                }
                let glyph = glyphs(ch);
                for cell in glyph.get(row).copied().unwrap_or_default().chars() {
                    line.push(if cell == '#' { fill } else { cell });
                }
            }
            line
        })
        .collect()
}

pub(in crate::tui) fn wordmark_rows(tier: WordmarkTier, icon_mode: IconMode) -> Vec<String> {
    match tier {
        WordmarkTier::Full => render_block_wordmark(full_glyph, FULL_HEIGHT, icon_mode),
        WordmarkTier::Compact => render_block_wordmark(compact_glyph, COMPACT_HEIGHT, icon_mode),
        WordmarkTier::SingleLine => vec![WORDMARK.to_owned()],
    }
}

pub(in crate::tui) fn version_label() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

fn glyph_cell_width(ch: char) -> usize {
    match ch {
        BLOCK_CELL | ASCII_CELL => 1,
        _ => UnicodeWidthChar::width(ch).unwrap_or(0),
    }
}

fn text_display_width(text: &str) -> usize {
    text.chars().map(glyph_cell_width).sum()
}

fn line_display_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| text_display_width(span.content.as_ref()))
        .sum()
}

fn centered_line(area_width: u16, line: Line<'static>) -> Line<'static> {
    let content_width = line_display_width(&line);
    let left_padding = usize::from(area_width).saturating_sub(content_width) / 2;
    if left_padding == 0 {
        return line;
    }
    let mut spans = Vec::with_capacity(line.spans.len() + 1);
    spans.push(Span::raw(" ".repeat(left_padding)));
    spans.extend(line.spans);
    let mut centered = Line::from(spans);
    centered.style = line.style;
    centered.alignment = line.alignment;
    centered
}

fn blank_line() -> Line<'static> {
    Line::from("")
}

fn styled_version_line(palette: ThemePalette) -> Line<'static> {
    Line::from(Span::styled(version_label(), palette.muted_style()))
}

fn wrapped_message_lines(
    message: Option<&str>,
    width: u16,
    palette: ThemePalette,
) -> Vec<Line<'static>> {
    let Some(message) = message.filter(|message| !message.is_empty()) else {
        return Vec::new();
    };
    let source = Line::from(Span::styled(message.to_owned(), palette.muted_style()));
    soft_wrap_line(&source, width)
}

pub(in crate::tui) fn pulse_elapsed_from_unix_nanos(nanos: i128) -> Duration {
    let millis = nanos.unsigned_abs() / 1_000_000;
    Duration::from_millis((millis % PULSE_CYCLE_MS) as u64)
}

fn current_pulse_elapsed() -> Duration {
    pulse_elapsed_from_unix_nanos(OffsetDateTime::now_utc().unix_timestamp_nanos())
}

pub(in crate::tui) fn pulse_step(elapsed: Duration) -> u8 {
    ((elapsed.as_millis() % PULSE_CYCLE_MS) / PULSE_STEP_MS) as u8
}

pub(in crate::tui) fn pulse_brightness_percent(elapsed: Duration) -> u16 {
    let step = u16::from(pulse_step(elapsed));
    let midpoint = (PULSE_STEPS / 2) as u16;
    let distance = if step <= midpoint {
        step
    } else {
        (PULSE_STEPS as u16) - step
    };
    let depth = 100 - PULSE_MIN_BRIGHTNESS_PERCENT;
    100 - (depth * distance / midpoint)
}

pub(in crate::tui) fn pulse_color_for_elapsed(accent: Color, elapsed: Duration) -> Color {
    let percent = pulse_brightness_percent(elapsed);
    if percent >= 100 {
        return accent;
    }
    let Some((red, green, blue)) = color_rgb(accent) else {
        return accent;
    };
    let scale = |channel: u8| -> u8 { ((u16::from(channel) * percent + 50) / 100) as u8 };
    Color::Rgb(scale(red), scale(green), scale(blue))
}

pub(in crate::tui) fn build_empty_dashboard_stack(
    area: Rect,
    message: Option<&str>,
    icon_mode: IconMode,
    palette: ThemePalette,
    elapsed: Duration,
) -> EmptyDashboardStack {
    if area.width == 0 || area.height == 0 {
        return EmptyDashboardStack::empty();
    }

    let message = message.filter(|message| !message.is_empty());
    let message_lines = wrapped_message_lines(message, area.width, palette);
    let message_height = message_lines.len() as u16;

    let mut selected_tier = None;
    for tier in WordmarkTier::ORDER {
        if tier.width() > area.width {
            continue;
        }
        let minimum_height = tier
            .height()
            .saturating_add(1)
            .saturating_add(message_height);
        if minimum_height <= area.height {
            selected_tier = Some(tier);
            break;
        }
    }

    let wordmark_style = Style::default()
        .fg(pulse_color_for_elapsed(palette.accent, elapsed))
        .add_modifier(Modifier::BOLD);
    let version_line = centered_line(area.width, styled_version_line(palette));
    let mut lines = Vec::new();

    if let Some(tier) = selected_tier {
        for row in wordmark_rows(tier, icon_mode) {
            lines.push(centered_line(
                area.width,
                Line::from(Span::styled(row, wordmark_style)),
            ));
        }
        let minimum_height = tier
            .height()
            .saturating_add(1)
            .saturating_add(message_height);
        let slack = area.height.saturating_sub(minimum_height);
        if slack >= 1 {
            lines.push(blank_line());
        }
        lines.push(version_line);
        if message.is_some() && slack >= 2 {
            lines.push(blank_line());
        }
        for line in message_lines {
            lines.push(centered_line(area.width, line));
        }
    } else {
        lines.push(version_line);
        if message.is_some() {
            let spacer_fits = 1_u16.saturating_add(1).saturating_add(message_height) <= area.height;
            if spacer_fits {
                lines.push(blank_line());
                for line in message_lines {
                    lines.push(centered_line(area.width, line));
                }
            } else {
                let visible_message_lines =
                    usize::from(area.height.saturating_sub(1)).min(message_lines.len());
                for line in message_lines.into_iter().take(visible_message_lines) {
                    lines.push(centered_line(area.width, line));
                }
            }
        }
    }

    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let top_offset = area.height.saturating_sub(height) / 2;
    EmptyDashboardStack {
        lines,
        tier: selected_tier,
        top_offset,
        height,
    }
}

pub(in crate::tui) fn render_empty_dashboard_at(
    frame: &mut Frame<'_>,
    area: Rect,
    message: Option<&str>,
    icon_mode: IconMode,
    palette: ThemePalette,
    elapsed: Duration,
) -> bool {
    let stack = build_empty_dashboard_stack(area, message, icon_mode, palette, elapsed);
    if stack.lines.is_empty() || stack.height == 0 {
        return false;
    }
    let render_area = Rect {
        x: area.x,
        y: area.y.saturating_add(stack.top_offset),
        width: area.width,
        height: stack
            .height
            .min(area.height.saturating_sub(stack.top_offset)),
    };
    if render_area.height == 0 {
        return false;
    }
    let animated_wordmark = stack.tier.is_some();
    frame.render_widget(Paragraph::new(Text::from(stack.lines)), render_area);
    animated_wordmark
}

pub(in crate::tui) fn render_empty_dashboard(
    frame: &mut Frame<'_>,
    area: Rect,
    message: Option<&str>,
    icon_mode: IconMode,
    palette: ThemePalette,
) -> bool {
    render_empty_dashboard_at(
        frame,
        area,
        message,
        icon_mode,
        palette,
        current_pulse_elapsed(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn area(width: u16, height: u16) -> Rect {
        Rect::new(0, 0, width, height)
    }

    fn line_texts(stack: &EmptyDashboardStack) -> Vec<String> {
        stack.lines.iter().map(ToString::to_string).collect()
    }

    fn trimmed_texts(stack: &EmptyDashboardStack) -> Vec<String> {
        stack
            .lines
            .iter()
            .map(|line| line.to_string().trim().to_owned())
            .collect()
    }

    fn style_probe_palette() -> ThemePalette {
        ThemePalette {
            accent: Color::Rgb(200, 100, 50),
            muted: Color::Rgb(11, 22, 33),
            ..ThemePalette::default_theme()
        }
    }

    fn block_style(line: &Line<'_>, block: char) -> Style {
        line.spans
            .iter()
            .find(|span| span.content.contains(block))
            .map(|span| span.style)
            .expect("block span")
    }

    #[test]
    fn wordmark_tiers_have_deterministic_block_and_ascii_geometry() {
        let full_unicode = wordmark_rows(WordmarkTier::Full, IconMode::Unicode);
        let full_nerd = wordmark_rows(WordmarkTier::Full, IconMode::Nerd);
        let full_ascii = wordmark_rows(WordmarkTier::Full, IconMode::Ascii);
        let compact_unicode = wordmark_rows(WordmarkTier::Compact, IconMode::Unicode);
        let compact_ascii = wordmark_rows(WordmarkTier::Compact, IconMode::Ascii);

        assert_eq!(full_unicode.len(), 5);
        assert_eq!(compact_unicode.len(), 3);
        assert_eq!(full_unicode, full_nerd);
        assert_eq!(
            full_unicode
                .iter()
                .map(|row| text_display_width(row))
                .collect::<Vec<_>>(),
            vec![35; 5]
        );
        assert_eq!(
            compact_unicode
                .iter()
                .map(|row| text_display_width(row))
                .collect::<Vec<_>>(),
            vec![23; 3]
        );
        assert!(
            full_unicode
                .iter()
                .all(|row| row.contains(BLOCK_CELL) && !row.contains(ASCII_CELL))
        );
        assert!(
            compact_unicode
                .iter()
                .all(|row| row.contains(BLOCK_CELL) && !row.contains(ASCII_CELL))
        );
        assert_eq!(
            full_unicode
                .iter()
                .map(|row| row.replace(BLOCK_CELL, "#"))
                .collect::<Vec<_>>(),
            full_ascii
        );
        assert_eq!(
            compact_unicode
                .iter()
                .map(|row| row.replace(BLOCK_CELL, "#"))
                .collect::<Vec<_>>(),
            compact_ascii
        );
        assert!(
            full_ascii
                .iter()
                .chain(compact_ascii.iter())
                .all(|row| row.contains(ASCII_CELL) && !row.contains(BLOCK_CELL))
        );
        for mode in [IconMode::Unicode, IconMode::Ascii] {
            assert_eq!(
                wordmark_rows(WordmarkTier::SingleLine, mode),
                vec!["Forgra".to_owned()]
            );
        }
    }

    #[test]
    fn version_line_uses_compile_time_package_version() {
        assert_eq!(version_label(), format!("v{}", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn layout_selects_largest_tier_and_omits_spacers_before_reducing() {
        let palette = ThemePalette::default_theme();

        let full_with_spacer = build_empty_dashboard_stack(
            area(40, 7),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_with_spacer.tier, Some(WordmarkTier::Full));
        assert_eq!(full_with_spacer.height, 7);
        assert!(trimmed_texts(&full_with_spacer)[5].is_empty());

        let full_without_spacer = build_empty_dashboard_stack(
            area(40, 6),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_without_spacer.tier, Some(WordmarkTier::Full));
        assert_eq!(full_without_spacer.height, 6);
        assert_eq!(
            trimmed_texts(&full_without_spacer)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            0
        );

        let compact_with_spacer = build_empty_dashboard_stack(
            area(40, 5),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(compact_with_spacer.tier, Some(WordmarkTier::Compact));
        assert_eq!(compact_with_spacer.height, 5);
        assert!(trimmed_texts(&compact_with_spacer)[3].is_empty());

        let compact_without_spacer = build_empty_dashboard_stack(
            area(40, 4),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(compact_without_spacer.tier, Some(WordmarkTier::Compact));
        assert_eq!(compact_without_spacer.height, 4);

        let single_with_spacer = build_empty_dashboard_stack(
            area(40, 3),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(single_with_spacer.tier, Some(WordmarkTier::SingleLine));
        assert_eq!(single_with_spacer.height, 3);
        assert!(trimmed_texts(&single_with_spacer)[1].is_empty());

        let single_without_spacer = build_empty_dashboard_stack(
            area(40, 2),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(single_without_spacer.tier, Some(WordmarkTier::SingleLine));
        assert_eq!(single_without_spacer.height, 2);

        let message = "No dashboard tasks";
        let full_spacerless = build_empty_dashboard_stack(
            area(40, 7),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_spacerless.tier, Some(WordmarkTier::Full));
        assert_eq!(
            trimmed_texts(&full_spacerless)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            0
        );

        let full_one_spacer = build_empty_dashboard_stack(
            area(40, 8),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_one_spacer.tier, Some(WordmarkTier::Full));
        assert_eq!(
            trimmed_texts(&full_one_spacer)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            1
        );

        let full_both_spacers = build_empty_dashboard_stack(
            area(40, 9),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_both_spacers.tier, Some(WordmarkTier::Full));
        assert_eq!(
            trimmed_texts(&full_both_spacers)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            2
        );

        let compact_keeps_message = build_empty_dashboard_stack(
            area(40, 6),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(compact_keeps_message.tier, Some(WordmarkTier::Compact));
        assert_eq!(
            trimmed_texts(&compact_keeps_message)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            1
        );

        let single_keeps_message = build_empty_dashboard_stack(
            area(40, 4),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(single_keeps_message.tier, Some(WordmarkTier::SingleLine));
        assert_eq!(
            trimmed_texts(&single_keeps_message)
                .iter()
                .filter(|line| line.is_empty())
                .count(),
            1
        );
    }

    #[test]
    fn layout_drops_wordmark_before_version_and_message_and_clips_last() {
        let palette = ThemePalette::default_theme();
        let message = "No dashboard tasks";

        let version_and_message = build_empty_dashboard_stack(
            area(40, 2),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(version_and_message.tier, None);
        assert_eq!(
            trimmed_texts(&version_and_message),
            vec![version_label(), message.to_owned()]
        );

        let version_only = build_empty_dashboard_stack(
            area(40, 1),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(version_only.tier, None);
        assert_eq!(trimmed_texts(&version_only), vec![version_label()]);

        let narrow = build_empty_dashboard_stack(
            area(5, 20),
            Some("No dashboard tasks in the last 1h"),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(narrow.tier, None);
        let narrow_texts = trimmed_texts(&narrow);
        assert_eq!(narrow_texts[0], version_label());
        assert!(narrow_texts[1].is_empty());
        assert!(
            narrow_texts
                .iter()
                .all(|line| !line.contains(BLOCK_CELL) && !line.contains(ASCII_CELL))
        );
        let narrow_message = narrow_texts[2..]
            .iter()
            .flat_map(|line| line.chars())
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert_eq!(narrow_message, "Nodashboardtasksinthelast1h");

        let narrow_empty = build_empty_dashboard_stack(
            area(5, 20),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(narrow_empty.tier, None);
        assert_eq!(trimmed_texts(&narrow_empty), vec![version_label()]);
    }

    #[test]
    fn layout_centers_complete_stack_and_wraps_message_before_measuring() {
        let palette = ThemePalette::default_theme();

        let centered_without_message = build_empty_dashboard_stack(
            area(41, 9),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(centered_without_message.tier, Some(WordmarkTier::Full));
        assert_eq!(centered_without_message.height, 7);
        assert_eq!(centered_without_message.top_offset, 1);
        let texts = line_texts(&centered_without_message);
        assert_eq!(texts[0].chars().take_while(|ch| *ch == ' ').count(), 3);
        assert_eq!(texts[6].chars().take_while(|ch| *ch == ' ').count(), 17);

        let centered_with_message = build_empty_dashboard_stack(
            area(41, 9),
            Some("No dashboard tasks"),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(centered_with_message.tier, Some(WordmarkTier::Full));
        assert_eq!(centered_with_message.height, 9);
        assert_eq!(centered_with_message.top_offset, 0);
        let message_texts = trimmed_texts(&centered_with_message);
        assert!(message_texts[5].is_empty());
        assert!(message_texts[7].is_empty());
        assert_eq!(message_texts[8], "No dashboard tasks");

        let message = "No dashboard tasks in the last 1h";
        let wrapped = build_empty_dashboard_stack(
            area(15, 5),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(wrapped.tier, Some(WordmarkTier::SingleLine));
        assert_eq!(wrapped.height, 5);
        assert_eq!(wrapped.lines.len(), 5);
        assert_eq!(wrapped.top_offset, 0);
        let wrapped_texts = trimmed_texts(&wrapped);
        assert_eq!(wrapped_texts[0], "Forgra");
        assert_eq!(wrapped_texts[1], version_label());
        assert_eq!(wrapped_texts[2..].join(" "), message);
        assert!(
            line_texts(&wrapped)
                .iter()
                .all(|line| text_display_width(line) <= 15)
        );
    }

    #[test]
    fn wordmark_pulses_uniformly_and_keeps_version_and_message_static() {
        let palette = style_probe_palette();
        let message = "No dashboard tasks";
        let full = build_empty_dashboard_stack(
            area(41, 9),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        let dim = build_empty_dashboard_stack(
            area(41, 9),
            Some(message),
            IconMode::Unicode,
            palette,
            ms(1_200),
        );

        let expected_dim = Color::Rgb(170, 85, 43);
        for row in 0..5 {
            let full_style = block_style(&full.lines[row], BLOCK_CELL);
            assert_eq!(full_style.fg, Some(palette.accent));
            assert!(full_style.add_modifier.contains(Modifier::BOLD));
            let dim_style = block_style(&dim.lines[row], BLOCK_CELL);
            assert_eq!(dim_style.fg, Some(expected_dim));
            assert!(dim_style.add_modifier.contains(Modifier::BOLD));
        }
        for stack in [&full, &dim] {
            let version = stack.lines[6]
                .spans
                .iter()
                .find(|span| span.content.contains(&version_label()))
                .unwrap();
            assert_eq!(version.style.fg, Some(palette.muted));
            assert!(!version.style.add_modifier.contains(Modifier::BOLD));
            let message_span = stack.lines[8]
                .spans
                .iter()
                .find(|span| span.content.contains(message))
                .unwrap();
            assert_eq!(message_span.style.fg, Some(palette.muted));
            assert!(!message_span.style.add_modifier.contains(Modifier::BOLD));
        }
        assert_eq!(full.lines[6].spans, dim.lines[6].spans);
        assert_eq!(full.lines[8].spans, dim.lines[8].spans);

        let single = build_empty_dashboard_stack(
            area(10, 4),
            None,
            IconMode::Ascii,
            palette,
            Duration::ZERO,
        );
        assert_eq!(single.tier, Some(WordmarkTier::SingleLine));
        let single_span = single.lines[0]
            .spans
            .iter()
            .find(|span| span.content.contains("Forgra"))
            .unwrap();
        assert_eq!(single_span.style.fg, Some(palette.accent));
        assert!(single_span.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn pulse_helpers_cycle_brightness_and_fall_back_for_unresolved_colors() {
        let accent = Color::Rgb(200, 100, 50);
        assert_eq!(pulse_brightness_percent(Duration::ZERO), 100);
        assert_eq!(pulse_brightness_percent(ms(1_200)), 85);
        assert_eq!(pulse_brightness_percent(ms(2_400)), 100);

        let steps = (0..10)
            .map(|index| pulse_brightness_percent(ms(index * 240)))
            .collect::<Vec<_>>();
        assert_eq!(steps, vec![100, 97, 94, 91, 88, 85, 88, 91, 94, 97]);
        assert_eq!(steps.iter().min(), Some(&85));
        assert_eq!(steps.iter().max(), Some(&100));

        for index in 0..10 {
            let elapsed = ms(index * 240 + 37);
            assert_eq!(
                pulse_brightness_percent(elapsed),
                pulse_brightness_percent(elapsed + ms(2_400))
            );
            assert_eq!(
                pulse_color_for_elapsed(accent, elapsed),
                pulse_color_for_elapsed(accent, elapsed + ms(2_400))
            );
        }

        assert_eq!(pulse_color_for_elapsed(accent, Duration::ZERO), accent);
        assert_eq!(
            pulse_color_for_elapsed(accent, ms(1_200)),
            Color::Rgb(170, 85, 43)
        );
        assert_eq!(pulse_color_for_elapsed(accent, ms(2_400)), accent);
        assert_eq!(
            pulse_color_for_elapsed(Color::Cyan, ms(1_200)),
            Color::Rgb(0, 145, 145)
        );
        assert_eq!(
            pulse_color_for_elapsed(Color::Reset, ms(1_200)),
            Color::Reset
        );
        assert_eq!(pulse_elapsed_from_unix_nanos(2_634_567_890), ms(234));
    }
}
