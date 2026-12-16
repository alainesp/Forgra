use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};

use super::reference::LinkCapture;
use super::table::TableState;
use super::{
    MarkdownPreviewOptions, MarkdownPreviewText, MarkdownSourceLineSpan, merge_optional_source_span,
};
use super::{mermaid, render_mermaid_lines};
use crate::tui::config::ThemePalette;
use crate::tui::diff_view::highlight_code_lines;

#[derive(Debug)]
pub(super) struct MarkdownRenderer {
    palette: ThemePalette,
    options: MarkdownPreviewOptions,
    lines: Vec<Line<'static>>,
    line_source_spans: Vec<Option<MarkdownSourceLineSpan>>,
    current: Vec<Span<'static>>,
    current_source_span: Option<MarkdownSourceLineSpan>,
    event_source_span: Option<MarkdownSourceLineSpan>,
    source_line_starts: Vec<usize>,
    emphasis: usize,
    strong: usize,
    strikethrough: usize,
    heading: Option<HeadingLevel>,
    quote_depth: usize,
    lists: Vec<ListState>,
    pending_item_prefix: Option<String>,
    image_alt: Option<ImageAltCapture>,
    active_block: Option<ActiveBlock>,
}

#[derive(Debug)]
struct ListState {
    next_ordered: Option<u64>,
}

#[derive(Debug)]
enum ActiveBlock {
    Code(CodeBlockState),
    Table(TableState),
}

impl ActiveBlock {
    fn merge_source_span(&mut self, span: Option<MarkdownSourceLineSpan>) {
        match self {
            Self::Code(block) => {
                block.source_span = merge_optional_source_span(block.source_span, span);
            }
            Self::Table(table) => table.merge_source_span(span),
        }
    }
}

#[derive(Debug)]
struct CodeBlockState {
    language: Option<String>,
    source: String,
    source_span: Option<MarkdownSourceLineSpan>,
}

#[derive(Debug, Default)]
struct ImageAltCapture {
    alt: String,
}

impl ImageAltCapture {
    fn append(&mut self, text: &str) {
        self.alt.push_str(text);
    }

    fn label(self) -> String {
        image_label(&self.alt)
    }
}

impl MarkdownRenderer {
    pub(super) fn new(palette: ThemePalette, options: MarkdownPreviewOptions) -> Self {
        Self {
            palette,
            options,
            lines: Vec::new(),
            line_source_spans: Vec::new(),
            current: Vec::new(),
            current_source_span: None,
            event_source_span: None,
            source_line_starts: Vec::new(),
            emphasis: 0,
            strong: 0,
            strikethrough: 0,
            heading: None,
            quote_depth: 0,
            lists: Vec::new(),
            pending_item_prefix: None,
            image_alt: None,
            active_block: None,
        }
    }

    pub(super) fn render(self, source: &str) -> Text<'static> {
        self.render_with_source_spans(source).text
    }

    pub(super) fn render_assistant(self, source: &str) -> Text<'static> {
        self.render_source(source, true).text
    }

    pub(super) fn render_with_source_spans(self, source: &str) -> MarkdownPreviewText {
        self.render_source(source, false)
    }

    fn render_source(mut self, source: &str, assistant: bool) -> MarkdownPreviewText {
        let mut link = None;
        self.source_line_starts = source_line_starts(source);
        let source_lines = source.split('\n').map(str::to_owned).collect::<Vec<_>>();
        let mut parser = Parser::new_ext(source, markdown_options()).into_offset_iter();
        while let Some((event, range)) = parser.next() {
            let markup = &source[range.clone()];
            self.event_source_span = source_line_span_for_range(&self.source_line_starts, range);
            if assistant
                && self.image_alt.is_none()
                && let Some(suffix) = LinkCapture::observe(&mut link, &event, markup, |id| {
                    let definition = parser.reference_definitions().get(id)?;
                    Some(&source[definition.span.clone()])
                })
            {
                if let Some(table) = self.active_table_mut() {
                    table.append_reference(suffix);
                } else {
                    self.append_styled_text(&suffix, self.palette.muted_style());
                }
            }
            if self.active_block.is_some() {
                self.handle_active_block_event(event);
            } else {
                self.handle_event(event);
            }
        }
        self.event_source_span = None;
        self.flush_current_line();
        MarkdownPreviewText {
            text: Text::from(self.lines),
            source_lines,
            line_source_spans: self.line_source_spans,
        }
    }

    fn handle_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => self.append_text(&text),
            Event::Code(code) | Event::InlineMath(code) => self.append_inline_code(&code),
            Event::DisplayMath(math) => {
                self.push_blank_line();
                self.append_inline_code(&math);
                self.flush_current_line();
                self.push_blank_line();
            }
            Event::Html(html) | Event::InlineHtml(html) => self.append_text_preserving_lines(&html),
            Event::FootnoteReference(label) => self.append_text(&format!("[^{label}]")),
            Event::SoftBreak => self.append_text(" "),
            Event::HardBreak => self.flush_current_line(),
            Event::Rule => {
                self.push_blank_line();
                self.push_mapped_line(
                    Line::from(Span::styled("---", self.palette.muted_style())),
                    self.event_source_span,
                );
                self.push_blank_line();
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                self.append_styled_text(marker, self.palette.muted_style());
            }
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.push_blank_line();
                self.heading = Some(level);
                self.append_styled_text(
                    &format!("{} ", "#".repeat(heading_depth(level))),
                    self.heading_style(),
                );
            }
            Tag::BlockQuote(_) => {
                self.flush_current_line();
                self.quote_depth = self.quote_depth.saturating_add(1);
            }
            Tag::CodeBlock(kind) => {
                self.flush_current_line();
                self.active_block = Some(ActiveBlock::Code(CodeBlockState {
                    language: code_block_language(kind),
                    source: String::new(),
                    source_span: self.event_source_span,
                }));
            }
            Tag::List(first) => {
                self.flush_current_line();
                self.lists.push(ListState {
                    next_ordered: first,
                });
            }
            Tag::Item => {
                self.flush_current_line();
                self.pending_item_prefix = Some(self.next_list_marker());
            }
            Tag::Table(alignments) => {
                self.flush_current_line();
                self.active_block = Some(ActiveBlock::Table(TableState::new(
                    alignments,
                    self.event_source_span,
                )));
            }
            Tag::Emphasis => self.emphasis = self.emphasis.saturating_add(1),
            Tag::Strong => self.strong = self.strong.saturating_add(1),
            Tag::Strikethrough => self.strikethrough = self.strikethrough.saturating_add(1),
            Tag::Image { .. } => self.start_image_alt(),
            Tag::FootnoteDefinition(label) => {
                self.push_blank_line();
                self.append_styled_text(&format!("[^{label}]: "), self.palette.muted_style());
            }
            Tag::Paragraph
            | Tag::HtmlBlock
            | Tag::Link { .. }
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush_current_line();
                if self.lists.is_empty() {
                    self.push_blank_line();
                }
            }
            TagEnd::Heading(_) => {
                self.flush_current_line();
                self.heading = None;
                self.push_blank_line();
            }
            TagEnd::BlockQuote(_) => {
                self.flush_current_line();
                self.quote_depth = self.quote_depth.saturating_sub(1);
                if self.quote_depth == 0 && self.lists.is_empty() {
                    self.push_blank_line();
                }
            }
            TagEnd::HtmlBlock | TagEnd::FootnoteDefinition => {
                self.flush_current_line();
                self.push_blank_line();
            }
            TagEnd::List(_) => {
                self.flush_current_line();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.push_blank_line();
                }
            }
            TagEnd::Item => {
                self.flush_current_line();
                self.pending_item_prefix = None;
            }
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strikethrough = self.strikethrough.saturating_sub(1),
            TagEnd::Image => self.append_image_label_to_line(),
            TagEnd::CodeBlock
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell
            | TagEnd::Link
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn handle_active_block_event(&mut self, event: Event<'_>) {
        let is_code = matches!(self.active_block, Some(ActiveBlock::Code(_)));
        if let Some(block) = &mut self.active_block {
            block.merge_source_span(self.event_source_span);
        }
        if is_code {
            self.handle_code_block_event(event);
        } else {
            self.handle_table_event(event);
        }
    }

    fn handle_code_block_event(&mut self, event: Event<'_>) {
        match event {
            Event::End(TagEnd::CodeBlock) => {
                let Some(ActiveBlock::Code(block)) = self.active_block.take() else {
                    return;
                };
                self.render_code_block(block);
            }
            Event::Text(text)
            | Event::Code(text)
            | Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text) => {
                if let Some(block) = self.active_code_mut() {
                    block.source.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(block) = self.active_code_mut() {
                    block.source.push('\n');
                }
            }
            _ => {}
        }
    }

    fn handle_table_event(&mut self, event: Event<'_>) {
        match event {
            Event::End(TagEnd::Table) => {
                let Some(ActiveBlock::Table(table)) = self.active_block.take() else {
                    return;
                };
                self.render_table(table);
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                self.with_active_table(TableState::start_row)
            }
            Event::End(TagEnd::TableRow) => self.with_active_table(TableState::end_row),
            Event::Start(Tag::TableCell) => self.with_active_table(TableState::start_cell),
            Event::End(TagEnd::TableCell) => self.with_active_table(TableState::end_cell),
            Event::End(TagEnd::TableHead) => self.with_active_table(TableState::end_head),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                self.append_table_text(&text);
            }
            Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
                self.append_table_text(&format!("`{code}`"));
            }
            Event::SoftBreak | Event::HardBreak => self.append_table_text(" "),
            Event::TaskListMarker(checked) => {
                self.append_table_text(if checked { "[x] " } else { "[ ] " });
            }
            Event::End(TagEnd::Image) => self.append_image_label_to_table(),
            Event::Start(Tag::Image { .. }) => self.start_image_alt(),
            _ => {}
        }
    }

    fn active_code_mut(&mut self) -> Option<&mut CodeBlockState> {
        match &mut self.active_block {
            Some(ActiveBlock::Code(block)) => Some(block),
            _ => None,
        }
    }

    fn active_table_mut(&mut self) -> Option<&mut TableState> {
        match &mut self.active_block {
            Some(ActiveBlock::Table(table)) => Some(table),
            _ => None,
        }
    }

    fn with_active_table(&mut self, mutate: impl FnOnce(&mut TableState)) {
        if let Some(table) = self.active_table_mut() {
            mutate(table);
        }
    }

    fn append_text(&mut self, text: &str) {
        if self.append_image_alt(text) {
            return;
        }
        self.append_styled_text(text, self.inline_style());
    }

    fn append_text_preserving_lines(&mut self, text: &str) {
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.flush_current_line();
            }
            if !part.is_empty() {
                self.append_text(part);
            }
        }
    }

    fn append_inline_code(&mut self, code: &str) {
        if self.append_image_alt(code) {
            return;
        }
        self.append_styled_text(
            &format!("`{code}`"),
            Style::default()
                .fg(self.palette.accent)
                .add_modifier(Modifier::BOLD),
        );
    }

    fn append_styled_text(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        self.ensure_line_started();
        self.current_source_span =
            merge_optional_source_span(self.current_source_span, self.event_source_span);
        self.current.push(Span::styled(text.to_owned(), style));
    }

    fn append_table_text(&mut self, text: &str) {
        if self.append_image_alt(text) {
            return;
        }
        self.with_active_table(|table| table.append_text(text));
    }

    fn start_image_alt(&mut self) {
        self.image_alt = Some(ImageAltCapture::default());
    }

    fn append_image_alt(&mut self, text: &str) -> bool {
        let Some(alt) = &mut self.image_alt else {
            return false;
        };
        alt.append(text);
        true
    }

    fn take_image_label(&mut self) -> String {
        self.image_alt
            .take()
            .map(ImageAltCapture::label)
            .unwrap_or_else(|| image_label(""))
    }

    fn append_image_label_to_line(&mut self) {
        let label = self.take_image_label();
        self.append_styled_text(&label, self.palette.muted_style());
    }

    fn append_image_label_to_table(&mut self) {
        let label = self.take_image_label();
        self.append_table_text(&label);
    }

    fn ensure_line_started(&mut self) {
        if !self.current.is_empty() {
            return;
        }
        let mut prefix = String::new();
        for _ in 0..self.quote_depth {
            prefix.push_str("> ");
        }
        if !self.lists.is_empty() {
            for _ in 0..self.lists.len().saturating_sub(1) {
                prefix.push_str("  ");
            }
            prefix.push_str(self.pending_item_prefix.take().as_deref().unwrap_or("  "));
        }
        if !prefix.is_empty() {
            self.current
                .push(Span::styled(prefix, self.palette.muted_style()));
        }
    }

    fn flush_current_line(&mut self) {
        if self.current.is_empty() {
            return;
        }
        let line = Line::from(std::mem::take(&mut self.current));
        let source_span = self.current_source_span.take();
        self.push_mapped_line(line, source_span);
    }

    fn push_blank_line(&mut self) {
        self.flush_current_line();
        if self
            .lines
            .last()
            .is_some_and(|line| line.spans.iter().all(|span| span.content.is_empty()))
        {
            return;
        }
        if !self.lines.is_empty() {
            self.push_mapped_line(Line::from(""), None);
        }
    }

    fn push_mapped_line(
        &mut self,
        line: Line<'static>,
        source_span: Option<MarkdownSourceLineSpan>,
    ) {
        self.lines.push(line);
        self.line_source_spans.push(source_span);
    }

    fn next_list_marker(&mut self) -> String {
        let Some(list) = self.lists.last_mut() else {
            return "- ".to_owned();
        };
        match &mut list.next_ordered {
            Some(next) => {
                let marker = format!("{next}. ");
                *next = next.saturating_add(1);
                marker
            }
            None => "- ".to_owned(),
        }
    }

    fn inline_style(&self) -> Style {
        let mut style = if self.heading.is_some() {
            self.heading_style()
        } else {
            self.palette.text_style()
        };
        if self.emphasis > 0 {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.strong > 0 {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.strikethrough > 0 {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        style
    }

    fn heading_style(&self) -> Style {
        Style::default()
            .fg(self.palette.accent)
            .add_modifier(Modifier::BOLD)
    }

    fn render_code_block(&mut self, block: CodeBlockState) {
        if mermaid::is_mermaid_language(block.language.as_deref()) {
            self.render_mermaid_block(&block.source, block.source_span);
            return;
        }
        self.render_plain_code_block(
            block.language.as_deref(),
            &code_lines(&block.source),
            block.source_span,
        );
    }

    fn render_plain_code_block(
        &mut self,
        language: Option<&str>,
        lines: &[String],
        source_span: Option<MarkdownSourceLineSpan>,
    ) {
        self.push_blank_line();
        for spans in highlight_code_lines(language, lines, self.palette) {
            let mut line = vec![Span::styled("    ", self.palette.muted_style())];
            line.extend(spans);
            self.push_mapped_line(Line::from(line), source_span);
        }
        self.push_blank_line();
    }

    fn render_mermaid_block(&mut self, source: &str, source_span: Option<MarkdownSourceLineSpan>) {
        self.push_blank_line();
        match render_mermaid_lines(source, self.palette, self.options) {
            Ok(lines) => {
                for line in lines {
                    self.push_mapped_line(line, source_span);
                }
            }
            Err(error) => {
                self.push_mapped_line(
                    Line::from(Span::styled(
                        format!("Mermaid render failed: {error}"),
                        Style::default()
                            .fg(self.palette.error)
                            .add_modifier(Modifier::BOLD),
                    )),
                    source_span,
                );
                self.render_plain_code_block(
                    None,
                    &mermaid::fenced_source_lines(source),
                    source_span,
                );
            }
        }
        self.push_blank_line();
    }

    fn render_table(&mut self, table: TableState) {
        self.push_blank_line();
        let source_span = table.source_span();
        for line in table.render_lines(self.palette) {
            self.push_mapped_line(line, source_span);
        }
        self.push_blank_line();
    }
}

fn markdown_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_HEADING_ATTRIBUTES
}

fn source_line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index.saturating_add(1));
        }
    }
    starts
}

fn source_line_span_for_range(
    starts: &[usize],
    range: Range<usize>,
) -> Option<MarkdownSourceLineSpan> {
    if starts.is_empty() || range.start >= range.end {
        return None;
    }
    let start = source_line_for_offset(starts, range.start);
    let end = source_line_for_offset(starts, range.end.saturating_sub(1));
    Some(MarkdownSourceLineSpan { start, end })
}

fn source_line_for_offset(starts: &[usize], offset: usize) -> usize {
    match starts.binary_search(&offset) {
        Ok(index) => index,
        Err(index) => index.saturating_sub(1),
    }
}

fn heading_depth(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn code_block_language(kind: CodeBlockKind<'_>) -> Option<String> {
    match kind {
        CodeBlockKind::Fenced(info) => info
            .split_whitespace()
            .next()
            .filter(|language| !language.is_empty())
            .map(str::to_owned),
        CodeBlockKind::Indented => None,
    }
}

fn code_lines(source: &str) -> Vec<String> {
    let mut lines = source.split('\n').map(str::to_owned).collect::<Vec<_>>();
    if source.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn image_label(alt: &str) -> String {
    let alt = alt.trim();
    if alt.is_empty() {
        "[image]".to_owned()
    } else {
        format!("[image: {alt}]")
    }
}
