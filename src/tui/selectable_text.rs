use super::*;
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone)]
pub(in crate::tui) struct SelectableTextBody {
    pub(super) image_slots: model_images::Slots,
    pub(super) images: model_images::Projection,
    pub(super) documents: Vec<(usize, MarkdownPreviewText)>,
    pub(in crate::tui) rows: Vec<SelectableTextRow>,
    copy_source: SelectableTextCopySource,
    cue_lines: Vec<usize>,
    table: Option<Box<TablePrefix>>,
    pub(in crate::tui) call_rows: Vec<Range<usize>>,
    pub(super) fold_rows: Vec<(FoldId, Range<usize>)>,
    pub(in crate::tui) focus: Option<(Range<usize>, Style)>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SelectableTextRow {
    background: Option<Color>,
    label_padding: Option<(usize, usize)>,
    tab_width: usize,
    pub(in crate::tui) spans: Vec<Span<'static>>,
    pub(in crate::tui) text: String,
    pub(in crate::tui) display_width: usize,
    pub(in crate::tui) source_text_display_start: usize,
    pub(in crate::tui) source: SelectableTextRowSource,
}

#[derive(Debug, Clone)]
enum SelectableTextCopySource {
    Exact(Vec<String>),
    Markdown {
        lines: Vec<String>,
        verbatim_select_all: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub(in crate::tui) enum SelectableTextRowSource {
    Exact {
        line: usize,
        start_column: usize,
        end_column: usize,
    },
    Markdown(Option<MarkdownSourceLineSpan>),
    Image(Option<model_images::LabelId>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) struct SelectableTextPosition {
    pub(in crate::tui) row: usize,
    pub(in crate::tui) column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct SelectableTextRange {
    pub(in crate::tui) anchor: SelectableTextPosition,
    pub(in crate::tui) focus: SelectableTextPosition,
}

impl SelectableTextRange {
    pub(in crate::tui) fn has_selection(self) -> bool {
        self.anchor != self.focus
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ExactTextPosition {
    line: usize,
    column: usize,
}

pub(in crate::tui) struct ExactTextBuilder {
    width: usize,
    rows: Vec<SelectableTextRow>,
    source_lines: Vec<String>,
    cue_lines: Vec<usize>,
}

impl ExactTextBuilder {
    pub(in crate::tui) fn new(width: usize) -> Self {
        Self {
            width: width.max(1),
            rows: Vec::new(),
            source_lines: Vec::new(),
            cue_lines: Vec::new(),
        }
    }

    /// Return the wrapped row range while keeping display indentation out of copied text.
    pub(in crate::tui) fn push_block(
        &mut self,
        lines: impl IntoIterator<Item = Line<'static>>,
        hanging_indent: Option<usize>,
    ) -> Range<usize> {
        let start = self.rows.len();
        for (index, line) in lines.into_iter().enumerate() {
            let source_line = self.source_lines.len();
            self.source_lines.push(line_plain_text(&line));
            self.rows.extend(wrap_line_with_source(
                line,
                self.width,
                hanging_indent.map(|indent| hanging_indents(self.width, indent, index == 0)),
                |start_column, end_column| SelectableTextRowSource::Exact {
                    line: source_line,
                    start_column,
                    end_column,
                },
            ));
        }
        start..self.rows.len()
    }

    /// Keep a label and its aligned suffix on one logical source line even
    /// when the suffix needs its own display row. Padding is display-only.
    pub(in crate::tui) fn push_aligned(
        &mut self,
        mut label: Line<'static>,
        suffix: Line<'static>,
        column: usize,
    ) -> Range<usize> {
        if suffix.spans.is_empty() {
            return self.push_block([label], None);
        }
        let start = self.rows.len();
        let line = self.line_count();
        let text = line_plain_text(&label);
        let len = text.chars().count();
        self.source_lines
            .push(format!("{text}  {}", line_plain_text(&suffix)));
        let label_width = label.width();
        if label_width <= column && column + 2 + suffix.width() <= self.width {
            let padding = column - label_width;
            label.spans.push(Span::raw(" ".repeat(padding + 2)));
            label.spans.extend(suffix.spans);
            let mut rows = wrap_line_with_source(label, self.width, None, |a, b| {
                SelectableTextRowSource::Exact {
                    line,
                    start_column: a,
                    end_column: b.saturating_sub(padding),
                }
            });
            rows[0].label_padding = Some((len, padding));
            self.rows.extend(rows);
        } else {
            self.rows
                .extend(wrap_line_with_source(label, self.width, None, |a, b| {
                    SelectableTextRowSource::Exact {
                        line,
                        start_column: a,
                        end_column: b,
                    }
                }));
            let indent = self.width.saturating_sub(suffix.width()).min(2);
            self.rows.extend(wrap_line_with_source(
                suffix,
                self.width,
                Some((indent, indent)),
                |a, b| SelectableTextRowSource::Exact {
                    line,
                    start_column: len + 2 + a,
                    end_column: len + 2 + b,
                },
            ));
        }
        start..self.rows.len()
    }

    pub(in crate::tui) fn push_exchange(
        &mut self,
        lines: impl IntoIterator<Item = Line<'static>>,
        edge: Span<'static>,
    ) {
        for line in lines {
            let index = self.source_lines.len();
            let cue = line.style.add_modifier.contains(Modifier::DIM);
            if cue && index > 0 {
                self.cue_lines.push(index + self.cue_lines.len());
                let end = self.source_lines[index - 1].chars().count();
                for mut row in exchange_rows(line, self.width, &edge, index) {
                    row.source = SelectableTextRowSource::Exact {
                        line: index - 1,
                        start_column: end,
                        end_column: end,
                    };
                    self.rows.push(row);
                }
            } else {
                self.source_lines.push(line_plain_text(&line));
                self.rows
                    .extend(exchange_rows(line, self.width, &edge, index));
            }
        }
    }

    pub(in crate::tui) fn line_count(&self) -> usize {
        self.source_lines.len()
    }

    pub(in crate::tui) fn finish(mut self) -> SelectableTextBody {
        if self.rows.is_empty() {
            self.push_block([Line::default()], None);
        }
        SelectableTextBody {
            image_slots: Default::default(),
            images: Default::default(),
            rows: self.rows,
            documents: vec![],
            table: None,
            copy_source: SelectableTextCopySource::Exact(self.source_lines),
            cue_lines: self.cue_lines,
            call_rows: Vec::new(),
            fold_rows: Vec::new(),
            focus: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TableFragment {
    pub cell: (usize, usize),
    pub row: usize,
    pub column: usize,
    // Source character offset relative to the value. Labels precede zero.
    pub start: isize,
}

#[derive(Debug, Clone)]
struct TablePrefix {
    markdown: std::sync::Arc<str>,
    lines: usize,
    body_row: usize,
    fragments: Vec<TableFragment>,
}

impl SelectableTextBody {
    pub(super) fn insert_images(&mut self, layout: model_images::Projection, width: u16) {
        if !layout.visual_bands.is_empty() {
            let invalid_bands = layout.visual_bands.iter().any(|band| {
                band.replace.start > band.replace.end || band.replace.end > self.rows.len()
            }) || layout
                .visual_bands
                .windows(2)
                .any(|pair| pair[0].replace.end > pair[1].replace.start);
            if invalid_bands {
                return;
            }
            layout.remap_ranges(&mut self.call_rows);
            for (_, range) in &mut self.fold_rows {
                layout.remap_ranges(std::slice::from_mut(range));
            }
            for band in layout.visual_bands.iter().rev() {
                let replace = band.replace.clone();
                let old_len = replace.len();
                let new_len = band.rows.len();
                let delta = new_len as isize - old_len as isize;
                for (base, doc) in &mut self.documents {
                    let doc_end = *base + doc.layout.len();
                    if *base >= replace.end {
                        *base = (*base as isize + delta).max(0) as usize;
                    } else if replace.start >= *base && replace.end <= doc_end {
                        let rel_start = replace.start - *base;
                        let rel_end = replace.end - *base;
                        doc.layout
                            .splice(rel_start..rel_end, std::iter::repeat_n(vec![], new_len));
                        doc.line_source_spans
                            .splice(rel_start..rel_end, std::iter::repeat_n(None, new_len));
                    }
                }
                self.rows.splice(
                    replace,
                    band.rows.iter().map(|row| {
                        let text = line_plain_text(&row.line);
                        let display_width = display_width(&text);
                        SelectableTextRow {
                            background: row.line.style.bg,
                            label_padding: None,
                            tab_width: 0,
                            spans: row.line.spans.clone(),
                            text,
                            display_width,
                            source_text_display_start: 0,
                            source: SelectableTextRowSource::Image(row.copyable_id),
                        }
                    }),
                );
            }
            self.images = layout;
            return;
        }
        // Input can rebuild a shorter body before the next frame replaces the
        // dialog's projection. Discard the whole stale mapping in that case.
        if layout
            .additions()
            .next_back()
            .is_some_and(|(at, ..)| at > self.rows.len())
        {
            return;
        }
        layout.remap_ranges(&mut self.call_rows);
        for (_, range) in &mut self.fold_rows {
            layout.remap_ranges(std::slice::from_mut(range));
        }
        for (at, label, height, id) in layout.additions().rev() {
            let count = height + usize::from(label.is_some());
            for (base, doc) in &mut self.documents {
                if *base >= at {
                    *base += count;
                } else if at < *base + doc.layout.len() {
                    let relative = at - *base;
                    doc.layout
                        .splice(relative..relative, std::iter::repeat_n(vec![], count));
                    doc.line_source_spans
                        .splice(relative..relative, std::iter::repeat_n(None, count));
                }
            }
            let extra = label.into_iter().chain(std::iter::repeat_n("", height));
            self.rows.splice(
                at..at,
                extra.map(|text| {
                    let line = Line::raw(text.to_owned());
                    wrap_line_with_source(line, usize::from(width).max(1), None, |_, _| {
                        SelectableTextRowSource::Image((!text.is_empty()).then_some(id))
                    })
                    .remove(0)
                }),
            );
        }
        self.images = layout;
    }

    pub(super) fn prepend_table(
        &mut self,
        text: Text<'static>,
        width: usize,
        markdown: std::sync::Arc<str>,
        fragments: Vec<TableFragment>,
    ) {
        let lines = text.lines.len() + 1;
        let body_row = self.prepend_text(text, width);
        self.table = Some(Box::new(TablePrefix {
            markdown,
            lines,
            body_row,
            fragments,
        }));
    }

    pub(super) fn animate_headers(
        &mut self,
        headers: &[(usize, FoldId)],
        mode: IconMode,
        frame: usize,
    ) {
        for &(row, _) in headers {
            let Some(row) = self.rows.get_mut(row) else {
                continue;
            };
            if animate_status(&mut row.spans, mode, frame) {
                row.text = row.spans.iter().map(|s| s.content.as_ref()).collect();
                if let SelectableTextRowSource::Exact {
                    line,
                    start_column: 0,
                    ..
                } = row.source
                    && let SelectableTextCopySource::Exact(lines) = &mut self.copy_source
                    && let Some(source) = lines.get_mut(line)
                    && source.len() == row.text.len()
                {
                    source.clone_from(&row.text);
                }
            }
        }
    }

    pub(in crate::tui) fn from_exact_text(text: Text<'static>, width: usize) -> Self {
        let mut builder = ExactTextBuilder::new(width);
        builder.push_block(text.lines, None);
        builder.finish()
    }

    pub(in crate::tui) fn from_markdown_preview(
        preview: MarkdownPreviewText,
        width: usize,
    ) -> Self {
        let width = width.max(1);
        let mut preview = preview;
        let mut body = Self::from_exact_text(std::mem::take(&mut preview.text), width);
        body.copy_source = SelectableTextCopySource::Markdown {
            lines: preview.source_lines.clone(),
            verbatim_select_all: false,
        };
        body.attach_markdown(0, preview);
        for (i, row) in body.rows.iter_mut().enumerate() {
            row.source = SelectableTextRowSource::Markdown(
                body.documents[0]
                    .1
                    .line_source_spans
                    .get(i)
                    .copied()
                    .flatten(),
            );
        }
        body
    }

    pub(super) fn attach_markdown(&mut self, line: usize, mut preview: MarkdownPreviewText) {
        let Some(&base) = self.rows_for_exact_line(line).first() else {
            return;
        };
        if !preview.layout.is_empty()
            && self
                .rows_for_exact_line(line + preview.layout.len() - 1)
                .last()
                == Some(&(base + preview.layout.len() - 1))
        {
            self.documents.push((base, preview));
            return;
        }
        // The selectable wrapper can split diagrams and lines wider than the viewport.
        // Use its actual character ranges, including continuation indentation.
        let layout = std::mem::take(&mut preview.layout);
        let spans = std::mem::take(&mut preview.line_source_spans);
        for (i, runs) in layout.into_iter().enumerate() {
            let rows = self.rows_for_exact_line(line + i);
            let span = spans.get(i).copied().flatten();
            if rows.len() <= 1 {
                preview.layout.push(runs);
                preview.line_source_spans.push(span);
                continue;
            }
            let mut chars = runs
                .iter()
                .flat_map(|run| {
                    run.span
                        .content
                        .char_indices()
                        .map(move |(i, c)| run.slice(i..i + c.len_utf8()))
                })
                .enumerate()
                .peekable();
            for row in rows {
                let row = &self.rows[row];
                let SelectableTextRowSource::Exact {
                    start_column,
                    end_column,
                    ..
                } = row.source
                else {
                    unreachable!()
                };
                let mut part = Vec::new();
                if row.source_text_display_start > 0 {
                    part.push(Run::decoration(
                        " ".repeat(row.source_text_display_start),
                        Style::default(),
                    ));
                }
                while let Some((index, run)) = chars.next_if(|(index, _)| *index < end_column) {
                    if index >= start_column {
                        part.push(run);
                    }
                }
                preview.layout.push(part);
                preview.line_source_spans.push(span);
            }
        }
        self.documents.push((base, preview));
    }

    fn prepend_text(&mut self, mut header: Text<'static>, width: usize) -> usize {
        header.push_line(Line::default());
        let mut prefix = Self::from_exact_text(header, width);
        let SelectableTextCopySource::Exact(mut source) = prefix.copy_source else {
            unreachable!()
        };
        let offset = source.len();
        let markdown_copy_source =
            matches!(&self.copy_source, SelectableTextCopySource::Markdown { .. });
        for line in &mut self.cue_lines {
            *line += offset;
        }
        let lines = match &mut self.copy_source {
            SelectableTextCopySource::Exact(lines) => lines,
            SelectableTextCopySource::Markdown { lines, .. } => {
                for row in &mut prefix.rows {
                    if let SelectableTextRowSource::Exact { line, .. } = row.source {
                        row.source =
                            SelectableTextRowSource::Markdown(Some(MarkdownSourceLineSpan {
                                start: line,
                                end: line,
                            }));
                    }
                }
                lines
            }
        };
        for row in &mut self.rows {
            match &mut row.source {
                SelectableTextRowSource::Exact { line, .. } => *line += offset,
                SelectableTextRowSource::Markdown(Some(span)) if markdown_copy_source => {
                    span.start += offset;
                    span.end += offset;
                }
                SelectableTextRowSource::Markdown(_) | SelectableTextRowSource::Image(_) => {}
            }
        }
        let prepended_rows = prefix.rows.len();
        for range in self
            .call_rows
            .iter_mut()
            .chain(self.focus.iter_mut().map(|(range, _)| range))
            .chain(self.fold_rows.iter_mut().map(|(_, range)| range))
        {
            range.start += prepended_rows;
            range.end += prepended_rows;
        }
        source.append(lines);
        *lines = source;
        for (row, _) in &mut self.documents {
            *row += prepended_rows;
        }
        prefix.rows.append(&mut self.rows);
        self.rows = prefix.rows;
        prepended_rows
    }

    pub(in crate::tui) fn row_count(&self) -> usize {
        self.rows.len().max(1)
    }

    pub(in crate::tui) fn max_scroll(&self, viewport_height: u16) -> usize {
        self.row_count()
            .saturating_sub(viewport_height.max(1) as usize)
    }

    pub(in crate::tui) fn select_all_positions(
        &self,
    ) -> Option<(SelectableTextPosition, SelectableTextPosition)> {
        let last_row = self.rows.len().checked_sub(1)?;
        Some((
            SelectableTextPosition { row: 0, column: 0 },
            SelectableTextPosition {
                row: last_row,
                column: self.rows[last_row].display_width,
            },
        ))
    }

    pub(in crate::tui) fn position_at(
        &self,
        area: Rect,
        scroll: usize,
        column: u16,
        row: u16,
    ) -> Option<SelectableTextPosition> {
        if !selectable_point_in_rect(column, row, area) {
            return None;
        }
        let row_index = scroll.saturating_add(row.saturating_sub(area.y) as usize);
        let body_row = self.rows.get(row_index)?;
        Some(SelectableTextPosition {
            row: row_index,
            column: usize::from(column.saturating_sub(area.x)).min(body_row.display_width),
        })
    }

    pub(in crate::tui) fn drag_position_from(
        &self,
        anchor: SelectableTextPosition,
        position: SelectableTextPosition,
    ) -> SelectableTextPosition {
        let Some(row) = self.rows.get(position.row) else {
            return position;
        };
        if position >= anchor {
            SelectableTextPosition {
                row: position.row,
                column: position.column.saturating_add(1).min(row.display_width),
            }
        } else {
            position
        }
    }

    pub(in crate::tui) fn preserve_markdown_on_select_all(&mut self) {
        if let SelectableTextCopySource::Markdown {
            verbatim_select_all,
            ..
        } = &mut self.copy_source
        {
            *verbatim_select_all = true;
        }
    }

    pub(in crate::tui) fn selected_text(&self, range: SelectableTextRange) -> Option<String> {
        let (start, end) = self.normalized_selection(range)?;
        let all = self.select_all_positions() == Some((start, end));
        if let Some(table) = &self.table
            && all
        {
            let body = self
                .selected_rows_text(
                    SelectableTextPosition {
                        row: table.body_row,
                        column: 0,
                    },
                    SelectableTextPosition {
                        row: self.rows.len().saturating_sub(1),
                        column: self.rows.last().map_or(0, |row| row.display_width),
                    },
                    true,
                )
                .unwrap_or_default();
            return Some(format!("{}\n\n{}", table.markdown, body));
        }
        if (!self.documents.is_empty() || !self.images.fresh())
            && let Some(text) = self.selected_rows_text(start, end, all)
        {
            return Some(text);
        }
        match &self.copy_source {
            SelectableTextCopySource::Exact(lines) => self.selected_exact_text(lines, start, end),
            SelectableTextCopySource::Markdown {
                lines,
                verbatim_select_all,
            } => {
                if *verbatim_select_all && all {
                    return Some(lines.join("\n"));
                }
                self.selected_markdown_source_text(lines, start, end)
            }
        }
    }

    fn selected_rows_text(
        &self,
        mut start: SelectableTextPosition,
        end: SelectableTextPosition,
        all: bool,
    ) -> Option<String> {
        if !self.images.visual_bands.is_empty() {
            if all {
                return self.copy_rows(start, end, true);
            }
            let mut parts = Vec::new();
            let mut shift: isize = 0;
            for band in &self.images.visual_bands {
                let band_start = (band.replace.start as isize + shift).max(0) as usize;
                let band_len = band.rows.len();
                let band_end = band_start + band_len;
                shift += band_len as isize - band.replace.len() as isize;
                if band_start > end.row {
                    break;
                }
                if band_end <= start.row {
                    continue;
                }
                if start.row < band_start {
                    let stop = SelectableTextPosition {
                        row: band_start - 1,
                        column: self.rows[band_start - 1].display_width,
                    };
                    if let Some(text) = self.copy_rows(start, stop, false)
                        && !text.is_empty()
                    {
                        parts.push(text);
                    }
                }
                let range_start = start.row.max(band_start);
                let range_end = end.row.min(band_end.saturating_sub(1));
                for r in range_start..=range_end {
                    let Some(row) = self.rows.get(r) else {
                        continue;
                    };
                    if matches!(row.source, SelectableTextRowSource::Image(Some(_))) {
                        let left = if start.row == r { start.column } else { 0 };
                        let right = if end.row == r {
                            end.column
                        } else {
                            row.display_width
                        };
                        if left < right {
                            let piece = substring_by_char_range(
                                &row.text,
                                char_offset_for_display_column(&row.text, 0, left),
                                char_offset_for_display_column(&row.text, 0, right),
                            );
                            if !piece.is_empty() {
                                parts.push(piece);
                            }
                        }
                    }
                }
                start = SelectableTextPosition {
                    row: band_end,
                    column: 0,
                };
            }
            if start <= end
                && let Some(text) = self.copy_rows(start, end, false)
                && !text.is_empty()
            {
                parts.push(text);
            }
            return (!parts.is_empty()).then(|| parts.join("\n"));
        }
        // Labels have screen coordinates but no source offsets. Keep the original
        // Markdown documents intact for link navigation and selection reflow.
        let mut parts = Vec::new();
        let mut shift = 0;
        let single_row = start.row == end.row;
        for (at, label, height, id) in self.images.additions() {
            let row = at + shift;
            let count = height + usize::from(label.is_some());
            shift += count;
            if row > end.row {
                break;
            }
            if row + count <= start.row {
                continue;
            }
            // Allow selecting a label itself, but keep synthetic labels out of
            // Markdown ranges. copy_fragment already skips their empty runs.
            let label = label.filter(|_| {
                !matches!(id, model_images::LabelId::Embedded(_)) || (single_row && !all)
            });
            if label.is_none()
                && self
                    .documents
                    .iter()
                    .any(|(base, doc)| *base < row && row + count < *base + doc.layout.len())
            {
                continue;
            }
            if start.row < row {
                let stop = SelectableTextPosition {
                    row: row - 1,
                    column: self.rows[row - 1].display_width,
                };
                if let Some(text) = self.copy_rows(start, stop, all) {
                    parts.push(text);
                }
            }
            if let Some(text) = label
                && start.row <= row
            {
                let left = if start.row == row { start.column } else { 0 };
                let right = if end.row == row {
                    end.column
                } else {
                    self.rows[row].display_width
                };
                if left < right {
                    parts.push(substring_by_char_range(
                        text,
                        char_offset_for_display_column(text, 0, left),
                        char_offset_for_display_column(text, 0, right),
                    ));
                }
            }
            start = SelectableTextPosition {
                row: row + count,
                column: 0,
            };
        }
        if start <= end
            && let Some(text) = self.copy_rows(start, end, all)
        {
            parts.push(text);
        }
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    fn copy_rows(
        &self,
        start: SelectableTextPosition,
        end: SelectableTextPosition,
        all: bool,
    ) -> Option<String> {
        if self.documents.is_empty() {
            return match &self.copy_source {
                SelectableTextCopySource::Exact(lines) => {
                    self.selected_exact_text(lines, start, end)
                }
                SelectableTextCopySource::Markdown { lines, .. } => {
                    self.selected_markdown_source_text(lines, start, end)
                }
            };
        }
        let mut cursor = start;
        let mut parts = Vec::new();
        for (base, doc) in &self.documents {
            let limit = base + doc.layout.len();
            if doc.layout.is_empty()
                || limit <= cursor.row
                || *base > end.row
                || limit > self.rows.len()
            {
                continue;
            }
            if cursor.row < *base {
                let last = *base - 1;
                if let SelectableTextCopySource::Exact(lines) = &self.copy_source {
                    parts.push(
                        self.selected_exact_text(
                            lines,
                            cursor,
                            SelectableTextPosition {
                                row: last,
                                column: self.rows[last].display_width,
                            },
                        )
                        .unwrap_or_default(),
                    );
                }
                cursor = SelectableTextPosition {
                    row: *base,
                    column: 0,
                };
            }
            let stop = if end.row >= limit {
                SelectableTextPosition {
                    row: limit - 1,
                    column: self.rows[limit - 1].display_width,
                }
            } else {
                end
            };
            let whole = all && cursor.row <= *base && stop.row + 1 == limit;
            parts.push(doc.copy_fragment(*base, cursor, stop, whole));
            cursor = SelectableTextPosition {
                row: limit,
                column: 0,
            };
            if end.row < limit {
                break;
            }
        }
        if cursor.row <= end.row
            && cursor.row < self.rows.len()
            && let SelectableTextCopySource::Exact(lines) = &self.copy_source
        {
            parts.push(
                self.selected_exact_text(lines, cursor, end)
                    .unwrap_or_default(),
            );
        }
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    fn normalized_selection(
        &self,
        range: SelectableTextRange,
    ) -> Option<(SelectableTextPosition, SelectableTextPosition)> {
        if self.rows.is_empty() || !range.has_selection() {
            return None;
        }
        let anchor = self.clamp_position(range.anchor);
        let focus = self.clamp_position(range.focus);
        if anchor == focus {
            return None;
        }
        Some(if anchor <= focus {
            (anchor, focus)
        } else {
            (focus, anchor)
        })
    }

    pub(in crate::tui) fn clamp_position(
        &self,
        position: SelectableTextPosition,
    ) -> SelectableTextPosition {
        let row = position.row.min(self.rows.len().saturating_sub(1));
        SelectableTextPosition {
            row,
            column: position.column.min(self.rows[row].display_width),
        }
    }

    pub(in crate::tui) fn selected_columns_for_row(
        &self,
        range: Option<SelectableTextRange>,
        row_index: usize,
    ) -> Option<(usize, usize)> {
        let range = range?;
        let (start, end) = self.normalized_selection(range)?;
        if row_index < start.row || row_index > end.row {
            return None;
        }
        let row_width = self.rows.get(row_index)?.display_width;
        let start_column = if row_index == start.row {
            start.column.min(row_width)
        } else {
            0
        };
        let end_column = if row_index == end.row {
            end.column.min(row_width)
        } else {
            row_width
        };
        (start_column < end_column).then_some((start_column, end_column))
    }

    pub(in crate::tui) fn rows_for_exact_line(&self, line_index: usize) -> Vec<usize> {
        // Fold coordinates include status lines that clipboard text omits.
        let line_index = line_index - self.cue_lines.partition_point(|&cue| cue < line_index);
        let start = self.rows.partition_point(|row|matches!(row.source, SelectableTextRowSource::Exact {line,..} if line < line_index));
        let end = self.rows.partition_point(|row|matches!(row.source, SelectableTextRowSource::Exact {line,..} if line <= line_index));
        (start..end).collect()
    }

    pub(in crate::tui) fn pinned_call_row(&self, top: usize) -> Option<usize> {
        let i = self.call_rows.partition_point(|range| range.end <= top);
        self.call_rows
            .get(i)
            .filter(|range| range.start < top)
            .map(|range| range.start)
    }

    pub(super) fn fold_row_range(&self, id: FoldId) -> Option<Range<usize>> {
        self.fold_rows
            .iter()
            .find(|(fold, _)| *fold == id)
            .map(|(_, range)| range.clone())
    }

    fn selected_exact_text(
        &self,
        lines: &[String],
        start: SelectableTextPosition,
        end: SelectableTextPosition,
    ) -> Option<String> {
        let start = self.exact_position_for(start)?;
        let end = self.exact_position_for(end)?;
        if start == end {
            return None;
        }
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        if start.line == end.line {
            return lines
                .get(start.line)
                .map(|line| substring_by_char_range(line, start.column, end.column));
        }
        let mut copied = Vec::new();
        let first = lines.get(start.line)?;
        copied.push(substring_from_char(first, start.column));
        for line_index in start.line.saturating_add(1)..end.line {
            copied.push(lines.get(line_index).cloned().unwrap_or_default());
        }
        let last = lines.get(end.line)?;
        copied.push(substring_until_char(last, end.column));
        Some(copied.join("\n"))
    }

    // Re-anchor in logical text before converting back to wrapped screen
    // coordinates. Streaming can insert lines above an unchanged suffix.
    pub(in crate::tui) fn remap_position(
        &self,
        previous: &Self,
        position: SelectableTextPosition,
    ) -> Option<SelectableTextPosition> {
        if let SelectableTextRowSource::Image(Some(id)) = previous.rows.get(position.row)?.source {
            let row = self.rows.iter().position(
                |row| matches!(row.source, SelectableTextRowSource::Image(Some(key)) if key == id),
            )?;
            return Some(self.clamp_position(SelectableTextPosition { row, ..position }));
        }
        if let (Some(old), Some(new)) = (&previous.table, &self.table) {
            if position.row == 0 {
                return Some(self.clamp_position(position));
            }
            if position.row == old.lines - 1 {
                return Some(SelectableTextPosition {
                    row: new.lines - 1,
                    column: 0,
                });
            }
            if position.row < old.lines {
                let source = old
                    .fragments
                    .iter()
                    .filter(|f| f.row == position.row)
                    .min_by_key(|f| {
                        (
                            f.column > position.column,
                            f.column.abs_diff(position.column),
                        )
                    })?;
                let row = &previous.rows[position.row].text;
                let before = |column| char_offset_for_display_column(row, 0, column) as isize;
                let offset = source.start + before(position.column) - before(source.column);
                let target = new
                    .fragments
                    .iter()
                    .filter(|f| f.cell == source.cell)
                    .min_by_key(|f| (f.start > offset, f.start.abs_diff(offset)))?;
                let row = &self.rows[target.row].text;
                let start = char_offset_for_display_column(row, 0, target.column);
                let end = start + (offset - target.start).max(0) as usize;
                return Some(SelectableTextPosition {
                    row: target.row,
                    column: display_width(&substring_until_char(row, end)),
                });
            }
        }
        for (index, (base, doc)) in previous.documents.iter().enumerate() {
            if (*base..*base + doc.layout.len()).contains(&position.row)
                && let Some(offset) = doc.offset_at(*base, position)
                && let Some((new_base, new_doc)) = self.documents.get(index)
                && (doc.source_lines == new_doc.source_lines
                    || new_doc
                        .source_lines
                        .join("\n")
                        .starts_with(&doc.source_lines.join("\n")))
                && let Some(mapped) = new_doc.position_of(*new_base, offset)
            {
                return Some(mapped);
            }
        }
        let SelectableTextCopySource::Exact(old) = &previous.copy_source else {
            return None;
        };
        let SelectableTextCopySource::Exact(new) = &self.copy_source else {
            return None;
        };
        let anchor = previous.exact_position_for(position)?;
        let text = old.get(anchor.line)?;
        let line =
            if new.get(anchor.line) == Some(text) && old[..=anchor.line] == new[..=anchor.line] {
                anchor.line
            } else {
                let expected = new.len().saturating_sub(old.len() - anchor.line);
                new.iter()
                    .enumerate()
                    .filter(|(_, candidate)| *candidate == text)
                    .min_by_key(|(i, _)| i.abs_diff(expected))
                    .map_or(anchor.line, |(i, _)| i)
            };
        let mut result = None;
        for (index, row) in self.rows.iter().enumerate() {
            let SelectableTextRowSource::Exact {
                line: source,
                start_column,
                end_column,
            } = row.source
            else {
                continue;
            };
            if source > line || (source == line && start_column > anchor.column) {
                break;
            }
            if source == line {
                let count = anchor.column.min(end_column) - start_column;
                let count = match row.label_padding {
                    Some((label, pad)) if count >= label => count + pad,
                    _ => count,
                };
                let prefix = substring_until_char(source_text_for_display_row(row), count);
                result = Some(SelectableTextPosition {
                    row: index,
                    column: row.source_text_display_start
                        + prefix.split('\t').map(display_width).sum::<usize>()
                        + prefix.matches('\t').count() * row.tab_width,
                });
            }
        }
        result
    }

    fn exact_position_for(&self, position: SelectableTextPosition) -> Option<ExactTextPosition> {
        let row = self.rows.get(position.row)?;
        let SelectableTextRowSource::Exact {
            line,
            start_column,
            end_column,
        } = row.source
        else {
            return None;
        };
        let offset = char_offset_for_display_column(
            source_text_for_display_row(row),
            row.tab_width,
            position
                .column
                .saturating_sub(row.source_text_display_start),
        );
        let offset = match row.label_padding {
            Some((label, pad)) if offset > label => label + (offset - label).saturating_sub(pad),
            _ => offset,
        };
        Some(ExactTextPosition {
            line,
            column: start_column.saturating_add(offset).min(end_column),
        })
    }

    fn selected_markdown_source_text(
        &self,
        source_lines: &[String],
        start: SelectableTextPosition,
        end: SelectableTextPosition,
    ) -> Option<String> {
        let mut selected = BTreeSet::new();
        let end_row = if end.column == 0 && end.row > start.row {
            end.row.saturating_sub(1)
        } else {
            end.row
        };
        for row in self
            .rows
            .iter()
            .take(end_row.saturating_add(1))
            .skip(start.row)
        {
            let SelectableTextRowSource::Markdown(Some(source_span)) = row.source else {
                continue;
            };
            for line_index in source_span.start..=source_span.end {
                if line_index < source_lines.len() {
                    selected.insert(line_index);
                }
            }
        }
        if selected.is_empty() {
            return None;
        }
        Some(
            selected
                .into_iter()
                .filter_map(|line_index| source_lines.get(line_index).cloned())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}

pub(in crate::tui) fn render_selectable_text_body(
    frame: &mut Frame<'_>,
    area: Rect,
    body: &SelectableTextBody,
    scroll: usize,
    range: Option<SelectableTextRange>,
    palette: ThemePalette,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    for viewport_row in 0..area.height {
        let row_index = scroll.saturating_add(viewport_row as usize);
        let Some(row) = body.rows.get(row_index) else {
            continue;
        };
        let selection_columns = body.selected_columns_for_row(range, row_index);
        let focus = body
            .focus
            .as_ref()
            .filter(|(rows, _)| rows.contains(&row_index))
            .map(|(_, style)| *style);
        frame.render_widget(
            Paragraph::new(Line::from(selectable_row_spans(
                row,
                selection_columns,
                palette,
                focus,
            )))
            .style(focus.unwrap_or_else(|| {
                palette.text_style().patch(Style {
                    bg: row.background,
                    ..Style::default()
                })
            })),
            Rect {
                x: area.x,
                y: area.y.saturating_add(viewport_row),
                width: area.width,
                height: 1,
            },
        );
    }
}

fn wrap_line_with_source<F>(
    line: Line<'static>,
    width: usize,
    indents: Option<(usize, usize)>,
    mut source_for_row: F,
) -> Vec<SelectableTextRow>
where
    F: FnMut(usize, usize) -> SelectableTextRowSource,
{
    let width = width.max(1);
    let background = line.style.bg;
    selectable_wrap_styled_line(line, width, indents)
        .into_iter()
        .map(|row| SelectableTextRow {
            background,
            label_padding: None,
            tab_width: message_tab_width(width, indents),
            source: source_for_row(row.source_start_column, row.source_end_column),
            spans: row.spans,
            text: row.text,
            display_width: row.display_width,
            source_text_display_start: row.source_text_display_start,
        })
        .collect()
}

#[derive(Debug, Clone)]
struct WrappedSelectableLine {
    spans: Vec<Span<'static>>,
    text: String,
    display_width: usize,
    source_text_display_start: usize,
    source_start_column: usize,
    source_end_column: usize,
}

#[derive(Debug, Clone)]
struct SelectableWrapChar {
    ch: char,
    style: Style,
    width: usize,
    source_column: usize,
}

#[derive(Debug, Clone, Copy)]
struct SelectableWrapBreak {
    row_end: usize,
    next_start: usize,
}

fn hanging_indents(width: usize, indent: usize, first: bool) -> (usize, usize) {
    // Leave room for a double-width character even in very narrow panes.
    let indent = if width.saturating_sub(indent) >= 2 {
        indent
    } else {
        0
    };
    (if first { 0 } else { indent }, indent)
}

fn exchange_rows(
    mut line: Line<'static>,
    width: usize,
    edge: &Span<'static>,
    index: usize,
) -> Vec<SelectableTextRow> {
    let stacked = width < 33;
    let indent = if stacked { 2 } else { 9 };
    let label = (line.spans.len() == 2).then(|| line.spans.remove(0));
    let offset = label.as_ref().map_or(0, Span::width);
    let mut rows = wrap_line_with_source(
        line,
        width.saturating_sub(indent).max(1),
        Some((0, 0)),
        |start, end| SelectableTextRowSource::Exact {
            line: index,
            start_column: start + offset,
            end_column: end + offset,
        },
    );
    if stacked && label.is_some() {
        rows.insert(
            0,
            SelectableTextRow {
                label_padding: None,
                background: rows[0].background,
                tab_width: 2,
                spans: vec![],
                text: String::new(),
                display_width: 0,
                source_text_display_start: 0,
                source: SelectableTextRowSource::Exact {
                    line: index,
                    start_column: 0,
                    end_column: offset,
                },
            },
        );
    }
    for (i, row) in rows.iter_mut().enumerate() {
        let mut prefix = vec![edge.clone()];
        let first = i == 0 && label.is_some();
        if first {
            prefix.push(label.clone().unwrap());
            if let SelectableTextRowSource::Exact { start_column, .. } = &mut row.source {
                *start_column = 0;
            }
        }
        let padding = if stacked {
            0
        } else {
            7 - if first { offset } else { 0 }
        };
        if first && !stacked {
            row.label_padding = Some((offset, padding));
        }
        prefix.push(Span::raw(" ".repeat(padding)));
        row.source_text_display_start = if first { 2 } else { indent };
        row.display_width += if stacked && first { 2 + offset } else { indent };
        let prefix_text: String = prefix.iter().map(|s| s.content.as_ref()).collect();
        row.text.insert_str(0, &prefix_text);
        prefix.append(&mut row.spans);
        row.spans = prefix;
    }
    rows
}

pub(super) fn exchange_preview(
    line: &Line<'static>,
    width: usize,
    edge: &Span<'static>,
) -> Vec<Line<'static>> {
    exchange_preview_with_offsets(line, width, edge, |_| {})
}

pub(super) fn exchange_preview_with_offsets(
    line: &Line<'static>,
    width: usize,
    edge: &Span<'static>,
    mut record: impl FnMut(usize),
) -> Vec<Line<'static>> {
    exchange_rows(line.clone(), width, edge, 0)
        .into_iter()
        .map(|r| {
            if let SelectableTextRowSource::Exact { start_column, .. } = r.source {
                record(start_column);
            }
            Line::from(r.spans).style(line.style)
        })
        .collect()
}

pub(super) fn wrap_user_preview(
    line: &Line<'static>,
    width: usize,
    indent: usize,
    first: bool,
    mut record: impl FnMut(usize),
) -> Vec<Line<'static>> {
    let indents = Some(hanging_indents(width, indent, first));
    selectable_wrap_styled_line(line.clone(), width, indents)
        .into_iter()
        .map(|mut row| {
            record(row.source_start_column);
            row.spans.push(Span::raw(
                " ".repeat(width.saturating_sub(row.display_width)),
            ));
            Line::from(row.spans).style(line.style)
        })
        .collect()
}

fn message_tab_width(width: usize, indents: Option<(usize, usize)>) -> usize {
    if indents.is_some() { width.min(2) } else { 0 }
}

fn selectable_wrap_styled_line(
    line: Line<'static>,
    width: usize,
    indents: Option<(usize, usize)>,
) -> Vec<WrappedSelectableLine> {
    let width = width.max(1);
    let chars = selectable_wrap_chars(line, message_tab_width(width, indents));
    if chars.is_empty() {
        return vec![WrappedSelectableLine {
            spans: Vec::new(),
            text: String::new(),
            display_width: 0,
            source_text_display_start: 0,
            source_start_column: 0,
            source_end_column: 0,
        }];
    }

    let (first_indent, continuation_indent) =
        indents.unwrap_or_else(|| (0, continuation_indent_width(&chars, width)));
    let mut rows = Vec::new();
    let mut start = 0_usize;
    let mut continuation = false;
    while start < chars.len() {
        let prefix_width = if continuation {
            continuation_indent.min(width.saturating_sub(1))
        } else {
            first_indent
        };
        let available_width = width.saturating_sub(prefix_width).max(1);
        // The marker and any typed leading spaces are part of the first word.
        let protected = indents.map(|(first, rest)| if first == 0 { rest } else { 0 });
        let line_break = wrap_next_break(&chars, start, available_width, protected);
        if line_break.row_end <= start && line_break.next_start <= start {
            break;
        }
        rows.push(wrapped_line_from_chars(
            &chars,
            start,
            line_break.row_end.max(start + 1).min(chars.len()),
            prefix_width,
        ));
        start = line_break
            .next_start
            .max(line_break.row_end)
            .min(chars.len());
        continuation = true;
    }
    rows
}

fn selectable_char_width(ch: char, tab_width: usize) -> usize {
    if ch == '\t' {
        tab_width
    } else {
        UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

fn selectable_wrap_chars(line: Line<'static>, tab_width: usize) -> Vec<SelectableWrapChar> {
    let mut chars = Vec::new();
    let mut source_column = 0_usize;
    for span in line.spans {
        let style = span.style;
        for ch in span.content.chars() {
            chars.push(SelectableWrapChar {
                ch,
                style,
                width: selectable_char_width(ch, tab_width),
                source_column,
            });
            source_column = source_column.saturating_add(1);
        }
    }
    chars
}

fn wrap_next_break(
    chars: &[SelectableWrapChar],
    start: usize,
    available_width: usize,
    protected: Option<usize>,
) -> SelectableWrapBreak {
    let available_width = available_width.max(1);
    let mut used = 0_usize;
    let mut fit_end = start;
    let mut last_whitespace = None;
    let mut last_separator = None;
    let mut seen_non_whitespace = false;

    for index in start..chars.len() {
        let ch = chars[index].ch;
        let char_width = chars[index].width;
        if char_width > 0 && used > 0 && used.saturating_add(char_width) > available_width {
            break;
        }
        if char_width > 0 && used == 0 && char_width > available_width {
            fit_end = index.saturating_add(1);
            break;
        }
        used = used.saturating_add(char_width);
        fit_end = index.saturating_add(1);
        if index < protected.unwrap_or(0) {
            continue;
        }
        if ch.is_whitespace() {
            if seen_non_whitespace {
                last_whitespace = Some(SelectableWrapBreak {
                    row_end: index,
                    next_start: skip_whitespace(chars, index.saturating_add(1)),
                });
            }
        } else {
            seen_non_whitespace = true;
            if is_separator(ch) {
                last_separator = Some(SelectableWrapBreak {
                    row_end: index.saturating_add(1),
                    next_start: index.saturating_add(1),
                });
            }
        }
    }

    if fit_end >= chars.len() {
        return SelectableWrapBreak {
            row_end: chars.len(),
            next_start: chars.len(),
        };
    }
    if protected.is_some() && seen_non_whitespace && chars[fit_end].ch.is_whitespace() {
        return SelectableWrapBreak {
            row_end: fit_end,
            next_start: skip_whitespace(chars, fit_end),
        };
    }
    last_whitespace
        .or(last_separator)
        .filter(|line_break| line_break.row_end > start || line_break.next_start > start)
        .unwrap_or(SelectableWrapBreak {
            row_end: fit_end.max(start.saturating_add(1)).min(chars.len()),
            next_start: fit_end.max(start.saturating_add(1)).min(chars.len()),
        })
}

fn skip_whitespace(chars: &[SelectableWrapChar], mut index: usize) -> usize {
    while index < chars.len() && chars[index].ch.is_whitespace() {
        index = index.saturating_add(1);
    }
    index
}

fn is_separator(ch: char) -> bool {
    matches!(ch, '/' | '\\' | '-' | '_' | '.')
}

fn wrapped_line_from_chars(
    chars: &[SelectableWrapChar],
    start: usize,
    end: usize,
    prefix_width: usize,
) -> WrappedSelectableLine {
    let mut spans = Vec::new();
    let mut text = String::new();
    let mut display_width = 0_usize;
    if prefix_width > 0 {
        let prefix = " ".repeat(prefix_width);
        spans.push(Span::raw(prefix.clone()));
        text.push_str(&prefix);
        display_width = display_width.saturating_add(prefix_width);
    }
    for item in chars.iter().take(end).skip(start) {
        // Expand only the painted spans. Selection still addresses one source tab.
        if item.ch == '\t' && item.width > 0 {
            for _ in 0..item.width {
                push_span_char(&mut spans, ' ', item.style);
            }
        } else {
            push_span_char(&mut spans, item.ch, item.style);
        }
        text.push(item.ch);
        display_width = display_width.saturating_add(item.width);
    }
    WrappedSelectableLine {
        spans,
        text,
        display_width,
        source_text_display_start: prefix_width,
        source_start_column: chars.get(start).map(|item| item.source_column).unwrap_or(0),
        source_end_column: chars
            .get(end.saturating_sub(1))
            .map(|item| item.source_column.saturating_add(1))
            .unwrap_or_else(|| chars.get(start).map(|item| item.source_column).unwrap_or(0)),
    }
}

fn continuation_indent_width(chars: &[SelectableWrapChar], width: usize) -> usize {
    let max_indent = width.saturating_sub(1);
    if max_indent == 0 {
        return 0;
    }
    let leading = chars
        .iter()
        .take_while(|item| item.ch.is_whitespace())
        .map(|item| item.width)
        .sum::<usize>();
    let index = chars
        .iter()
        .take_while(|item| item.ch.is_whitespace())
        .count();
    let mut indent = leading;

    if let Some(marker_width) = bullet_marker_width(chars, index) {
        indent = indent.saturating_add(marker_width);
    } else if let Some(marker_width) = numbered_marker_width(chars, index) {
        indent = indent.saturating_add(marker_width);
    }

    indent.min(max_indent)
}

fn bullet_marker_width(chars: &[SelectableWrapChar], index: usize) -> Option<usize> {
    let marker = chars.get(index)?.ch;
    if !matches!(marker, '-' | '*' | '+') {
        return None;
    }
    let mut end = index.saturating_add(1);
    if !chars.get(end).is_some_and(|item| item.ch.is_whitespace()) {
        return None;
    }
    end = skip_whitespace(chars, end);
    Some(chars[index..end].iter().map(|item| item.width).sum())
}

fn numbered_marker_width(chars: &[SelectableWrapChar], index: usize) -> Option<usize> {
    let mut end = index;
    while chars.get(end).is_some_and(|item| item.ch.is_ascii_digit()) {
        end = end.saturating_add(1);
    }
    if end == index
        || !chars
            .get(end)
            .is_some_and(|item| matches!(item.ch, '.' | ')'))
    {
        return None;
    }
    end = end.saturating_add(1);
    if !chars.get(end).is_some_and(|item| item.ch.is_whitespace()) {
        return None;
    }
    end = skip_whitespace(chars, end);
    Some(chars[index..end].iter().map(|item| item.width).sum())
}

fn source_text_for_display_row(row: &SelectableTextRow) -> &str {
    if row.source_text_display_start == 0 {
        return &row.text;
    }
    row.text
        .char_indices()
        .scan(0_usize, |display_width, (byte_index, ch)| {
            let current = *display_width;
            *display_width = display_width.saturating_add(UnicodeWidthChar::width(ch).unwrap_or(0));
            Some((byte_index, current))
        })
        .find(|(_, display_width)| *display_width >= row.source_text_display_start)
        .map(|(byte_index, _)| &row.text[byte_index..])
        .unwrap_or("")
}

fn selectable_row_spans(
    row: &SelectableTextRow,
    selection_columns: Option<(usize, usize)>,
    palette: ThemePalette,
    focus: Option<Style>,
) -> Vec<Span<'static>> {
    let Some((selection_start, selection_end)) = selection_columns else {
        return row.spans.clone();
    };
    let mut spans = Vec::new();
    let mut display_column = 0_usize;
    for span in &row.spans {
        let base_style = span.style;
        let mut selected_style = base_style.patch(palette.selection_style());
        if let Some(focus) = focus {
            let underlying = focus.patch(base_style);
            if underlying.fg == selected_style.fg && underlying.bg == selected_style.bg {
                selected_style = selected_style.add_modifier(Modifier::UNDERLINED);
            }
        }
        for ch in span.content.chars() {
            let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            let selected = if char_width == 0 {
                selection_start <= display_column && display_column < selection_end
            } else {
                display_column < selection_end
                    && display_column.saturating_add(char_width) > selection_start
            };
            let style = if selected { selected_style } else { base_style };
            push_span_char(&mut spans, ch, style);
            display_column = display_column.saturating_add(char_width);
        }
    }
    spans
}

fn push_span_char(spans: &mut Vec<Span<'static>>, ch: char, style: Style) {
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.content.to_mut().push(ch);
        return;
    }
    spans.push(Span::styled(ch.to_string(), style));
}

fn line_plain_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

fn char_offset_for_display_column(text: &str, tab_width: usize, display_column: usize) -> usize {
    let mut used = 0_usize;
    let mut offset = 0_usize;
    for ch in text.chars() {
        let char_width = selectable_char_width(ch, tab_width);
        if char_width > 0 && used.saturating_add(char_width) > display_column {
            break;
        }
        used = used.saturating_add(char_width);
        offset = offset.saturating_add(1);
    }
    offset
}

fn substring_by_char_range(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

fn substring_from_char(text: &str, start: usize) -> String {
    text.chars().skip(start).collect()
}

fn substring_until_char(text: &str, end: usize) -> String {
    text.chars().take(end).collect()
}

fn selectable_point_in_rect(x: u16, y: u16, rect: Rect) -> bool {
    x >= rect.x
        && x < rect.x.saturating_add(rect.width)
        && y >= rect.y
        && y < rect.y.saturating_add(rect.height)
}
