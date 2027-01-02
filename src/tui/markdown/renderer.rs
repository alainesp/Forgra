use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::fences::recover_nested_fences;
use super::layout::{soft_wrap_semantic_line, wrap};
use super::mermaid;
use super::model::{
    MarkdownLink, MarkdownPreviewOptions, MarkdownSourceLineSpan, Run, RunKind, SemanticAnsiLine,
    SemanticColor, SemanticMarkdownDocument, SemanticMarkdownPalette, SemanticModifiers,
    SemanticSpan, SemanticStyle, SharedLink, TableState, merge_optional_source_span,
};
use super::reference::LinkCapture;

pub(super) type CodeHighlighter<'a> =
    &'a dyn Fn(Option<&str>, &[String], SemanticMarkdownPalette) -> Vec<Vec<SemanticSpan>>;

fn plain_code_lines(
    _language: Option<&str>,
    lines: &[String],
    palette: SemanticMarkdownPalette,
) -> Vec<Vec<SemanticSpan>> {
    lines
        .iter()
        .map(|line| vec![SemanticSpan::styled(line.clone(), palette.text_style())])
        .collect()
}

pub(super) struct MarkdownRenderer<'a> {
    palette: SemanticMarkdownPalette,
    highlighter: CodeHighlighter<'a>,
    pub(super) forecast: bool,
    pub(super) diagram_height: Option<usize>,
    options: MarkdownPreviewOptions,
    lines: Vec<SemanticAnsiLine>,
    line_source_spans: Vec<Option<MarkdownSourceLineSpan>>,
    current: Vec<Run>,
    layout: Vec<Vec<Run>>,
    range: Range<usize>,
    link: Option<SharedLink>,
    alert: Vec<Option<SemanticColor>>,

    current_source_span: Option<MarkdownSourceLineSpan>,
    event_source_span: Option<MarkdownSourceLineSpan>,
    source_line_starts: Vec<usize>,
    source_lines: Vec<String>,
    emphasis: usize,
    strong: usize,
    strikethrough: usize,
    heading: Option<HeadingLevel>,
    quote_depth: usize,
    lists: Vec<ListState>,
    pending_item_prefix: Option<(String, usize)>,
    image_alt: Option<ImageAltCapture>,
    active_block: Option<ActiveBlock>,
}

#[derive(Debug)]
struct ListState {
    next_ordered: Option<u64>,
    indent: usize,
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
            Self::Table(_) => {}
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

impl<'a> MarkdownRenderer<'a> {
    pub(super) fn new(palette: SemanticMarkdownPalette, options: MarkdownPreviewOptions) -> Self {
        Self {
            palette,
            highlighter: &plain_code_lines,
            forecast: false,
            diagram_height: None,
            layout: vec![],
            range: 0..0,
            link: None,
            alert: vec![],
            options,
            lines: Vec::new(),
            line_source_spans: Vec::new(),
            current: Vec::new(),
            current_source_span: None,
            event_source_span: None,
            source_line_starts: Vec::new(),
            source_lines: Vec::new(),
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

    pub(super) fn with_code_highlighter(mut self, highlighter: CodeHighlighter<'a>) -> Self {
        self.highlighter = highlighter;
        self
    }

    pub(super) fn render_semantic(mut self, source: &str) -> SemanticMarkdownDocument {
        let mut link = None;
        self.source_line_starts = source_line_starts(source);
        self.source_lines = source.split('\n').map(str::to_owned).collect();
        // Parser-only shadow: same layout and offsets as `source`, with
        // recovered outer fences switched to the other fence character.
        // The original source remains authoritative for text and spans.
        let recovered = recover_nested_fences(source);
        let shadow = &recovered.source;
        let mut parser = Parser::new_ext(shadow, markdown_options()).into_offset_iter();
        let mut pending = None;
        while let Some((event, range)) = pending.take().or_else(|| parser.next()) {
            let markup = &source[range.clone()];
            self.range = range.clone();
            self.event_source_span =
                source_line_span_for_range(&self.source_line_starts, range.clone());
            if self.image_alt.is_none()
                && let Some(suffix) = LinkCapture::observe(&mut link, &event, markup, |id| {
                    let definition = parser.reference_definitions().get(id)?;
                    Some(&source[definition.span.clone()])
                })
            {
                let mut hint = Run::decoration(suffix, self.palette.muted_style());
                hint.link = self.link.clone();

                self.append_run(hint);
            }
            if let Some(capture) = &link
                && let Event::Start(Tag::Link { id, .. }) = &event
            {
                self.link = Some(SharedLink::new(MarkdownLink {
                    range: range.clone(),
                    destination: capture.destination.clone(),
                    definition: parser
                        .reference_definitions()
                        .get(id)
                        .map(|d| d.span.clone()),
                }));
            }
            if matches!(event, Event::End(TagEnd::Link)) {
                self.link = None;
            }
            if let Event::Text(text) = &event
                && text.contains("://")
                && self.link.is_none()
                && self.image_alt.is_none()
                && !matches!(self.active_block, Some(ActiveBlock::Code(_)))
            {
                // Keep entity boundaries and literal emphasis delimiters within a URL.
                let mut prose = text.to_string();
                let mut pieces = vec![(0, range)];
                let mut delimiters = Vec::new();
                for (event, r) in parser.by_ref() {
                    let (part, bytes) = match event {
                        Event::Text(t) => (t, r),
                        Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
                            if (!delimiters.is_empty()
                                || prose.rsplit(char::is_whitespace).next().is_some_and(
                                    |tail| URL.find(tail).is_some_and(|m| m.end() == tail.len()),
                                ))
                                && !source[r.clone()].contains(char::is_whitespace)
                                && !source[r.clone()].contains(['`', '<', '>', '[']) =>
                        {
                            let n = if matches!(event, Event::Start(Tag::Strong))
                                || source[r.clone()].starts_with("~~")
                            {
                                2
                            } else {
                                1
                            };
                            delimiters.push(r.end - n..r.end);
                            let opening = r.start..r.start + n;
                            (source[opening.clone()].into(), opening)
                        }
                        Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough)
                            if !delimiters.is_empty() =>
                        {
                            let closing = delimiters.pop().unwrap();
                            (source[closing.clone()].into(), closing)
                        }
                        _ => {
                            pending = Some((event, r));
                            break;
                        }
                    };
                    pieces.push((prose.len(), bytes));
                    prose.push_str(&part);
                }
                self.append_prose(&prose, &pieces);
            } else if self.active_block.is_some() {
                self.handle_active_block_event(event);
            } else {
                self.handle_event(event);
            }
        }
        self.event_source_span = None;
        self.flush_current_line();
        SemanticMarkdownDocument {
            lines: self.lines,
            layout: self.layout,
            source_lines: self.source_lines,
            line_source_spans: self.line_source_spans,
            recovered_unclosed_starts: recovered.unclosed_starts,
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
                    SemanticAnsiLine::styled(
                        if self.options.ascii { "-" } else { "─" }
                            .repeat(self.options.max_width.unwrap_or(40).max(1)),
                        self.palette.muted_style(),
                    ),
                    self.event_source_span,
                );
                self.push_blank_line();
            }
            Event::TaskListMarker(checked) => {
                self.pending_item_prefix = Some((String::new(), self.range.start));
                let marker = match (self.options.ascii, checked) {
                    (true, true) => "[x] ",
                    (true, false) => "[ ] ",
                    (false, true) => "☑ ",
                    _ => "☐ ",
                };
                if let Some(list) = self.lists.last_mut() {
                    list.indent = marker.chars().count();
                }
                self.ensure_line_started();
                let mut marker = Run::decoration(
                    marker,
                    if checked {
                        self.palette.text_style().fg(self.palette.success)
                    } else {
                        self.palette.muted_style()
                    },
                );
                marker.kind = RunKind::ListMarker;
                marker.source = Some(self.range.clone());
                self.current.push(marker);
            }
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.push_blank_line();
                self.heading = Some(level);
                self.current_source_span = self.event_source_span;
            }
            Tag::BlockQuote(kind) => {
                self.flush_current_line();
                self.quote_depth += 1;
                use pulldown_cmark::BlockQuoteKind::*;
                let alert = kind.map(|k| match k {
                    Note => ("Note", self.palette.sky()),
                    Tip => ("Tip", self.palette.success),
                    Important => ("Important", self.palette.renamed),
                    Warning => ("Warning", self.palette.warning),
                    Caution => ("Caution", self.palette.error),
                });
                self.alert.push(alert.map(|a| a.1));
                if let Some((label, color)) = alert {
                    // The block quote event spans the entire alert. Only its first
                    // line supplies the label, with the same letters in the marker.
                    let row = source_line_for_offset(&self.source_line_starts, self.range.start);
                    let line = &self.source_lines[row];
                    if let Some(index) = line.find("[!") {
                        let start = self.source_line_starts[row] + index + 2;
                        self.range = start..start + label.len();
                    }
                    self.event_source_span = Some(MarkdownSourceLineSpan {
                        start: row,
                        end: row,
                    });
                    self.append_styled_text(
                        label,
                        SemanticStyle::default()
                            .fg(color)
                            .add_modifier(SemanticModifiers::BOLD),
                    );
                    self.flush_current_line();
                }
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
                    indent: 2,
                });
            }
            Tag::Item => {
                self.flush_current_line();
                let marker = self.next_list_marker();
                if let Some(list) = self.lists.last_mut() {
                    list.indent = marker.chars().count();
                }
                self.pending_item_prefix = Some((marker, self.range.start));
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
            }
            TagEnd::BlockQuote(_) => {
                self.flush_current_line();
                self.quote_depth = self.quote_depth.saturating_sub(1);
                self.alert.pop();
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

            Event::Start(Tag::TableCell) => self.with_active_table(TableState::start_cell),
            Event::End(TagEnd::TableCell) => {
                let range = self.range.clone();
                self.with_active_table(|table| table.finish_cell(range));
            }

            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                self.append_table_text(&text);
            }
            Event::Code(code) | Event::InlineMath(code) | Event::DisplayMath(code) => {
                self.append_inline_code(&code);
            }
            Event::SoftBreak | Event::HardBreak => self.append_table_text(" "),
            Event::TaskListMarker(checked) => {
                self.append_table_text(if checked { "[x] " } else { "[ ] " });
            }
            Event::Start(tag @ (Tag::Emphasis | Tag::Strong | Tag::Strikethrough)) => {
                self.start_tag(tag)
            }
            Event::End(tag @ (TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough)) => {
                self.end_tag(tag)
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

    fn append_prose(&mut self, text: &str, pieces: &[(usize, Range<usize>)]) {
        let offset = |i: usize| {
            let (start, range) = &pieces[pieces.partition_point(|(p, _)| *p <= i) - 1];
            if i == text.len() {
                range.end
            } else {
                range.start + i - start
            }
        };
        // Do not merge a decoded entity with its neighbours. Each piece can then
        // be wrapped and remapped independently using its own source bytes.
        let append = |renderer: &mut Self, mut from: usize, end: usize| {
            let mut next = pieces.partition_point(|(p, _)| *p <= from);
            while from < end {
                let to = pieces.get(next).map_or(end, |(p, _)| end.min(*p));
                renderer.range = offset(from)..offset(to);
                renderer.append_styled_text(&text[from..to], renderer.inline_style());
                from = to;
                next += 1;
            }
        };
        let mut pos = 0;
        for (start, url) in bare_urls(text) {
            append(self, pos, start);
            pos = start + url.len();
            self.link = Some(SharedLink::new(MarkdownLink {
                range: offset(start)..offset(pos),
                destination: url.to_owned(),
                definition: None,
            }));
            append(self, start, pos);
            self.link = None;
        }
        append(self, pos, text.len());
    }

    fn append_text_preserving_lines(&mut self, text: &str) {
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.flush_current_line();
            }
            if !part.is_empty() {
                self.append_styled_text(part, self.inline_style());
            }
        }
    }

    fn append_inline_code(&mut self, code: &str) {
        if self.append_image_alt(code) {
            return;
        }
        let mut style = self.inline_style().fg(self.palette.warning);
        if !self.options.color {
            style = style.add_modifier(SemanticModifiers::REVERSED);
        }
        let mut run = Run::decoration(code, style);
        // Whole headings and table rows retain their enclosing Markdown.
        run.kind = RunKind::InlineCode {
            standalone: self.heading.is_none() && self.active_block.is_none(),
        };
        run.link = self.link.clone();
        let start = self.range.start + self.range.len().saturating_sub(code.len()) / 2;
        run.source = Some(start..start + code.len());
        self.append_run(run);
    }

    fn append_styled_text(&mut self, text: &str, style: SemanticStyle) {
        if text.is_empty() {
            return;
        }
        let mut run = Run::decoration(text, style);
        run.source = Some(self.range.clone());
        run.link = self.link.clone();
        self.append_run(run);
    }

    fn append_run(&mut self, run: Run) {
        if let Some(table) = self.active_table_mut() {
            table.append(run);
            return;
        }
        self.ensure_line_started();
        self.current_source_span =
            merge_optional_source_span(self.current_source_span, self.event_source_span);
        self.current.push(run);
    }

    fn append_table_text(&mut self, text: &str) {
        self.append_text(text);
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
        self.current = self.line_prefix();
    }

    fn line_prefix(&mut self) -> Vec<Run> {
        let mut prefix = self.borders();
        if let Some((item, parents)) = self.lists.split_last() {
            let (marker, marker_source) = match self.pending_item_prefix.take() {
                Some((marker, start)) => {
                    let source = (!marker.is_empty()).then_some(start..start);
                    (marker, source)
                }
                None => (" ".repeat(item.indent), None),
            };
            let mut marker = Run::decoration(
                format!(
                    "{}{marker}",
                    " ".repeat(parents.iter().map(|p| p.indent).sum())
                ),
                self.palette.text_style().fg(self.palette.accent),
            );
            marker.kind = RunKind::ListMarker;
            marker.source = marker_source;
            prefix.push(marker);
        }
        prefix
    }

    fn width(&self) -> usize {
        self.options.max_width.unwrap_or(usize::MAX).max(1)
    }

    fn borders(&self) -> Vec<Run> {
        self.alert
            .iter()
            .map(|c| {
                Run::decoration(
                    if self.options.ascii { "| " } else { "│ " },
                    SemanticStyle::default().fg(c.unwrap_or(self.palette.muted)),
                )
            })
            .collect()
    }

    fn flush_current_line(&mut self) {
        if self.current.is_empty() {
            return;
        }
        let mut runs = std::mem::take(&mut self.current);
        let span = self.current_source_span.take();
        let count = runs
            .iter()
            .take_while(|r| r.source.is_none() || r.kind == RunKind::ListMarker)
            .count();
        let mut prefix = runs.drain(..count).collect::<Vec<_>>();
        let indent = prefix.iter().map(Run::width).sum::<usize>();
        let width = self.width().saturating_sub(indent).max(1);
        for row in wrap(runs, width) {
            let mut line = prefix.clone();
            line.extend(row);
            self.push_runs(line, span);
            for r in prefix.iter_mut().skip(self.quote_depth) {
                r.span.content = " ".repeat(r.width());
                r.source = None;
            }
        }
    }

    fn push_runs(&mut self, mut runs: Vec<Run>, span: Option<MarkdownSourceLineSpan>) {
        if !self.options.color {
            for r in &mut runs {
                r.span.style.strip_color();
            }
        }
        // Prefixes can consume the entire viewport before the first content cell.
        let width = self.width();
        if runs.iter().map(Run::width).sum::<usize>() > width {
            for part in wrap(runs, width) {
                self.push_layout_row(part, span);
            }
        } else {
            self.push_layout_row(runs, span);
        }
    }

    fn push_layout_row(&mut self, runs: Vec<Run>, span: Option<MarkdownSourceLineSpan>) {
        self.lines.push(SemanticAnsiLine::from_spans(
            runs.iter().map(|r| r.span.clone()).collect(),
        ));
        self.layout.push(runs);
        self.line_source_spans.push(span);
    }

    fn push_blank_line(&mut self) {
        self.flush_current_line();
        if self.lines.last().is_some_and(SemanticAnsiLine::is_blank) {
            return;
        }
        if !self.lines.is_empty() {
            self.push_mapped_line(SemanticAnsiLine::raw(""), None);
        }
    }

    fn push_mapped_line(
        &mut self,
        mut line: SemanticAnsiLine,
        source_span: Option<MarkdownSourceLineSpan>,
    ) {
        if !self.options.color {
            for span in &mut line.spans {
                span.style.strip_color();
            }
        }
        if line.width() > self.width() {
            let rows = soft_wrap_semantic_line(&line, self.width().min(u16::MAX as usize));
            for row in rows {
                self.layout.push(vec![]);
                self.lines.push(row);
                self.line_source_spans.push(source_span);
            }
        } else {
            self.layout.push(vec![]);
            self.lines.push(line);
            self.line_source_spans.push(source_span);
        }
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
            None => if self.options.ascii { "- " } else { "• " }.to_owned(),
        }
    }

    fn inline_style(&self) -> SemanticStyle {
        let mut style = if self.heading.is_some() {
            self.heading_style()
        } else {
            self.palette.text_style()
        };
        if self.emphasis > 0 {
            style = style.add_modifier(SemanticModifiers::ITALIC);
        }
        if self.strong > 0 {
            style = style.add_modifier(SemanticModifiers::BOLD);
        }
        if self.strikethrough > 0 {
            style = style.add_modifier(SemanticModifiers::CROSSED_OUT);
        }
        if self.link.is_some() {
            style = style
                .fg(self.palette.sky())
                .add_modifier(SemanticModifiers::UNDERLINED);
        }
        style
    }

    fn heading_style(&self) -> SemanticStyle {
        let style = self
            .palette
            .text_style()
            .add_modifier(SemanticModifiers::BOLD);
        match self.heading.map(heading_depth) {
            Some(1) => style
                .fg(self.palette.accent)
                .add_modifier(SemanticModifiers::UNDERLINED),
            Some(2) => style.fg(self.palette.renamed),
            Some(3) => style.fg(self.palette.sky()),
            Some(4) => style,
            Some(5) => style.fg(self.palette.muted),
            _ => style
                .fg(self.palette.muted)
                .add_modifier(SemanticModifiers::DIM),
        }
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
        for (i, mut spans) in (self.highlighter)(language, lines, self.palette)
            .into_iter()
            .enumerate()
        {
            let mut prefix = self.line_prefix();
            prefix.push(Run::decoration(
                if self.options.ascii { "| " } else { "│ " },
                SemanticStyle::default().fg(self.palette.accent),
            ));
            let mut offset = source_span
                .and_then(|s| {
                    let row = s.start + i + usize::from(s.end - s.start >= lines.len());
                    let start = self.source_line_starts.get(row)?;
                    // The parser already removed quote, list and fence indentation.
                    let indent = self.source_lines[row]
                        .trim_end_matches('\r')
                        .strip_suffix(&lines[i])
                        .map_or(0, str::len);
                    Some(start + indent)
                })
                .unwrap_or_default();
            // Syntax highlighting can emit no spans for a blank code line.
            if spans.is_empty() {
                spans.push(SemanticSpan::raw(""));
            }
            let runs = spans
                .into_iter()
                .map(|span| {
                    let end = offset + span.content.len();
                    let r = Run {
                        span,
                        source: Some(offset..end),
                        link: None,
                        kind: RunKind::Code,
                    };
                    offset = end;
                    r
                })
                .collect();
            let indent = prefix.iter().map(Run::width).sum::<usize>();
            for part in wrap(runs, self.width().saturating_sub(indent).max(1)) {
                let mut line = prefix.clone();
                line.extend(part);
                self.push_runs(line, source_span);
                if !self.lists.is_empty() {
                    let marker = &mut prefix[self.quote_depth];
                    marker.span.content = " ".repeat(marker.width());
                    marker.source = None;
                }
            }
        }
        self.push_blank_line();
    }

    fn render_mermaid_block(&mut self, source: &str, source_span: Option<MarkdownSourceLineSpan>) {
        self.push_blank_line();
        if self.diagram_height.is_some() && mermaid::is_complex_flowchart(source) {
            return;
        }
        match mermaid::render_mermaid_lines(source, self.palette.text_style(), self.options) {
            Ok(lines) => {
                if let Some(height) = self.diagram_height
                    && (lines.len() > height
                        || lines
                            .iter()
                            .any(|l| l.width() > self.options.max_width.unwrap_or(usize::MAX)))
                {
                    return;
                }
                for line in lines {
                    let mut runs = self.line_prefix();
                    for span in line.spans {
                        let mut run = Run::decoration(span.content, span.style);
                        run.source = Some(self.range.clone());
                        run.kind = RunKind::Diagram;
                        runs.push(run);
                    }
                    self.push_runs(runs, source_span);
                }
            }
            Err(_) if self.diagram_height.is_some() => return,
            Err(error) => {
                self.push_mapped_line(
                    SemanticAnsiLine::styled(
                        format!("Mermaid render failed: {error}"),
                        SemanticStyle::default()
                            .fg(self.palette.error)
                            .add_modifier(SemanticModifiers::BOLD),
                    ),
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
        let mut prefix = self.line_prefix();
        let indent = prefix.iter().map(Run::width).sum::<usize>();
        for (i, line) in table.render_lines(
            self.palette,
            self.width().saturating_sub(indent).max(1),
            self.options.ascii,
            // Tables in the quoted rating explanation are ordinary Markdown.
            self.forecast && self.quote_depth == 0,
        ) {
            let start = table.start + i + usize::from(i > 0);
            self.push_runs(
                prefix.iter().cloned().chain(line).collect(),
                Some(MarkdownSourceLineSpan { start, end: start }),
            );
            prefix = self.line_prefix();
        }
        self.push_blank_line();
    }
}

static URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)\b(?:https?://|file:///)[^\s<>]+").unwrap()
});

pub(in crate::tui) fn bare_urls(text: &str) -> impl Iterator<Item = (usize, &str)> {
    URL.find_iter(text).map(|m| {
        let punctuation = ['.', ',', ';', '!', '?', '"', '\'', '”', '’'];
        let mut url = m.as_str().trim_end_matches(punctuation);
        let mut balance = 0isize;
        let mut brackets = 0isize;
        for b in url.bytes() {
            match b {
                b'(' => balance += 1,
                b')' => balance -= 1,
                b'[' => brackets += 1,
                b']' => brackets -= 1,
                _ => {}
            }
        }
        loop {
            match url.as_bytes().last() {
                Some(b')') if balance < 0 => balance += 1,
                Some(b']') if brackets < 0 => brackets += 1,
                _ => break,
            }
            url = url[..url.len() - 1].trim_end_matches(punctuation);
        }
        (m.start(), url)
    })
}

pub(crate) fn markdown_options() -> Options {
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
