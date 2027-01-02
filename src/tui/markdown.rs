use super::*;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

mod ansi;
mod fences;
mod layout;
pub(super) mod navigation;
pub(super) use layout::*;
mod mermaid;
mod reference;
pub(crate) use reference::windows_destination;
mod renderer;
pub(super) use renderer::bare_urls;
pub(crate) use renderer::markdown_options;
mod table;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkdownPreviewOptions {
    pub(super) max_width: Option<usize>,
    pub(super) ascii: bool,
    pub(super) color: bool,
}

impl Default for MarkdownPreviewOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            ascii: false,
            color: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MarkdownPreviewCacheKey {
    pub(super) source_hash: u64,
    pub(super) max_width: Option<usize>,
    pub(super) ascii: bool,
    pub(super) color: bool,
    pub(super) palette: ThemePalette,
}

#[derive(Debug, Clone)]
pub(super) struct MarkdownPreviewCache {
    pub(super) key: MarkdownPreviewCacheKey,
    pub(super) preview: std::sync::Arc<MarkdownPreviewText>,
    pub(super) wrapped: Option<(u16, std::sync::Arc<Text<'static>>)>,
}

impl MarkdownPreviewCache {
    pub(super) fn wrapped_text(&mut self, width: u16) -> std::sync::Arc<Text<'static>> {
        if let Some((cached_width, wrapped)) = &self.wrapped
            && *cached_width == width
        {
            return std::sync::Arc::clone(wrapped);
        }
        let wrapped = std::sync::Arc::new(soft_wrap_text(&self.preview.text, width));
        self.wrapped = Some((width, std::sync::Arc::clone(&wrapped)));
        wrapped
    }
}

#[derive(Debug, Clone)]
pub(super) struct MarkdownPreviewText {
    pub(super) text: Text<'static>,
    pub(super) layout: Vec<Vec<Run>>,
    pub(super) source_lines: Vec<String>,
    pub(super) line_source_spans: Vec<Option<MarkdownSourceLineSpan>>,
    /// Source lines where a recovered outer `markdown` fence has no
    /// intended closer; their final line is content, not a fence.
    pub(super) recovered_unclosed_starts: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkdownSourceLineSpan {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl MarkdownSourceLineSpan {
    fn merge(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

pub(super) fn assistant_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    renderer::MarkdownRenderer::new(palette, options).render_with_source_spans(source)
}

#[cfg(test)]
pub(super) fn assistant_markdown_text(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> Text<'static> {
    assistant_preview(source, palette, options).text
}

#[cfg(test)]
pub(super) fn markdown_preview_text(
    lines: &[String],
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> Text<'static> {
    let source = markdown_source(lines);
    renderer::MarkdownRenderer::new(palette, options).render(&source)
}

pub(super) fn subtask_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    height: usize,
) -> MarkdownPreviewText {
    let mut renderer = renderer::MarkdownRenderer::new(palette, options);
    renderer.diagram_height = Some(height);
    renderer.render_with_source_spans(source)
}

pub(super) fn forecast_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    let mut renderer = renderer::MarkdownRenderer::new(palette, options);
    renderer.forecast = true;
    renderer.render_with_source_spans(source)
}

pub(super) fn markdown_preview_text_with_source_map(
    lines: &[String],
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    let source = markdown_source(lines);
    renderer::MarkdownRenderer::new(palette, options).render_with_source_spans(&source)
}

pub(super) fn markdown_preview_cache_key(
    lines: &[impl Hash],
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewCacheKey {
    let mut hasher = DefaultHasher::new();
    lines.hash(&mut hasher);
    MarkdownPreviewCacheKey {
        source_hash: hasher.finish(),
        max_width: options.max_width,
        ascii: options.ascii,
        color: options.color,
        palette,
    }
}

pub(super) fn is_markdown_path(path: &Utf8Path) -> bool {
    matches!(
        path.extension().map(str::to_ascii_lowercase).as_deref(),
        Some("md" | "markdown")
    )
}

pub(super) fn render_mermaid_lines(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> std::result::Result<Vec<Line<'static>>, mermaid_text::Error> {
    mermaid::render_mermaid_lines(source, palette, options)
}

pub(super) fn ansi_sgr_lines(source: &str, base_style: Style) -> Vec<Line<'static>> {
    ansi::ansi_sgr_lines(source, base_style)
}

fn markdown_source(lines: &[String]) -> String {
    lines.join("\n")
}

fn merge_optional_source_span(
    current: Option<MarkdownSourceLineSpan>,
    next: Option<MarkdownSourceLineSpan>,
) -> Option<MarkdownSourceLineSpan> {
    match (current, next) {
        (Some(current), Some(next)) => Some(current.merge(next)),
        (Some(current), None) => Some(current),
        (None, Some(next)) => Some(next),
        (None, None) => None,
    }
}
