use ratatui::text::Line;

use super::MarkdownPreviewOptions;
use super::ansi::ansi_sgr_lines;
use crate::tui::config::ThemePalette;

pub(super) const COMPLEX_FLOWCHART_STATEMENT_THRESHOLD: usize = 40;

pub(super) fn is_mermaid_language(language: Option<&str>) -> bool {
    language.is_some_and(|language| language.eq_ignore_ascii_case("mermaid"))
}

pub(super) fn fenced_source_lines(source: &str) -> Vec<String> {
    let mut lines = vec!["```mermaid".to_owned()];
    lines.extend(code_lines(source));
    lines.push("```".to_owned());
    lines
}

pub(super) fn render_mermaid_lines(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> std::result::Result<Vec<Line<'static>>, mermaid_text::Error> {
    let rendered =
        mermaid_text::render_with_options(source, &mermaid_render_options(source, options))?;
    Ok(ansi_sgr_lines(&rendered, palette.text_style()))
}

pub(super) fn mermaid_render_options(
    source: &str,
    options: MarkdownPreviewOptions,
) -> mermaid_text::RenderOptions {
    let mut render_options = mermaid_text::RenderOptions {
        max_width: options.max_width,
        ascii: options.ascii,
        color: options.color,
        ..Default::default()
    };

    if is_complex_flowchart(source) {
        render_options.max_width = None;
        render_options.backend = mermaid_text::layout::LayoutBackend::Native;
    }

    render_options
}

pub(super) fn is_complex_flowchart(source: &str) -> bool {
    matches!(
        mermaid_text::detect::detect(source),
        Ok(mermaid_text::detect::DiagramKind::Flowchart | mermaid_text::detect::DiagramKind::State)
    ) && flowchart_statement_count(source) >= COMPLEX_FLOWCHART_STATEMENT_THRESHOLD
}

fn flowchart_statement_count(source: &str) -> usize {
    source
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("%%")
                && !line.eq_ignore_ascii_case("end")
                && !line.starts_with("style ")
                && !line.starts_with("classDef ")
                && !line.starts_with("class ")
                && !line.starts_with("linkStyle ")
        })
        .count()
}

fn code_lines(source: &str) -> Vec<String> {
    let mut lines = source.split('\n').map(str::to_owned).collect::<Vec<_>>();
    if source.ends_with('\n') {
        lines.pop();
    }
    lines
}
