use super::super::diff_view::{blend_colors, color_rgb};
use super::*;
use unicode_width::UnicodeWidthChar;

const WORDMARK: &str = "Forgra";
const BLOCK_CELL: char = '█';
const ASCII_CELL: char = '#';

const PULSE_CYCLE_MS: u128 = 2_400;
const PULSE_STEPS: u128 = 10;
const PULSE_STEP_MS: u128 = PULSE_CYCLE_MS / PULSE_STEPS;
const PULSE_MIN_BRIGHTNESS_PERCENT: u16 = 94;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum WordmarkTier {
    ExtraLarge,
    Large,
    Standard,
    Medium,
    Small,
    Compact,
    SingleLine,
}

impl WordmarkTier {
    const ORDER: [Self; 7] = [
        Self::ExtraLarge,
        Self::Large,
        Self::Standard,
        Self::Medium,
        Self::Small,
        Self::Compact,
        Self::SingleLine,
    ];

    fn height(self) -> u16 {
        self.rows().len() as u16
    }

    fn width(self) -> u16 {
        self.rows()[0].chars().count() as u16
    }

    fn rows(self) -> &'static [&'static str] {
        match self {
            Self::ExtraLarge => &[
                " ▄████████████▀   ▄███████████▄   ▄████████████▄    ▄████████████▄  ▄████████████▄    ▄███████████▄ ",
                "█████            █████     █████  █████     █████  █████        ▀▀  █████     █████  █████     █████",
                "█████            █████     █████  █████     █████  █████            █████     █████  █████     █████",
                "█████            █████     █████  █████     █████  █████            █████     █████  █████     █████",
                "█████            █████     █████  █████     █████  █████            █████     █████  █████     █████",
                "████████████▀    █████     █████  █████████████▀   █████   ███████  █████████████▀   ███████████████",
                "█████            █████     █████  █████ ▀████▄     █████      ████  █████ ▀████▄     █████     █████",
                "█████            █████     █████  █████  ▀████▄    █████      ████  █████  ▀████▄    █████     █████",
                "█████            █████     █████  █████   ▀████▄   █████      ████  █████   ▀████▄   █████     █████",
                "█████            █████     █████  █████    ▀████▄  █████      ████  █████    ▀████▄  █████     █████",
                "▀████             ▀███████████▀   ▀████     ▀████   ▀████████████▀  ▀████     ▀████  ▀████     █████",
            ],
            Self::Large => &[
                " ▄█████████▀   ▄████████▄   ▄█████████▄    ▄█████████▄  ▄█████████▄    ▄████████▄ ",
                "████          ████    ████  ████    ████  ████      ▀▀  ████    ████  ████    ████",
                "████          ████    ████  ████    ████  ████          ████    ████  ████    ████",
                "████          ████    ████  ████    ████  ████          ████    ████  ████    ████",
                "█████████▀    ████    ████  ██████████▀   ████  ██████  ██████████▀   ████████████",
                "████          ████    ████  ████ ▀███▄    ████     ███  ████ ▀███▄    ████    ████",
                "████          ████    ████  ████  ▀███▄   ████     ███  ████  ▀███▄   ████    ████",
                "████          ████    ████  ████   ▀███▄  ████     ███  ████   ▀███▄  ████    ████",
                "▀███           ▀████████▀   ▀███    ▀███   ▀█████████▀  ▀███    ▀███  ▀███    ████",
            ],
            Self::Standard => &[
                " ▄██████▀   ▄█████▄   ▄██████▄    ▄██████▄  ▄██████▄    ▄█████▄ ",
                "███        ███   ███  ███   ███  ███    ▀▀  ███   ███  ███   ███",
                "███        ███   ███  ███   ███  ███        ███   ███  ███   ███",
                "██████▀    ███   ███  ███████▀   ███  ████  ███████▀   █████████",
                "███        ███   ███  ███ ▀██▄   ███    ██  ███ ▀██▄   ███   ███",
                "███        ███   ███  ███  ▀██▄  ███    ██  ███  ▀██▄  ███   ███",
                "▀██         ▀█████▀   ▀██   ▀██   ▀██████▀  ▀██   ▀██  ▀██   ███",
            ],
            Self::Medium => &[
                " ▄█████  ▄███▄  ██████▄  ▄███▄  ██████▄  ▄███▄ ",
                "██      ██   ██ ██   ██ ██      ██   ██ ██   ██",
                "█████   ██   ██ ██████▀ ██  ███ ██████▀ ███████",
                "██      ██   ██ ██ ▀██▄ ██   ██ ██ ▀██▄ ██   ██",
                "██       ▀███▀  ██   ▀█  ▀███▀  ██   ▀█ ██   ██",
            ],
            Self::Small => &[
                "█████ █████ ████  █████ ████  █████",
                "█     █   █ █   █ █     █   █ █   █",
                "████  █   █ ████  █  ██ ████  █████",
                "█     █   █ █  █  █   █ █  █  █   █",
                "█     █████ █   █ █████ █   █ █   █",
            ],
            Self::Compact => &[
                "███ ███ ███ ███ ███ ███",
                "██  █ █ ██  █   ██  █ █",
                "█   ███ █ █ ███ █ █ █ █",
            ],
            Self::SingleLine => &[WORDMARK],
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

#[cfg(test)]
pub(in crate::tui) fn wordmark_rows(tier: WordmarkTier, icon_mode: IconMode) -> Vec<String> {
    tier.rows()
        .iter()
        .map(|row| {
            if icon_mode == IconMode::Ascii {
                row.replace([BLOCK_CELL, '▀', '▄'], "#")
            } else {
                (*row).to_owned()
            }
        })
        .collect()
}

pub(in crate::tui) fn version_label() -> String {
    format!("v{} beta", env!("CARGO_PKG_VERSION"))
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

// The top two rows of each silhouette are reserved even between strikes.
const FULL_ANVIL: [&str; 7] = [
    "                     ",
    "                     ",
    "▀████████████████████",
    "  ▀███████████████▀  ",
    "      ▀████████▀     ",
    "       ▄██████▄      ",
    "    ▄████████████▄   ",
];
const COMPACT_ANVIL: [&str; 5] = [
    "               ",
    "               ",
    "▀██████████████",
    "    ▀█████▀    ",
    "  ▄██████████▄ ",
];

// Horizontal offsets from the strike and row within the reserved space.
const SPARKS: [[(i16, usize); 3]; 6] = [
    [(-1, 1), (0, 1), (1, 1)],
    [(-2, 1), (0, 0), (2, 1)],
    [(-3, 0), (1, 0), (3, 0)],
    [(-4, 0), (2, 0), (5, 0)],
    [(-5, 1), (2, 0), (6, 1)],
    [(-7, 1), (3, 1), (7, 1)],
];

fn spark(mode: IconMode, palette: ThemePalette, step: usize) -> Span<'static> {
    let glyph = if mode == IconMode::Ascii {
        ["*", "+", "."]
    } else {
        ["✦", "✧", "·"]
    }[step / 2];
    let light = matches!(color_rgb(palette.composer_bg), Some((_, g, _)) if g > 128);
    let gold = if light {
        Color::Rgb(160, 91, 0)
    } else {
        Color::Rgb(255, 204, 74)
    };
    let color = blend_colors(palette.composer_bg, gold, step as u16, 8).unwrap_or(gold);
    Span::styled(glyph, Style::default().fg(color))
}

fn styled_version_line(
    width: u16,
    decorate: bool,
    mode: IconMode,
    palette: ThemePalette,
) -> Line<'static> {
    let mut label = version_label();
    if label.len() > usize::from(width) {
        label.truncate(
            concat!("v", env!("CARGO_PKG_VERSION"))
                .len()
                .min(width.into()),
        );
    }
    let flank = decorate && label.len() + 4 <= usize::from(width) && label.ends_with(" beta");
    let version = Span::styled(label, palette.muted_style());
    if flank {
        let star = spark(mode, palette, 0);
        Line::from(vec![
            star.clone(),
            Span::raw(" "),
            version,
            Span::raw(" "),
            star,
        ])
    } else {
        Line::from(version)
    }
}

fn anvil_lines(
    rows: &[&str],
    mode: IconMode,
    palette: ThemePalette,
    elapsed: Duration,
) -> Vec<Line<'static>> {
    let step = usize::from(pulse_step(elapsed));
    rows.iter()
        .enumerate()
        .map(|(y, row)| {
            if y < 2 {
                let width = row.len();
                let mut spans = Vec::new();
                let mut cursor = 0;
                if let Some(frame) = SPARKS.get(step) {
                    for &(dx, sy) in frame {
                        if sy == y {
                            let x = (width as i16 / 2 + dx) as usize;
                            spans.push(Span::raw(" ".repeat(x - cursor)));
                            spans.push(spark(mode, palette, step));
                            cursor = x + 1;
                        }
                    }
                }
                spans.push(Span::raw(" ".repeat(width - cursor)));
                Line::from(spans)
            } else {
                let color = row_color(palette.accent, elapsed, y - 2, rows.len() - 2);
                let text = if mode == IconMode::Ascii {
                    row.replace(['█', '▀', '▄'], "#")
                } else {
                    row.to_string()
                };
                Line::from(Span::styled(
                    text,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ))
            }
        })
        .collect()
}

fn lettering_line(row: &str, mode: IconMode, color: Color, chiseled: bool) -> Line<'static> {
    let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    let edge = style.fg(blend_colors(Color::White, color, 1, 8).unwrap_or(color));
    let mut spans = Vec::new();
    let mut start = 0;
    let mut push = |text: &str, style| {
        let text = if mode == IconMode::Ascii {
            text.replace(['█', '▀', '▄'], "#")
        } else {
            text.to_owned()
        };
        spans.push(Span::styled(text, style));
    };
    if chiseled {
        for (index, ch) in row.match_indices(['▀', '▄']) {
            if index > start {
                push(&row[start..index], style);
            }
            push(ch, edge);
            start = index + ch.len();
        }
    }
    if start < row.len() {
        push(&row[start..], style);
    }
    Line::from(spans)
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

fn row_color(accent: Color, elapsed: Duration, row: usize, height: usize) -> Color {
    let last = height.saturating_sub(1).max(1) as u32;
    let gradient = 100 * last - 18 * row as u32;
    let brightness = gradient * u32::from(pulse_brightness_percent(elapsed));
    let divisor = 10_000 * last;
    if brightness == divisor {
        return accent;
    }
    let Some((red, green, blue)) = color_rgb(accent) else {
        return accent;
    };
    let scale = |channel: u8| ((u32::from(channel) * brightness + divisor / 2) / divisor) as u8;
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

    let mut slack = area
        .height
        .saturating_sub(1 + message_height + selected_tier.map_or(0, WordmarkTier::height));
    let mut lines = Vec::new();
    let anvil = [FULL_ANVIL.as_slice(), COMPACT_ANVIL.as_slice()]
        .into_iter()
        .find(|rows| rows[0].len() <= usize::from(area.width) && rows.len() < usize::from(slack));
    if let Some(rows) = anvil {
        lines.extend(anvil_lines(rows, icon_mode, palette, elapsed));
        lines.push(blank_line());
        slack -= rows.len() as u16 + 1;
    }
    if let Some(tier) = selected_tier {
        let rows = tier.rows();
        for (index, row) in rows.iter().enumerate() {
            let color = row_color(palette.accent, elapsed, index, rows.len());
            lines.push(lettering_line(row, icon_mode, color, rows.len() >= 7));
        }
        if slack > 0 {
            lines.push(blank_line());
            slack -= 1;
        }
    }
    lines.push(styled_version_line(
        area.width,
        anvil.is_none(),
        icon_mode,
        palette,
    ));
    if message.is_some() && slack > 0 {
        lines.push(blank_line());
    }
    lines.extend(message_lines.into_iter().take(usize::from(area.height - 1)));
    let lines: Vec<_> = lines
        .into_iter()
        .map(|line| centered_line(area.width, line))
        .collect();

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
        for (tier, (width, height, glyph, gap)) in WordmarkTier::ORDER.into_iter().zip([
            (100, 11, 15, 2),
            (82, 9, 12, 2),
            (64, 7, 9, 2),
            (47, 5, 7, 1),
            (35, 5, 5, 1),
            (23, 3, 3, 1),
            (6, 1, 6, 0),
        ]) {
            let rows = wordmark_rows(tier, IconMode::Unicode);
            let ascii = wordmark_rows(tier, IconMode::Ascii);
            assert_eq!(rows, wordmark_rows(tier, IconMode::Nerd));
            assert_eq!(rows.len(), height);
            let layout = |w, h| {
                build_empty_dashboard_stack(
                    area(w, h),
                    None,
                    IconMode::Unicode,
                    ThemePalette::default_theme(),
                    Duration::ZERO,
                )
            };
            let w = width as u16;
            let h = height as u16 + 1;
            assert_eq!(layout(w, h).tier, Some(tier));
            assert_ne!(layout(w - 1, h).tier, Some(tier));
            assert_ne!(layout(w, h - 1).tier, Some(tier));
            let centered = layout(w + 4, h + 5);
            assert_eq!(centered.top_offset, 2);
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(text_display_width(row), width);
                assert_eq!(centered.lines[i].to_string(), format!("  {row}"));
                assert_eq!(ascii[i], row.replace(['█', '▀', '▄'], "#"));
                assert!(ascii[i].is_ascii());
            }
            if gap == 0 {
                assert_eq!(ascii, ["Forgra"]);
            } else {
                for x in 0..width {
                    let ink = ascii.iter().any(|row| row.as_bytes()[x] == b'#');
                    assert_eq!(ink, x % (glyph + gap) < glyph);
                }
            }
        }
    }

    #[test]
    fn anvil_frames_keep_geometry_and_fade_across_themes_and_modes() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ] {
            for mode in [IconMode::Unicode, IconMode::Nerd, IconMode::Ascii] {
                for (width, height, art) in [
                    (21, 10, FULL_ANVIL.as_slice()),
                    (15, 8, COMPACT_ANVIL.as_slice()),
                ] {
                    let layout = |step| {
                        build_empty_dashboard_stack(
                            area(width, height),
                            None,
                            mode,
                            palette,
                            ms(step * 240_u64),
                        )
                    };
                    let peak = layout(0);
                    assert_eq!(peak.lines, layout(10).lines);
                    assert_eq!(peak.height, height);
                    assert_eq!(peak.tier, Some(WordmarkTier::SingleLine));
                    assert_eq!(trimmed_texts(&peak).last(), Some(&version_label()));
                    let mut previous = None;
                    for step in 0..10 {
                        let stack = layout(step);
                        assert_eq!(stack.top_offset, 0);
                        assert_eq!(stack.height, height);
                        assert_eq!(line_texts(&stack)[2..], line_texts(&peak)[2..]);
                        assert_eq!(stack.lines.last(), peak.lines.last());
                        assert!(
                            stack.lines[..art.len()]
                                .iter()
                                .all(|line| line.width() == usize::from(width))
                        );
                        if mode == IconMode::Ascii {
                            assert!(line_texts(&stack).iter().all(|row| row.is_ascii()));
                        }
                        let sky = &stack.lines[..2];
                        let particles: Vec<_> = sky
                            .iter()
                            .flat_map(|line| &line.spans)
                            .filter(|span| !span.content.trim().is_empty())
                            .collect();
                        if step >= 6 {
                            assert!(particles.is_empty());
                            continue;
                        }
                        assert_eq!(particles.len(), 3);
                        let color = particles[0].style.fg.unwrap();
                        assert!(particles.iter().all(|span| span.style.fg == Some(color)));
                        let (r, g, b) = color_rgb(color).unwrap();
                        assert!(r > g && g > b);
                        let (_, bg, _) = color_rgb(palette.composer_bg).unwrap();
                        let contrast = g.abs_diff(bg);
                        assert!(previous.is_none_or(|last| contrast < last));
                        previous = Some(contrast);
                        for (dx, y) in SPARKS[step as usize] {
                            let x = (width as i16 / 2 + dx) as usize;
                            assert_ne!(sky[y].to_string().chars().nth(x), Some(' '));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn decoration_yields_to_lettering_and_complete_version() {
        let layout = |width, height| {
            build_empty_dashboard_stack(
                area(width, height),
                None,
                IconMode::Ascii,
                ThemePalette::dark(),
                ms(0),
            )
        };
        for (height, rows) in [(16, 7), (15, 5), (14, 5), (13, 0)] {
            let stack = layout(64, height);
            assert_eq!(stack.tier, Some(WordmarkTier::Standard));
            let text = trimmed_texts(&stack);
            if rows == 0 {
                assert_eq!(text.last(), Some(&format!("* {} *", version_label())));
            } else {
                assert!(text[rows].is_empty());
                assert_eq!(
                    text[rows + 1],
                    wordmark_rows(WordmarkTier::Standard, IconMode::Ascii)[0].trim()
                );
            }
        }
        let label = version_label();
        let numeric = label.strip_suffix(" beta").unwrap();
        for width in 1..label.len() + 4 {
            let text = trimmed_texts(&layout(width as u16, 1));
            assert_eq!(
                text[0],
                if width >= label.len() {
                    &label
                } else {
                    &numeric[..width.min(numeric.len())]
                }
            );
        }
    }

    #[test]
    fn version_line_uses_compile_time_package_version() {
        assert_eq!(
            version_label(),
            format!("v{} beta", env!("CARGO_PKG_VERSION"))
        );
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
        assert_eq!(full_with_spacer.tier, Some(WordmarkTier::Small));
        assert_eq!(full_with_spacer.height, 7);
        assert!(trimmed_texts(&full_with_spacer)[5].is_empty());

        let full_without_spacer = build_empty_dashboard_stack(
            area(40, 6),
            None,
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(full_without_spacer.tier, Some(WordmarkTier::Small));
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
        assert_eq!(full_spacerless.tier, Some(WordmarkTier::Small));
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
        assert_eq!(full_one_spacer.tier, Some(WordmarkTier::Small));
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
        assert_eq!(full_both_spacers.tier, Some(WordmarkTier::Small));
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
            vec![format!("✦ {} ✦", version_label()), message.to_owned()]
        );

        let version_only = build_empty_dashboard_stack(
            area(40, 1),
            Some(message),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(version_only.tier, None);
        assert_eq!(
            trimmed_texts(&version_only),
            vec![format!("✦ {} ✦", version_label())]
        );

        let narrow = build_empty_dashboard_stack(
            area(5, 20),
            Some("No dashboard tasks in the last 1h"),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(narrow.tier, None);
        let narrow_texts = trimmed_texts(&narrow);
        assert_eq!(narrow_texts[0], &version_label()[..5]);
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
        assert_eq!(trimmed_texts(&narrow_empty), vec![&version_label()[..5]]);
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
        assert_eq!(centered_without_message.tier, Some(WordmarkTier::Small));
        assert_eq!(centered_without_message.height, 7);
        assert_eq!(centered_without_message.top_offset, 1);
        let texts = line_texts(&centered_without_message);
        assert_eq!(texts[0].chars().take_while(|ch| *ch == ' ').count(), 3);
        assert_eq!(texts[6].chars().take_while(|ch| *ch == ' ').count(), 13);

        let centered_with_message = build_empty_dashboard_stack(
            area(41, 9),
            Some("No dashboard tasks"),
            IconMode::Unicode,
            palette,
            Duration::ZERO,
        );
        assert_eq!(centered_with_message.tier, Some(WordmarkTier::Small));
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
        assert_eq!(wrapped_texts[1], format!("✦ {} ✦", version_label()));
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

        let peak = [200, 191, 182, 173, 164];
        let trough = [188, 180, 171, 163, 154];
        for row in 0..5 {
            let full_style = block_style(&full.lines[row], BLOCK_CELL);
            assert_eq!(
                full_style.fg,
                Some(row_color(palette.accent, Duration::ZERO, row, 5))
            );
            assert!(matches!(full_style.fg, Some(Color::Rgb(r, _, _)) if r == peak[row]));
            assert!(full_style.add_modifier.contains(Modifier::BOLD));
            let dim_style = block_style(&dim.lines[row], BLOCK_CELL);
            assert!(matches!(dim_style.fg, Some(Color::Rgb(r, _, _)) if r == trough[row]));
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
    fn wordmark_gradient_tracks_theme_at_both_pulse_extremes() {
        for palette in [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            style_probe_palette(),
        ] {
            let (r, g, b) = color_rgb(palette.accent).unwrap();
            for (elapsed, pulse) in [(ms(0), 100), (ms(1200), 94)] {
                let stack = build_empty_dashboard_stack(
                    area(64, 8),
                    None,
                    IconMode::Unicode,
                    palette,
                    elapsed,
                );
                for (row, shade) in [100, 97, 94, 91, 88, 85, 82].into_iter().enumerate() {
                    let scale = |c: u8| ((i32::from(c) * shade * pulse + 5000) / 10000) as u8;
                    let color = block_style(&stack.lines[row], BLOCK_CELL).fg.unwrap();
                    assert_eq!(color_rgb(color), Some((scale(r), scale(g), scale(b))));
                }
            }
        }
        assert_eq!(row_color(Color::Reset, ms(1200), 6, 7), Color::Reset);
    }

    #[test]
    fn pulse_helpers_cycle_brightness_and_fall_back_for_unresolved_colors() {
        let pulse_color_for_elapsed = |accent, elapsed| row_color(accent, elapsed, 0, 1);
        let accent = Color::Rgb(200, 100, 50);
        assert_eq!(pulse_brightness_percent(Duration::ZERO), 100);
        assert_eq!(pulse_brightness_percent(ms(1_200)), 94);
        assert_eq!(pulse_brightness_percent(ms(2_400)), 100);

        let steps = (0..10)
            .map(|index| pulse_brightness_percent(ms(index * 240)))
            .collect::<Vec<_>>();
        assert_eq!(steps, vec![100, 99, 98, 97, 96, 94, 96, 97, 98, 99]);
        assert_eq!(steps.iter().min(), Some(&94));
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
            Color::Rgb(188, 94, 47)
        );
        assert_eq!(pulse_color_for_elapsed(accent, ms(2_400)), accent);
        assert_eq!(
            pulse_color_for_elapsed(Color::Cyan, ms(1_200)),
            Color::Rgb(0, 160, 160)
        );
        assert_eq!(
            pulse_color_for_elapsed(Color::Reset, ms(1_200)),
            Color::Reset
        );
        assert_eq!(pulse_elapsed_from_unix_nanos(2_634_567_890), ms(234));
    }
}
