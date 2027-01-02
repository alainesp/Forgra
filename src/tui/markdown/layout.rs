use std::collections::{HashMap, HashSet};
use std::ops::Range;

use percent_encoding::percent_decode_str;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::model::{
    DocumentLink, MarkdownPosition, MarkdownSourceLineSpan, Run, RunKind, SemanticAnsiLine,
    SemanticSpan, SemanticStyle, SharedLink,
};

const TAB_STOP_WIDTH: usize = 4;

// Markdown uses the selectable renderer's zero-width tabs. UnicodeWidthStr
// otherwise counts each tab as one column, shifting selection and hit regions.
pub(super) fn markdown_width(text: &str) -> usize {
    text.split('\t').map(UnicodeWidthStr::width).sum()
}

pub(super) fn wrap(runs: Vec<Run>, width: usize) -> Vec<Vec<Run>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut used = 0;
    for run in runs {
        let text = run.span.content.as_str();
        if used + run.width() <= width {
            used += run.width();
            row.push(run);
            continue;
        }
        let mut start = 0;
        for token in text.split_word_bounds() {
            let token_width = markdown_width(token);
            if !matches!(run.kind, RunKind::Code | RunKind::InlineCode { .. })
                && used == width
                && token.trim().is_empty()
            {
                start += token.len();
                continue;
            }
            if run.kind != RunKind::Code
                && used > 0
                && token_width <= width
                && used + token_width > width
            {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            let end = start + token.len();
            for (i, g) in token.grapheme_indices(true) {
                let w = markdown_width(g);
                if used > 0 && used + w > width {
                    let boundary = end - token.len() + i;
                    if boundary > start {
                        row.push(run.slice(start..boundary));
                    }
                    start = boundary;
                    rows.push(std::mem::take(&mut row));
                    used = 0;
                }
                used += w;
            }
            if end > start {
                row.push(run.slice(start..end));
            }
            start = end;
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

#[derive(Clone)]
struct StyledWrapChar {
    ch: char,
    style: SemanticStyle,
    width: usize,
}

fn tab_stop_spaces(column: usize) -> usize {
    TAB_STOP_WIDTH - (column % TAB_STOP_WIDTH)
}

fn wrap_char_width_at(ch: char, column: usize) -> usize {
    if ch == '\t' {
        tab_stop_spaces(column)
    } else {
        UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

fn styled_wrap_chars(line: &SemanticAnsiLine) -> Vec<StyledWrapChar> {
    let mut chars = Vec::new();
    let mut column = 0_usize;
    for span in &line.spans {
        for ch in span.content.chars() {
            let width = wrap_char_width_at(ch, column);
            chars.push(StyledWrapChar {
                ch,
                style: span.style,
                width,
            });
            column = column.saturating_add(width);
        }
    }
    chars
}

fn semantic_line_from_styled_wrap_chars(chars: Vec<StyledWrapChar>) -> SemanticAnsiLine {
    let mut spans: Vec<SemanticSpan> = Vec::new();
    for unit in chars {
        if unit.ch == '\t' {
            if let Some(last) = spans.last_mut()
                && last.style == unit.style
            {
                for _ in 0..unit.width {
                    last.content.push(' ');
                }
            } else {
                spans.push(SemanticSpan::styled(" ".repeat(unit.width), unit.style));
            }
            continue;
        }
        if let Some(last) = spans.last_mut()
            && last.style == unit.style
        {
            last.content.push(unit.ch);
            continue;
        }
        spans.push(SemanticSpan::styled(unit.ch.to_string(), unit.style));
    }
    SemanticAnsiLine::from_spans(spans)
}

pub(super) fn soft_wrap_semantic_line(
    line: &SemanticAnsiLine,
    max_width: usize,
) -> Vec<SemanticAnsiLine> {
    if max_width == 0 {
        return vec![SemanticAnsiLine::default()];
    }
    let chars = styled_wrap_chars(line);
    if chars.is_empty() {
        return vec![SemanticAnsiLine::default()];
    }
    let indent_len = chars
        .iter()
        .take_while(|unit| unit.ch == ' ' || unit.ch == '\t')
        .count();
    let indent_width = chars
        .iter()
        .take(indent_len)
        .map(|unit| unit.width)
        .sum::<usize>();
    let continuation_prefix = if indent_len > 0 && indent_width < max_width {
        chars[..indent_len].to_vec()
    } else {
        Vec::new()
    };
    let continuation_prefix_width = continuation_prefix
        .iter()
        .map(|unit| unit.width)
        .sum::<usize>();
    let mut rows = Vec::new();
    let mut position = 0_usize;
    let mut first_row = true;
    while position < chars.len() {
        let prefix = if first_row {
            Vec::new()
        } else {
            continuation_prefix.clone()
        };
        let prefix_width = if first_row {
            0
        } else {
            continuation_prefix_width
        };
        let mut row_width = prefix_width;
        let row_start = position;
        let mut cursor = position;
        let mut last_break = None;
        while cursor < chars.len() {
            let char_width = chars[cursor].width;
            if row_width.saturating_add(char_width) > max_width {
                if cursor == row_start {
                    cursor = cursor.saturating_add(1);
                }
                break;
            }
            row_width = row_width.saturating_add(char_width);
            cursor += 1;
            if chars[cursor.saturating_sub(1)].ch.is_whitespace() {
                last_break = Some(cursor);
            }
            if row_width == max_width {
                break;
            }
        }
        if cursor <= row_start {
            cursor = row_start.saturating_add(1).min(chars.len());
        }
        let mut row_end = cursor;
        let mut next_position = cursor;
        if cursor < chars.len()
            && let Some(break_after) = last_break.filter(|break_after| *break_after > row_start)
        {
            row_end = break_after;
            while row_end > row_start && chars[row_end - 1].ch.is_whitespace() {
                row_end -= 1;
            }
            next_position = break_after;
            while next_position < chars.len() && chars[next_position].ch.is_whitespace() {
                next_position += 1;
            }
        }
        if row_end <= row_start {
            row_end = cursor;
            next_position = cursor;
        }
        let mut row_chars = prefix;
        row_chars.extend_from_slice(&chars[row_start..row_end]);
        rows.push(semantic_line_from_styled_wrap_chars(row_chars));
        position = next_position;
        first_row = false;
    }
    rows
}

fn layout_fragments(
    layout: &[Vec<Run>],
    base: usize,
) -> impl Iterator<Item = (MarkdownPosition, &Run)> {
    layout.iter().enumerate().flat_map(move |(i, row)| {
        let mut column = 0;
        row.iter().map(move |r| {
            let pos = MarkdownPosition {
                row: base + i,
                column,
            };
            column += r.width();
            (pos, r)
        })
    })
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SemanticLayoutRef<'a> {
    layout: &'a [Vec<Run>],
    source_lines: &'a [String],
    line_source_spans: &'a [Option<MarkdownSourceLineSpan>],
    recovered_unclosed_starts: &'a [usize],
}

impl<'a> SemanticLayoutRef<'a> {
    pub(super) fn new(
        layout: &'a [Vec<Run>],
        source_lines: &'a [String],
        line_source_spans: &'a [Option<MarkdownSourceLineSpan>],
        recovered_unclosed_starts: &'a [usize],
    ) -> Self {
        Self {
            layout,
            source_lines,
            line_source_spans,
            recovered_unclosed_starts,
        }
    }

    pub(super) fn fragments(
        &self,
        base: usize,
    ) -> impl Iterator<Item = (MarkdownPosition, &'a Run)> {
        layout_fragments(self.layout, base)
    }

    pub(super) fn offset_at(&self, base: usize, pos: MarkdownPosition) -> Option<usize> {
        let mut column = 0;
        let mut last = None;
        for run in self.layout.get(pos.row.checked_sub(base)?)? {
            let left = column;
            column += run.width();
            if let Some(r) = &run.source {
                if run.kind == RunKind::ListMarker {
                    let text = &run.span.content;
                    if pos.column <= left + text.len() - text.trim_start().len() {
                        return Some(r.start);
                    }
                    continue;
                }
                if pos.column <= column {
                    if run.span.content.is_empty() {
                        return last.or(Some(r.start));
                    }
                    let mut x = left;
                    for (i, g) in run.span.content.grapheme_indices(true) {
                        x += markdown_width(g);
                        if x > pos.column {
                            return Some(r.start + i.min(r.len()));
                        }
                    }
                }
                last = Some(r.end);
            }
        }
        last
    }

    pub(super) fn position_of(&self, base: usize, offset: usize) -> Option<MarkdownPosition> {
        for (mut pos, run) in self.fragments(base) {
            if let Some(r) = &run.source
                && (r.start..=r.end).contains(&offset)
            {
                let text = run.span.content.as_str();
                pos.column += markdown_width(text.get(..offset - r.start).unwrap_or(text));
                // An anchor before a zero-width leading tab includes the gutter.
                // At the first letter's column the tab would be skipped on copy.
                if run.kind == RunKind::Code && offset == r.start && text.starts_with('\t') {
                    pos.column = pos.column.saturating_sub(1);
                }
                return Some(pos);
            }
        }
        None
    }

    pub(super) fn link_at(&self, row: usize, column: usize) -> Option<String> {
        let mut x = 0;
        for r in self.layout.get(row)? {
            x += r.width();
            if column < x {
                return r.link.as_ref().map(|l| l.destination.clone());
            }
        }
        None
    }

    pub(super) fn copy_fragment(
        &self,
        base: usize,
        start: MarkdownPosition,
        end: MarkdownPosition,
        all: bool,
    ) -> String {
        let source = self.source_lines.join("\n");
        if all {
            return source;
        }
        let span = |row: usize| {
            self.line_source_spans
                .get(row.checked_sub(base)?)
                .copied()
                .flatten()
                .filter(|s| s.end < self.source_lines.len())
        };
        let mut first = None;
        let mut last = None;
        let mut plain = String::new();
        let mut first_end = None;
        let mut last_start = 0;
        let mut previous = None;
        let mut code = true;
        let mut inline = true;
        let mut links: Vec<(Range<usize>, &SharedLink)> = Vec::new();
        let mut incomplete = HashSet::new();
        let mut before = None;
        let mut after = None;
        for (mut pos, run) in self.fragments(base) {
            // The marker belongs to a whole item, but not to a command selected alone.
            if run.kind == RunKind::ListMarker {
                let marker = run.span.content.trim_start();
                let indent = run.span.content.len() - marker.len();
                if !marker.is_empty() {
                    pos.column += indent;
                    if pos < start {
                        before = Some(pos.row);
                    } else if pos < end {
                        inline = false;
                    }
                }
                continue;
            }
            let Some(range) = &run.source else { continue };
            // Independently wrapped table columns can interleave pieces of one label.
            if let Some(link) = &run.link {
                let limit = MarkdownPosition {
                    column: pos.column + run.width(),
                    ..pos
                };
                if pos < start || limit > end {
                    incomplete.insert(link.range.start);
                }
            }
            if after.is_some() {
                continue;
            }
            let text = run.span.content.as_str();
            // Blank code lines and empty table cells delimit a complete selection
            // even though they contribute no visible grapheme.
            let blank = text.is_empty().then_some((0, ""));
            for (i, g) in text.grapheme_indices(true).chain(blank) {
                let left = pos;
                pos.column += markdown_width(g);
                if pos < start || (pos == start && !g.is_empty()) {
                    if run.kind != RunKind::Diagram {
                        before = Some(left.row);
                    }
                    continue;
                }
                if left > end || (left == end && !g.is_empty()) {
                    if run.kind != RunKind::Diagram {
                        after = Some(left.row);
                    }
                    break;
                }
                let offset = if range.len() == text.len() {
                    range.start + i
                } else {
                    range.start
                };
                let limit = if range.len() == text.len() {
                    offset + g.len()
                } else {
                    range.end
                };
                let previous_len = plain.len();
                if let Some((row, last_end)) = previous {
                    inline &= last_end == offset;
                    if row != left.row && span(row) != span(left.row) {
                        first_end.get_or_insert(plain.len());
                        last_start = plain.len();
                    } else if row != left.row
                        && let Some(gap) = source.get(last_end..offset)
                    {
                        if run.kind == RunKind::Code {
                            plain.extend(gap.chars().filter(|&ch| matches!(ch, '\r' | '\n')));
                        } else {
                            let gap = gap.trim_matches(['*', '_', '~', '`']);
                            if gap.starts_with(char::is_whitespace)
                                || gap.ends_with(char::is_whitespace)
                            {
                                plain.push(' ');
                            }
                        }
                    }
                }
                let start = plain.len();
                plain.push_str(g);
                if let Some(link) = &run.link {
                    if let Some((range, prev)) = links.last_mut()
                        && range.end == previous_len
                        && SharedLink::ptr_eq(prev, link)
                    {
                        range.end = plain.len();
                    } else {
                        links.push((start..plain.len(), link));
                    }
                }
                previous = Some((left.row, limit));
                first.get_or_insert(left.row);
                last = Some(left.row);
                code &= run.kind == RunKind::Code;
                inline &= matches!(run.kind, RunKind::InlineCode { standalone: true });
            }
        }
        let (Some(a), Some(b)) = (first, last) else {
            return plain;
        };
        let whole_left = before.is_none_or(|i| span(i) != span(a));
        let whole_right = after.is_none_or(|i| span(i) != span(b));
        if code && span(a) == span(b) {
            if whole_left
                && whole_right
                && let Some(s) = span(a)
                && let Some(lines) = self.source_lines.get(s.start..=s.end)
                && let Some(opener) = lines.first()
                && (opener.starts_with("```") || opener.starts_with("~~~"))
            {
                let fence = opener.as_bytes()[0];
                let len = opener.bytes().take_while(|b| *b == fence).count();
                // A recovered outer fence with no intended closer keeps
                // its final fence-looking line as content.
                let closed = !self.recovered_unclosed_starts.contains(&s.start)
                    && lines.len() > 1
                    && lines.last().is_some_and(|s| {
                        s.trim().len() >= len && s.trim().bytes().all(|b| b == fence)
                    });
                let mut text = lines[1..lines.len() - usize::from(closed)].join("\n");
                if text.ends_with('\r') {
                    text.pop();
                }
                return text;
            }
            return plain;
        }
        if inline && links.is_empty() {
            return plain;
        }
        let complete = |link: &SharedLink| !incomplete.contains(&link.range.start);
        let partial = |range: Range<usize>| {
            let mut copied = String::new();
            let mut cursor = range.start;
            let mut emitted = HashSet::new();
            for (part, link) in &links {
                if range.contains(&part.start)
                    && part.end <= range.end
                    && complete(link)
                    && let Some(raw) = source.get(link.range.clone())
                {
                    copied.push_str(&plain[cursor..part.start]);
                    if emitted.insert(link.range.start) {
                        copied.push_str(raw);
                    }
                    cursor = part.end;
                }
            }
            copied.push_str(&plain[cursor..range.end]);
            copied
        };
        let mut copied = String::new();
        let mut raw = 0..0;
        if let (Some(left), Some(right)) = (span(a), span(b))
            && (left != right || (whole_left && whole_right))
        {
            let line_start = |n| {
                self.source_lines[..n]
                    .iter()
                    .map(|s| s.len() + 1)
                    .sum::<usize>()
            };
            let line_end =
                |n: usize| line_start(n) + self.source_lines[n].trim_end_matches('\r').len();
            // Only complete spans own their original delimiters. Keep the source
            // between the two endpoints, including blank lines and fences.
            raw.start = if whole_left {
                line_start(left.start)
            } else {
                copied.push_str(&partial(0..first_end.unwrap_or(plain.len())));
                line_end(left.end)
            };
            raw.end = if whole_right {
                line_end(right.end)
            } else {
                line_start(right.start)
            };
            let Some(middle) = source.get(raw.clone()) else {
                return plain;
            };
            copied.push_str(middle);
            if !whole_right {
                copied.push_str(&partial(last_start..plain.len()));
            }
        } else {
            copied = partial(0..plain.len());
        }
        let mut included = HashSet::new();
        for (_, link) in links {
            if complete(link)
                && let Some(def) = &link.definition
                && !(raw.start <= def.start && def.end <= raw.end)
                && included.insert(def.start)
                && let Some(raw) = source.get(def.clone())
            {
                copied.push_str("\n\n");
                copied.push_str(raw);
            }
        }
        copied
    }
}

pub(super) fn collect_document_links<'a, T>(
    documents: &'a [(usize, T)],
    layout_of: impl Fn(&'a T) -> &'a [Vec<Run>],
    heading_rows_of: impl Fn(&'a T, usize) -> HashMap<String, usize>,
) -> Vec<DocumentLink> {
    let mut links = Vec::new();
    for (base, doc) in documents {
        let mut headings = None;
        for (pos, r) in layout_fragments(layout_of(doc), *base) {
            let Some(link) = r.link.as_ref() else {
                continue;
            };
            let anchor_row = link.destination.strip_prefix('#').and_then(|name| {
                let rows = headings.get_or_insert_with(|| heading_rows_of(doc, *base));
                let name = percent_decode_str(name).decode_utf8().ok()?;
                rows.get(name.as_ref()).copied()
            });
            links.push(DocumentLink {
                anchor_row,
                row: pos.row,
                columns: pos.column..pos.column + r.width(),
                link: link.clone(),
            });
        }
    }
    links
}
