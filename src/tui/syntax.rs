use camino::Utf8Path;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};

use super::config::ThemePalette;
use crate::runtime_config::tui_document::ColorValue;

pub(crate) mod engine;

#[allow(unused_imports)]
pub(super) use self::engine::{
    SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT, find_syntax_by_names, is_plain_text, syntax_for_language,
    syntax_for_path, syntax_for_path_and_lines, syntax_set, syntax_theme,
};

pub(super) fn highlight_lines_with_backgrounds(
    path: Option<&Utf8Path>,
    lines: &[String],
    palette: ThemePalette,
    backgrounds: &[Option<Color>],
) -> Vec<Vec<Span<'static>>> {
    engine::highlight_lines_for_path(path, lines, palette.markdown_light_syntax)
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            highlighted_line_to_spans(line, palette, backgrounds.get(index).copied().flatten())
        })
        .collect()
}

pub(super) fn highlight_lines(
    path: Option<&Utf8Path>,
    lines: &[String],
    palette: ThemePalette,
    background: Option<Color>,
) -> Vec<Vec<Span<'static>>> {
    engine::highlight_lines_for_path(path, lines, palette.markdown_light_syntax)
        .into_iter()
        .map(|line| highlighted_line_to_spans(line, palette, background))
        .collect()
}

pub(super) fn highlighted_file_text(
    path: &Utf8Path,
    lines: &[String],
    palette: ThemePalette,
) -> Text<'static> {
    let width = lines.len().max(1).to_string().len();
    let highlighted = highlight_lines(Some(path), lines, palette, None);
    Text::from(
        highlighted
            .into_iter()
            .enumerate()
            .map(|(index, spans)| {
                let mut line = vec![Span::styled(
                    format!("{:>width$} ", index + 1),
                    Style::default().fg(palette.muted),
                )];
                line.extend(spans);
                Line::from(line)
            })
            .collect::<Vec<_>>(),
    )
}

pub(super) fn highlighted_file_text_without_line_numbers(
    path: &Utf8Path,
    lines: &[String],
    palette: ThemePalette,
) -> Text<'static> {
    Text::from(
        highlight_lines(Some(path), lines, palette, None)
            .into_iter()
            .map(Line::from)
            .collect::<Vec<_>>(),
    )
}

pub(super) fn highlight_code_lines(
    language: Option<&str>,
    lines: &[String],
    palette: ThemePalette,
) -> Vec<Vec<Span<'static>>> {
    engine::highlight_lines_for_language(language, lines, palette.markdown_light_syntax)
        .into_iter()
        .map(|line| highlighted_line_to_spans(line, palette, None))
        .collect()
}

pub(super) fn style_with_bg(style: Style, background: Option<Color>) -> Style {
    if let Some(background) = background {
        style.bg(background)
    } else {
        style
    }
}

fn highlighted_line_to_spans(
    line: engine::HighlightedLine,
    palette: ThemePalette,
    background: Option<Color>,
) -> Vec<Span<'static>> {
    line.spans
        .into_iter()
        .map(|span| {
            let base = match span.style.fg {
                Some(color) => Style::default().fg(color_to_ratatui(color)),
                None => palette.text_style(),
            };
            Span::styled(span.text, style_with_bg(base, background))
        })
        .collect()
}

fn color_to_ratatui(value: ColorValue) -> Color {
    match value {
        ColorValue::Reset => Color::Reset,
        ColorValue::Black => Color::Black,
        ColorValue::Red => Color::Red,
        ColorValue::Green => Color::Green,
        ColorValue::Yellow => Color::Yellow,
        ColorValue::Blue => Color::Blue,
        ColorValue::Magenta => Color::Magenta,
        ColorValue::Cyan => Color::Cyan,
        ColorValue::Gray => Color::Gray,
        ColorValue::DarkGray => Color::DarkGray,
        ColorValue::LightRed => Color::LightRed,
        ColorValue::LightGreen => Color::LightGreen,
        ColorValue::LightYellow => Color::LightYellow,
        ColorValue::LightBlue => Color::LightBlue,
        ColorValue::LightMagenta => Color::LightMagenta,
        ColorValue::LightCyan => Color::LightCyan,
        ColorValue::White => Color::White,
        ColorValue::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(source: &str) -> Vec<String> {
        source.lines().map(str::to_owned).collect()
    }

    fn distinct_fg(spans: &[Vec<Span<'static>>]) -> Vec<Color> {
        let mut colors = Vec::new();
        for span in spans.iter().flatten() {
            if let Some(fg) = span.style.fg
                && !colors.contains(&fg)
            {
                colors.push(fg);
            }
        }
        colors
    }

    fn distinct_text_fg(text: &Text<'static>) -> Vec<Color> {
        let mut colors = Vec::new();
        for span in text.lines.iter().flat_map(|line| &line.spans) {
            if let Some(fg) = span.style.fg
                && !colors.contains(&fg)
            {
                colors.push(fg);
            }
        }
        colors
    }

    #[test]
    fn oversized_lines_fall_back_to_plain_text_preserving_background() {
        let palette = ThemePalette::light();
        let long = format!(
            "int value = {}; // {}",
            "9".repeat(SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT + 1),
            "x".repeat(16)
        );
        assert!(long.len() > SYNTAX_HIGHLIGHT_LINE_BYTE_LIMIT);
        let lines = vec!["int value = 42;".to_owned(), long.clone()];
        let background = Color::Rgb(10, 20, 30);
        let backgrounds = vec![None, Some(background)];
        let spans = highlight_lines_with_backgrounds(
            Some(Utf8Path::new("sample.cpp")),
            &lines,
            palette,
            &backgrounds,
        );
        assert_eq!(spans.len(), 2);
        assert!(
            distinct_fg(&spans[..1]).len() >= 2,
            "short line should remain highlighted: {:?}",
            spans[0]
        );
        assert_eq!(spans[1].len(), 1);
        assert_eq!(spans[1][0].content.as_ref(), long);
        assert_eq!(
            spans[1][0].style,
            style_with_bg(palette.text_style(), Some(background))
        );
    }

    #[test]
    fn plain_text_and_unknown_files_use_palette_text_style_across_themes() {
        let palettes = [
            ThemePalette::default_theme(),
            ThemePalette::dark(),
            ThemePalette::light(),
            ThemePalette::high_contrast(),
        ];
        for palette in palettes {
            for path in ["notes.txt", "mystery.unknown"] {
                let lines = lines_of("class Example { int value = 42; }\n");
                assert!(
                    syntax_for_path_and_lines(Some(Utf8Path::new(path)), &lines).is_none(),
                    "{path} should resolve to plain text"
                );
                let spans = highlight_lines(Some(Utf8Path::new(path)), &lines, palette, None);
                assert_eq!(spans.len(), 1);
                assert_eq!(spans[0].len(), 1);
                assert_eq!(spans[0][0].style, palette.text_style());

                let background = Some(Color::Rgb(20, 30, 40));
                let spans = highlight_lines_with_backgrounds(
                    Some(Utf8Path::new(path)),
                    &lines,
                    palette,
                    &[background],
                );
                assert_eq!(
                    spans[0][0].style,
                    style_with_bg(palette.text_style(), background)
                );

                let text = highlighted_file_text(Utf8Path::new(path), &lines, palette);
                let content = text.lines[0].spans.last().expect("content span");
                assert_eq!(content.style, palette.text_style());
            }
        }
    }

    #[test]
    fn light_and_dark_themes_produce_distinct_token_colors() {
        let lines = lines_of("namespace demo {\nclass Widget { public: int value = 42; };\n}\n");
        let light = highlight_code_lines(Some("cpp"), &lines, ThemePalette::light());
        let dark = highlight_code_lines(Some("cpp"), &lines, ThemePalette::dark());
        assert_ne!(distinct_fg(&light), distinct_fg(&dark));

        let light_file =
            highlighted_file_text(Utf8Path::new("widget.cpp"), &lines, ThemePalette::light());
        let dark_file =
            highlighted_file_text(Utf8Path::new("widget.cpp"), &lines, ThemePalette::dark());
        assert_ne!(distinct_text_fg(&light_file), distinct_text_fg(&dark_file));

        let plain_light = highlight_code_lines(Some("text"), &lines, ThemePalette::light());
        assert_eq!(plain_light[0][0].style, ThemePalette::light().text_style());
    }

    #[test]
    fn highlighted_file_text_prepends_muted_right_aligned_line_numbers() {
        let palette = ThemePalette::dark();
        let lines = (1..=10)
            .map(|n| format!("let x_{n}: i32 = {n};"))
            .collect::<Vec<_>>();
        let text = highlighted_file_text(Utf8Path::new("sample.rs"), &lines, palette);
        assert_eq!(text.lines.len(), 10);

        let first = &text.lines[0].spans;
        assert_eq!(first[0].content.as_ref(), " 1 ");
        assert_eq!(first[0].style, Style::default().fg(palette.muted));
        let first_body = first[1..]
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(first_body, lines[0]);

        let last = &text.lines[9].spans;
        assert_eq!(last[0].content.as_ref(), "10 ");
        assert_eq!(last[0].style, Style::default().fg(palette.muted));
        let last_body = last[1..]
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(last_body, lines[9]);
        assert!(distinct_text_fg(&text).len() >= 3);
    }

    #[test]
    fn highlighted_file_text_without_line_numbers_preserves_tokens_without_gutter() {
        let palette = ThemePalette::dark();
        let lines = vec!["fn main() { let x = 42; }".to_owned(), String::new()];
        let text =
            highlighted_file_text_without_line_numbers(Utf8Path::new("sample.rs"), &lines, palette);
        assert_eq!(text.lines.len(), 2);

        let reconstructed = text.lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(reconstructed, lines[0]);
        assert!(text.lines[1].spans.is_empty());
        assert!(distinct_text_fg(&text).len() >= 2);
    }

    #[test]
    fn highlight_lines_and_style_with_bg_preserve_uniform_and_per_line_backgrounds() {
        let palette = ThemePalette::dark();
        let lines = vec![
            "fn main() {".to_owned(),
            "    let x = 42;".to_owned(),
            "}".to_owned(),
        ];
        let bg_a = Color::Rgb(12, 34, 56);
        let bg_b = Color::Rgb(65, 43, 21);

        let base_style = Style::default().fg(Color::Cyan);
        assert_eq!(style_with_bg(base_style, None), base_style);
        assert_eq!(style_with_bg(base_style, Some(bg_a)), base_style.bg(bg_a));

        let uniform = highlight_lines(
            Some(Utf8Path::new("sample.rs")),
            &lines,
            palette,
            Some(bg_a),
        );
        assert_eq!(uniform.len(), 3);
        for line_spans in &uniform {
            assert!(!line_spans.is_empty());
            assert!(line_spans.iter().all(|span| span.style.bg == Some(bg_a)));
        }

        let per_line = highlight_lines_with_backgrounds(
            Some(Utf8Path::new("sample.rs")),
            &lines,
            palette,
            &[Some(bg_a), Some(bg_b)],
        );
        assert_eq!(per_line.len(), 3);
        assert!(per_line[0].iter().all(|span| span.style.bg == Some(bg_a)));
        assert!(per_line[1].iter().all(|span| span.style.bg == Some(bg_b)));
        assert!(per_line[2].iter().all(|span| span.style.bg.is_none()));
    }
}
