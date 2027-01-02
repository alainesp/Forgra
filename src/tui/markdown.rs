use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use camino::Utf8Path;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use uuid::Uuid;

use super::{SelectableTextPosition, ThemePalette, soft_wrap_text};
use crate::tui::syntax::highlight_code_lines;

mod ansi;
mod fences;
mod layout;
mod mermaid;
mod model;
pub(super) mod navigation;
mod reference;
mod renderer;
mod table;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(in crate::tui) use model::MarkdownLink;
pub(in crate::tui) use model::{
    DocumentLink, MarkdownPreviewOptions, MarkdownSourceLineSpan, Run, SharedLink,
};
pub(crate) use reference::windows_destination;
pub(super) use renderer::bare_urls;
pub(crate) use renderer::markdown_options;

use model::{
    MarkdownPosition, SemanticAnsiLine, SemanticColor, SemanticMarkdownDocument,
    SemanticMarkdownPalette, SemanticModifiers, SemanticSpan, SemanticStyle,
};

impl ThemePalette {
    pub(in crate::tui) fn document(self) -> Self {
        Self {
            accent: self.markdown_accent,
            renamed: self.markdown_renamed,
            warning: self.markdown_warning,
            ..self
        }
    }

    pub(super) fn sky(self) -> Color {
        self.markdown_link
    }
}

impl From<Color> for SemanticColor {
    fn from(color: Color) -> Self {
        match color {
            Color::Reset => Self::Reset,
            Color::Black => Self::Black,
            Color::Red => Self::Red,
            Color::Green => Self::Green,
            Color::Yellow => Self::Yellow,
            Color::Blue => Self::Blue,
            Color::Magenta => Self::Magenta,
            Color::Cyan => Self::Cyan,
            Color::Gray => Self::Gray,
            Color::DarkGray => Self::DarkGray,
            Color::LightRed => Self::LightRed,
            Color::LightGreen => Self::LightGreen,
            Color::LightYellow => Self::LightYellow,
            Color::LightBlue => Self::LightBlue,
            Color::LightMagenta => Self::LightMagenta,
            Color::LightCyan => Self::LightCyan,
            Color::White => Self::White,
            Color::Rgb(r, g, b) => Self::Rgb(r, g, b),
            Color::Indexed(index) => Self::Indexed(index),
        }
    }
}

impl From<SemanticColor> for Color {
    fn from(color: SemanticColor) -> Self {
        match color {
            SemanticColor::Reset => Self::Reset,
            SemanticColor::Black => Self::Black,
            SemanticColor::Red => Self::Red,
            SemanticColor::Green => Self::Green,
            SemanticColor::Yellow => Self::Yellow,
            SemanticColor::Blue => Self::Blue,
            SemanticColor::Magenta => Self::Magenta,
            SemanticColor::Cyan => Self::Cyan,
            SemanticColor::Gray => Self::Gray,
            SemanticColor::DarkGray => Self::DarkGray,
            SemanticColor::LightRed => Self::LightRed,
            SemanticColor::LightGreen => Self::LightGreen,
            SemanticColor::LightYellow => Self::LightYellow,
            SemanticColor::LightBlue => Self::LightBlue,
            SemanticColor::LightMagenta => Self::LightMagenta,
            SemanticColor::LightCyan => Self::LightCyan,
            SemanticColor::White => Self::White,
            SemanticColor::Rgb(r, g, b) => Self::Rgb(r, g, b),
            SemanticColor::Indexed(index) => Self::Indexed(index),
        }
    }
}

impl From<Modifier> for SemanticModifiers {
    fn from(modifier: Modifier) -> Self {
        if modifier.is_empty() {
            return Self::EMPTY;
        }
        let mut bits = 0u16;
        if modifier.contains(Modifier::BOLD) {
            bits |= Self::BOLD.bits();
        }
        if modifier.contains(Modifier::DIM) {
            bits |= Self::DIM.bits();
        }
        if modifier.contains(Modifier::ITALIC) {
            bits |= Self::ITALIC.bits();
        }
        if modifier.contains(Modifier::UNDERLINED) {
            bits |= Self::UNDERLINED.bits();
        }
        if modifier.contains(Modifier::SLOW_BLINK) {
            bits |= Self::SLOW_BLINK.bits();
        }
        if modifier.contains(Modifier::RAPID_BLINK) {
            bits |= Self::RAPID_BLINK.bits();
        }
        if modifier.contains(Modifier::REVERSED) {
            bits |= Self::REVERSED.bits();
        }
        if modifier.contains(Modifier::HIDDEN) {
            bits |= Self::HIDDEN.bits();
        }
        if modifier.contains(Modifier::CROSSED_OUT) {
            bits |= Self::CROSSED_OUT.bits();
        }
        Self::from_bits_truncate(bits)
    }
}

impl From<SemanticModifiers> for Modifier {
    fn from(modifiers: SemanticModifiers) -> Self {
        if modifiers.is_empty() {
            return Self::empty();
        }
        let mut out = Self::empty();
        if modifiers.contains(SemanticModifiers::BOLD) {
            out |= Self::BOLD;
        }
        if modifiers.contains(SemanticModifiers::DIM) {
            out |= Self::DIM;
        }
        if modifiers.contains(SemanticModifiers::ITALIC) {
            out |= Self::ITALIC;
        }
        if modifiers.contains(SemanticModifiers::UNDERLINED) {
            out |= Self::UNDERLINED;
        }
        if modifiers.contains(SemanticModifiers::SLOW_BLINK) {
            out |= Self::SLOW_BLINK;
        }
        if modifiers.contains(SemanticModifiers::RAPID_BLINK) {
            out |= Self::RAPID_BLINK;
        }
        if modifiers.contains(SemanticModifiers::REVERSED) {
            out |= Self::REVERSED;
        }
        if modifiers.contains(SemanticModifiers::HIDDEN) {
            out |= Self::HIDDEN;
        }
        if modifiers.contains(SemanticModifiers::CROSSED_OUT) {
            out |= Self::CROSSED_OUT;
        }
        out
    }
}

impl From<Style> for SemanticStyle {
    fn from(style: Style) -> Self {
        let mut semantic = Self::default().add_modifier(style.add_modifier.into());
        if let Some(fg) = style.fg {
            semantic = semantic.fg(fg.into());
        }
        if let Some(bg) = style.bg {
            semantic = semantic.bg(bg.into());
        }
        semantic
    }
}

impl From<SemanticStyle> for Style {
    fn from(style: SemanticStyle) -> Self {
        let mut out = Self::default().add_modifier(style.modifiers.into());
        if let Some(fg) = style.fg {
            out = out.fg(fg.into());
        }
        if let Some(bg) = style.bg {
            out = out.bg(bg.into());
        }
        out
    }
}

impl From<Span<'static>> for SemanticSpan {
    fn from(span: Span<'static>) -> Self {
        Self::styled(span.content.into_owned(), span.style.into())
    }
}

impl From<SemanticSpan> for Span<'static> {
    fn from(span: SemanticSpan) -> Self {
        Self::styled(span.content, span.style)
    }
}

impl From<SemanticAnsiLine> for Line<'static> {
    fn from(line: SemanticAnsiLine) -> Self {
        Self::from(line.spans.into_iter().map(Span::from).collect::<Vec<_>>())
    }
}

impl From<ThemePalette> for SemanticMarkdownPalette {
    fn from(palette: ThemePalette) -> Self {
        let doc = palette.document();
        Self {
            text: doc.text.into(),
            muted: doc.muted.into(),
            accent: doc.accent.into(),
            renamed: doc.renamed.into(),
            warning: doc.warning.into(),
            error: doc.error.into(),
            success: doc.success.into(),
            link: doc.sky().into(),
        }
    }
}

impl From<SemanticMarkdownDocument> for MarkdownPreviewText {
    fn from(doc: SemanticMarkdownDocument) -> Self {
        Self {
            text: Text::from(doc.lines.into_iter().map(Line::from).collect::<Vec<_>>()),
            layout: doc.layout,
            source_lines: doc.source_lines,
            line_source_spans: doc.line_source_spans,
            recovered_unclosed_starts: doc.recovered_unclosed_starts,
        }
    }
}

impl From<SelectableTextPosition> for MarkdownPosition {
    fn from(pos: SelectableTextPosition) -> Self {
        Self {
            row: pos.row,
            column: pos.column,
        }
    }
}

impl From<MarkdownPosition> for SelectableTextPosition {
    fn from(pos: MarkdownPosition) -> Self {
        Self {
            row: pos.row,
            column: pos.column,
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
    pub(super) preview: Arc<MarkdownPreviewText>,
    pub(super) wrapped: Option<(u16, Arc<Text<'static>>)>,
}

impl MarkdownPreviewCache {
    pub(super) fn wrapped_text(&mut self, width: u16) -> Arc<Text<'static>> {
        if let Some((cached_width, wrapped)) = &self.wrapped
            && *cached_width == width
        {
            return Arc::clone(wrapped);
        }
        let wrapped = Arc::new(soft_wrap_text(&self.preview.text, width));
        self.wrapped = Some((width, Arc::clone(&wrapped)));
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

impl MarkdownPreviewText {
    fn layout_ref(&self) -> layout::SemanticLayoutRef<'_> {
        layout::SemanticLayoutRef::new(
            &self.layout,
            &self.source_lines,
            &self.line_source_spans,
            &self.recovered_unclosed_starts,
        )
    }

    pub(in crate::tui) fn offset_at(
        &self,
        base: usize,
        pos: SelectableTextPosition,
    ) -> Option<usize> {
        self.layout_ref().offset_at(base, pos.into())
    }

    pub(in crate::tui) fn position_of(
        &self,
        base: usize,
        offset: usize,
    ) -> Option<SelectableTextPosition> {
        self.layout_ref().position_of(base, offset).map(Into::into)
    }

    pub(in crate::tui) fn link_at(&self, row: usize, column: usize) -> Option<String> {
        self.layout_ref().link_at(row, column)
    }

    pub(in crate::tui) fn copy_fragment(
        &self,
        base: usize,
        start: SelectableTextPosition,
        end: SelectableTextPosition,
        all: bool,
    ) -> String {
        self.layout_ref()
            .copy_fragment(base, start.into(), end.into(), all)
    }
}

pub(in crate::tui) fn document_links(
    documents: &[(usize, MarkdownPreviewText)],
) -> Vec<DocumentLink> {
    layout::collect_document_links(
        documents,
        |doc| doc.layout.as_slice(),
        |doc, base| doc.heading_rows(base),
    )
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct TaskLinkHit {
    pub area: Rect,
    pub task: (Uuid, String),
    pub tab: u64,
    pub link: SharedLink,
    pub anchor_row: Option<usize>,
}

impl DocumentLink {
    pub(in crate::tui) fn hit(
        &self,
        area: Rect,
        scroll: usize,
        tab: u64,
        task: Uuid,
        step: &str,
    ) -> Option<TaskLinkHit> {
        let y = self.row.checked_sub(scroll)?;
        if y >= area.height as usize || self.columns.end > area.width as usize {
            return None;
        }
        Some(TaskLinkHit {
            area: Rect::new(
                area.x + self.columns.start as u16,
                area.y + y as u16,
                self.columns.len() as u16,
                1,
            ),
            task: (task, step.into()),
            tab,
            link: self.link.clone(),
            anchor_row: self.anchor_row,
        })
    }
}

fn render_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    configure: impl FnOnce(&mut renderer::MarkdownRenderer<'_>),
) -> MarkdownPreviewText {
    let doc_palette = palette.document();
    let highlighter =
        |language: Option<&str>, lines: &[String], _semantic_palette: SemanticMarkdownPalette| {
            highlight_code_lines(language, lines, doc_palette)
                .into_iter()
                .map(|line| line.into_iter().map(SemanticSpan::from).collect())
                .collect()
        };
    let mut renderer = renderer::MarkdownRenderer::new(palette.into(), options)
        .with_code_highlighter(&highlighter);
    configure(&mut renderer);
    renderer.render_semantic(source).into()
}

pub(super) fn assistant_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    render_preview(source, palette, options, |_| {})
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
    markdown_preview_text_with_source_map(lines, palette, options).text
}

pub(super) fn subtask_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    height: usize,
) -> MarkdownPreviewText {
    render_preview(source, palette, options, |renderer| {
        renderer.diagram_height = Some(height);
    })
}

pub(super) fn forecast_preview(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    render_preview(source, palette, options, |renderer| {
        renderer.forecast = true;
    })
}

pub(super) fn markdown_preview_text_with_source_map(
    lines: &[String],
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> MarkdownPreviewText {
    let source = markdown_source(lines);
    render_preview(&source, palette, options, |_| {})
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

#[cfg(test)]
pub(super) fn render_mermaid_lines(
    source: &str,
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
) -> std::result::Result<Vec<Line<'static>>, mermaid_text::Error> {
    mermaid::render_mermaid_lines(source, palette.text_style().into(), options)
        .map(|lines| lines.into_iter().map(Line::from).collect())
}

pub(super) fn ansi_sgr_lines(source: &str, base_style: Style) -> Vec<Line<'static>> {
    ansi::ansi_sgr_lines(source, base_style.into())
        .into_iter()
        .map(Line::from)
        .collect()
}

fn markdown_source(lines: &[String]) -> String {
    lines.join("\n")
}
