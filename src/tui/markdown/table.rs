use std::ops::Range;

use pulldown_cmark::Alignment;

use super::layout::wrap;
use super::model::{
    MarkdownSourceLineSpan, Run, SemanticMarkdownPalette, SemanticModifiers, SemanticStyle,
};

#[derive(Debug)]
pub(super) struct TableState {
    align: Vec<Alignment>,
    rows: Vec<Vec<Vec<Run>>>,
    pub start: usize,
}
impl TableState {
    pub fn new(align: Vec<Alignment>, span: Option<MarkdownSourceLineSpan>) -> Self {
        Self {
            align,
            rows: vec![],
            start: span.map_or(0, |s| s.start),
        }
    }
    pub fn start_row(&mut self) {
        self.rows.push(vec![]);
    }
    pub fn start_cell(&mut self) {
        self.rows.last_mut().unwrap().push(vec![]);
    }
    pub fn finish_cell(&mut self, source: Range<usize>) {
        let cell = self.rows.last_mut().unwrap().last_mut().unwrap();
        if cell.is_empty() {
            // Anchor the empty field itself, independently of alignment padding
            // or a stacked label. It still counts towards a complete row.
            let mut empty = Run::decoration("", SemanticStyle::default());
            empty.source = Some(source);
            cell.push(empty);
        }
    }
    pub fn append(&mut self, r: Run) {
        self.rows.last_mut().unwrap().last_mut().unwrap().push(r);
    }
    pub fn render_lines(
        &self,
        p: SemanticMarkdownPalette,
        width: usize,
        ascii: bool,
        forecast: bool,
    ) -> Vec<(usize, Vec<Run>)> {
        let mut sizes = vec![1usize; self.align.len()];
        for row in &self.rows {
            for (size, cell) in sizes.iter_mut().zip(row) {
                *size = (*size).max(cell.iter().map(Run::width).sum());
            }
        }
        // Forecasts keep their borderless columns at natural width or stack as fields.
        let separator = if forecast {
            "  "
        } else if ascii {
            " | "
        } else {
            " │ "
        };
        let gap = sizes.len().saturating_sub(1) * separator.chars().count();
        let available = width.saturating_sub(gap);
        let header = p
            .text_style()
            .fg(if forecast { p.text } else { p.accent })
            .add_modifier(SemanticModifiers::BOLD);
        let minimum = sizes
            .iter()
            .map(|&size| if forecast { size } else { size.min(8) })
            .sum::<usize>();
        let mut out = Vec::new();
        if minimum > available {
            let header_only = self.rows.len() == 1;
            for (i, row) in self.rows.iter().enumerate().skip(usize::from(!header_only)) {
                if i > 1 {
                    out.push((i, vec![]));
                }
                for (label, cell) in self.rows[0].iter().zip(row) {
                    let mut field = label.clone();
                    for run in &mut field {
                        run.span.style = run.span.style.patch(header);
                        if !header_only {
                            // Repeated labels remain actionable but aren't part of the data row.
                            run.source = None;
                        }
                    }
                    if !header_only {
                        field.push(Run::decoration(": ", header));
                        field.extend(cell.clone());
                    }
                    out.extend(wrap(field, width).into_iter().map(|line| (i, line)));
                }
            }
            return out;
        }
        let mut excess = sizes.iter().sum::<usize>().saturating_sub(available);
        while excess > 0 {
            let n = sizes.iter().filter(|w| **w > 8).count();
            let cut = excess.div_ceil(n);
            for w in &mut sizes {
                let delta = cut.min(excess).min(w.saturating_sub(8));
                *w -= delta;
                excess -= delta;
            }
        }
        for (i, row) in self.rows.iter().enumerate() {
            let cells = row
                .iter()
                .zip(&sizes)
                .map(|(cell, w)| wrap(cell.clone(), *w))
                .collect::<Vec<_>>();
            for y in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
                let mut line = Vec::new();
                for (j, cell) in cells.iter().enumerate() {
                    if j > 0 {
                        line.push(Run::decoration(separator, p.muted_style()));
                    }
                    let mut part = cell.get(y).cloned().unwrap_or_default();
                    if i == 0 {
                        for r in &mut part {
                            r.span.style = r.span.style.patch(header);
                        }
                    }
                    let pad = sizes[j].saturating_sub(part.iter().map(Run::width).sum());
                    let left = match self.align[j] {
                        Alignment::Right => pad,
                        Alignment::Center => pad / 2,
                        _ => 0,
                    };
                    if left > 0 {
                        line.push(Run::decoration(" ".repeat(left), p.text_style()));
                    }
                    line.extend(part);
                    if pad > left && (!forecast || j + 1 < sizes.len()) {
                        line.push(Run::decoration(" ".repeat(pad - left), p.text_style()));
                    }
                }
                out.push((i, line));
            }
            if i == 0 && !forecast {
                out.push((
                    0,
                    vec![Run::decoration(
                        if ascii { "-" } else { "─" }.repeat(sizes.iter().sum::<usize>() + gap),
                        p.muted_style(),
                    )],
                ));
            }
        }
        out
    }
}
