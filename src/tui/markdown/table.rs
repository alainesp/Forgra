use pulldown_cmark::Alignment as MarkdownAlignment;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{MarkdownSourceLineSpan, merge_optional_source_span};
use crate::tui::config::ThemePalette;

#[derive(Debug, Default)]
struct Cell {
    text: String,
    references: Vec<std::ops::Range<usize>>,
}

#[derive(Debug)]
pub(super) struct TableState {
    alignments: Vec<MarkdownAlignment>,
    rows: Vec<Vec<Cell>>,
    current_row: Vec<Cell>,
    current_cell: Cell,
    in_cell: bool,
    header_rows: usize,
    source_span: Option<MarkdownSourceLineSpan>,
}

impl TableState {
    pub(super) fn new(
        alignments: Vec<MarkdownAlignment>,
        source_span: Option<MarkdownSourceLineSpan>,
    ) -> Self {
        Self {
            alignments,
            rows: Vec::new(),
            current_row: Vec::new(),
            current_cell: Cell::default(),
            in_cell: false,
            header_rows: 0,
            source_span,
        }
    }

    pub(super) fn merge_source_span(&mut self, span: Option<MarkdownSourceLineSpan>) {
        self.source_span = merge_optional_source_span(self.source_span, span);
    }

    pub(super) fn source_span(&self) -> Option<MarkdownSourceLineSpan> {
        self.source_span
    }

    pub(super) fn start_row(&mut self) {
        self.current_row.clear();
    }

    pub(super) fn end_row(&mut self) {
        if !self.current_row.is_empty() {
            self.rows.push(std::mem::take(&mut self.current_row));
        }
    }

    pub(super) fn start_cell(&mut self) {
        self.current_cell = Cell::default();
        self.in_cell = true;
    }

    pub(super) fn end_cell(&mut self) {
        self.current_row
            .push(std::mem::take(&mut self.current_cell));
        self.in_cell = false;
    }

    pub(super) fn end_head(&mut self) {
        self.end_row();
        self.header_rows = self.rows.len();
    }

    pub(super) fn append_text(&mut self, text: &str) {
        if self.in_cell {
            self.current_cell.text.push_str(text);
        }
    }

    pub(super) fn append_reference(&mut self, suffix: String) {
        let cell = &mut self.current_cell;
        let start = cell.text.len();
        cell.text.push_str(&suffix);
        cell.references.push(start..cell.text.len());
    }

    pub(super) fn render_lines(&self, palette: ThemePalette) -> Vec<Line<'static>> {
        let widths = self.widths();
        let mut lines = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            lines.push(self.row(row, &widths, palette));
            if index + 1 == self.header_rows {
                lines.push(Line::from(Span::styled(
                    self.separator(&widths),
                    palette.muted_style(),
                )));
            }
        }
        lines
    }

    fn widths(&self) -> Vec<usize> {
        let column_count = self
            .rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(self.alignments.len());
        (0..column_count)
            .map(|column| {
                self.rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| UnicodeWidthStr::width(cell.text.trim()))
                    .max()
                    .unwrap_or(0)
                    .max(3)
            })
            .collect()
    }

    fn row(&self, row: &[Cell], widths: &[usize], palette: ThemePalette) -> Line<'static> {
        let mut spans = Vec::new();
        let mut text = String::from("|");
        for (column, &width) in widths.iter().enumerate() {
            let cell = row.get(column);
            let raw = cell.map_or("", |cell| cell.text.as_str());
            let trimmed = raw.trim();
            let padding = width.saturating_sub(UnicodeWidthStr::width(trimmed));
            let left = match self.alignment(column) {
                MarkdownAlignment::Right => padding,
                MarkdownAlignment::Center => padding / 2,
                _ => 0,
            };
            text.push_str(&" ".repeat(left + 1));
            let mut pos = raw.len() - raw.trim_start().len();
            let end = pos + trimmed.len();
            if let Some(cell) = cell {
                for range in &cell.references {
                    text.push_str(&raw[pos..range.start.max(pos)]);
                    spans.push(Span::styled(
                        std::mem::take(&mut text),
                        palette.text_style(),
                    ));
                    spans.push(Span::styled(
                        raw[range.start.max(pos)..range.end].to_owned(),
                        palette.muted_style(),
                    ));
                    pos = range.end;
                }
            }
            text.push_str(&raw[pos..end]);
            text.push_str(&" ".repeat(padding - left + 1));
            text.push('|');
        }
        spans.push(Span::styled(text, palette.text_style()));
        Line::from(spans)
    }

    fn separator(&self, widths: &[usize]) -> String {
        let cells = widths
            .iter()
            .enumerate()
            .map(|(column, width)| {
                let width = (*width).max(3);
                match self.alignment(column) {
                    MarkdownAlignment::Left => format!(":{}", "-".repeat(width - 1)),
                    MarkdownAlignment::Center => {
                        if width <= 2 {
                            ":-:".to_owned()
                        } else {
                            format!(":{}:", "-".repeat(width - 2))
                        }
                    }
                    MarkdownAlignment::Right => format!("{}:", "-".repeat(width - 1)),
                    MarkdownAlignment::None => "-".repeat(width),
                }
            })
            .collect::<Vec<_>>();
        format!("| {} |", cells.join(" | "))
    }

    fn alignment(&self, column: usize) -> MarkdownAlignment {
        self.alignments
            .get(column)
            .copied()
            .unwrap_or(MarkdownAlignment::None)
    }
}
