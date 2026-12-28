use super::*;
use std::ops::Range;

pub(super) fn checkpoint_subsection_heading(
    text: impl Into<String>,
    palette: ThemePalette,
) -> Line<'static> {
    Line::from(Span::styled(
        text.into(),
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    ))
}

/// A selectable mixture of independently rendered Markdown fields and literal rows.
pub(super) struct CheckpointBuilder {
    pub(super) text: ExactTextBuilder,
    documents: Vec<(usize, MarkdownPreviewText)>,
    width: u16,
    palette: ThemePalette,
    icon_mode: IconMode,
}

impl CheckpointBuilder {
    pub(super) fn new(
        summary: &str,
        width: u16,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> Self {
        let mut body = Self::empty(width, palette, icon_mode);
        body.markdown("Summary", summary, "No summary reported.");
        body
    }

    pub(super) fn empty(width: u16, palette: ThemePalette, icon_mode: IconMode) -> Self {
        Self {
            text: ExactTextBuilder::new(width.into()),
            documents: Vec::new(),
            width,
            palette,
            icon_mode,
        }
    }

    pub(super) fn push(&mut self, line: Line<'static>) -> Range<usize> {
        self.text.push_block([line], None)
    }

    pub(super) fn markdown(&mut self, title: &str, source: &str, fallback: &'static str) {
        self.push(checkpoint_subsection_heading(title, self.palette));
        self.field(source, fallback);
        self.push(Line::default());
    }

    pub(super) fn field(&mut self, source: &str, fallback: &'static str) {
        let mut preview = trim_markdown_preview_edge_blanks(completion_markdown_preview(
            source,
            self.width,
            self.palette,
            self.icon_mode,
        ));
        if source.trim().is_empty() || preview.layout.is_empty() {
            self.push(Line::from(Span::styled(
                fallback,
                self.palette.muted_style(),
            )));
        } else {
            let line = self.text.line_count();
            self.text
                .push_block(std::mem::take(&mut preview.text.lines), None);
            self.documents.push((line, preview));
        }
    }

    pub(super) fn finish_exact(self) -> SelectableDialogBody {
        let mut body = self.text.finish();
        for (line, preview) in self.documents {
            body.attach_markdown(line, preview);
        }
        body
    }

    pub(super) fn finish(self) -> SelectableDialogBody {
        let mut body = self.finish_exact();
        // attach_markdown needs the exact source coordinates of every document
        // before we switch the displayed rows to their Markdown source maps.
        for (base, preview) in &body.documents {
            for (row, span) in body.rows[*base..]
                .iter_mut()
                .take(preview.layout.len())
                .zip(&preview.line_source_spans)
            {
                row.source = SelectableTextRowSource::Markdown(*span);
            }
        }
        body
    }
}

fn trim_markdown_preview_edge_blanks(
    mut preview: crate::tui::markdown::MarkdownPreviewText,
) -> crate::tui::markdown::MarkdownPreviewText {
    let blank = |line: &Line<'static>| {
        line.spans
            .iter()
            .all(|span| span.content.as_ref().trim().is_empty())
    };
    let Some(start) = preview.text.lines.iter().position(|line| !blank(line)) else {
        preview.text = Text::default();
        preview.layout.clear();
        preview.line_source_spans.clear();
        return preview;
    };
    let end = preview
        .text
        .lines
        .iter()
        .rposition(|line| !blank(line))
        .unwrap_or(start);
    if start > 0 || end + 1 < preview.text.lines.len() {
        preview.text.lines = preview.text.lines.drain(start..=end).collect();
        preview.layout = preview.layout.drain(start..=end).collect();
        preview.line_source_spans = preview.line_source_spans.drain(start..=end).collect();
    }
    preview
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LineStats {
    widths: [usize; 3],
    totals: [u64; 3],
    pub(super) available: bool,
    partial: bool,
}

impl LineStats {
    pub(super) fn measure<'a>(
        rows: impl IntoIterator<Item = Option<&'a ImplementationFileLineStats>>,
    ) -> Self {
        let mut measured = Self::default();
        for row in rows {
            let Some(stats) = row else {
                measured.partial = true;
                continue;
            };
            measured.available = true;
            for (i, n) in [stats.deleted, stats.added, stats.modified]
                .into_iter()
                .enumerate()
            {
                measured.widths[i] = measured.widths[i].max(n.to_string().len() + 1);
                measured.totals[i] += u64::from(n);
            }
        }
        // An empty measured set is a clean result.
        measured.available |= !measured.partial;
        measured
    }

    pub(super) fn heading(&self, title: String, palette: ThemePalette) -> Line<'static> {
        let mut line = checkpoint_subsection_heading(title, palette);
        if !self.available {
            line.spans.push(Span::styled(
                "  line stats unavailable",
                palette.muted_style(),
            ));
        } else {
            let [deleted, added, modified] = self.totals;
            line.spans.extend([
                Span::raw("  "),
                line_stat_badge(format!("-{deleted}"), palette.error),
                Span::raw("  "),
                line_stat_badge(format!("+{added}"), palette.success),
                Span::raw("  "),
                line_stat_badge(format!("~{modified}"), palette.warning),
            ]);
            if self.partial {
                line.spans
                    .push(Span::styled("  partial", palette.muted_style()));
            }
        }
        line
    }

    pub(super) fn column(&self, width: u16, longest: usize) -> usize {
        longest.min(usize::from(width).saturating_sub(self.widths.iter().sum::<usize>() + 6))
    }

    pub(super) fn slots(
        &self,
        stats: Option<&ImplementationFileLineStats>,
        palette: ThemePalette,
    ) -> Line<'static> {
        let Some(stats) = stats else {
            return Line::from(Span::styled(
                "line stats unavailable",
                palette.muted_style(),
            ));
        };
        let mut row = Vec::new();
        let [deleted, added, modified] = self.widths;
        line_stat_slot(&mut row, stats.deleted, '-', deleted, palette.error);
        row.push(Span::raw("  "));
        line_stat_slot(&mut row, stats.added, '+', added, palette.success);
        row.push(Span::raw("  "));
        line_stat_slot(&mut row, stats.modified, '~', modified, palette.warning);
        while row.last().is_some_and(|s| s.content.trim().is_empty()) {
            row.pop();
        }
        Line::from(row)
    }
}

fn line_stat_slot(
    row: &mut Vec<Span<'static>>,
    count: u32,
    prefix: char,
    width: usize,
    foreground: Color,
) {
    if width == 0 {
        return;
    }
    if count == 0 {
        row.push(Span::raw(" ".repeat(width)));
        return;
    }

    let label = format!("{prefix}{count}");
    let label_width = UnicodeWidthStr::width(label.as_str());
    row.push(line_stat_badge(label, foreground));
    row.push(Span::raw(" ".repeat(width.saturating_sub(label_width))));
}

fn line_stat_badge(text: String, foreground: Color) -> Span<'static> {
    Span::styled(text, Style::default().fg(foreground))
}
