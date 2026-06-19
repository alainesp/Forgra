use pulldown_cmark::Alignment as MarkdownAlignment;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{MarkdownSourceLineSpan, merge_optional_source_span};
use crate::tui::config::ThemePalette;

#[derive(Debug)]
pub(super) struct TableState {
    alignments: Vec<MarkdownAlignment>,
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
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
            current_cell: String::new(),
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
        self.current_cell.clear();
        self.in_cell = true;
    }

    pub(super) fn end_cell(&mut self) {
        self.current_row.push(self.current_cell.trim().to_owned());
        self.current_cell.clear();
        self.in_cell = false;
    }

    pub(super) fn end_head(&mut self) {
        self.end_row();
        self.header_rows = self.rows.len();
    }

    pub(super) fn append_text(&mut self, text: &str) {
        if self.in_cell {
            self.current_cell.push_str(text);
        }
    }

    pub(super) fn render_lines(&self, palette: ThemePalette) -> Vec<Line<'static>> {
        let widths = self.widths();
        let mut lines = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            lines.push(Line::from(Span::styled(
                self.row(row, &widths),
                palette.text_style(),
            )));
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
                    .map(|cell| UnicodeWidthStr::width(cell.as_str()))
                    .max()
                    .unwrap_or(0)
                    .max(3)
            })
            .collect()
    }

    fn row(&self, row: &[String], widths: &[usize]) -> String {
        let cells = widths
            .iter()
            .enumerate()
            .map(|(column, width)| {
                align_cell(
                    row.get(column).map_or("", String::as_str),
                    *width,
                    self.alignment(column),
                )
            })
            .collect::<Vec<_>>();
        format!("| {} |", cells.join(" | "))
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

fn align_cell(cell: &str, width: usize, alignment: MarkdownAlignment) -> String {
    let len = UnicodeWidthStr::width(cell);
    let padding = width.saturating_sub(len);
    match alignment {
        MarkdownAlignment::Right => format!("{}{}", " ".repeat(padding), cell),
        MarkdownAlignment::Center => {
            let left = padding / 2;
            let right = padding - left;
            format!("{}{}{}", " ".repeat(left), cell, " ".repeat(right))
        }
        MarkdownAlignment::None | MarkdownAlignment::Left => {
            format!("{}{}", cell, " ".repeat(padding))
        }
    }
}
