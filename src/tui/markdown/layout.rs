use super::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug)]
pub(in crate::tui) struct MarkdownLink {
    pub range: Range<usize>,
    pub destination: String,
    pub definition: Option<Range<usize>>,
}

pub(in crate::tui) type SharedLink = std::sync::Arc<MarkdownLink>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunKind {
    Text,
    ListMarker,
    InlineCode {
        standalone: bool,
    },
    Code,
    /// Diagram cells select their original fenced source as a single unit.
    Diagram,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct Run {
    pub span: Span<'static>,
    /// UTF-8 bytes in the original document. Borders, padding, and hints have no source.
    pub source: Option<Range<usize>>,
    /// All pieces of the label and hint share the complete link range and destination.
    pub link: Option<SharedLink>,

    pub(super) kind: RunKind,
}

impl Run {
    pub(in crate::tui) fn decoration(text: impl Into<String>, style: Style) -> Self {
        Self {
            span: Span::styled(text.into(), style),
            source: None,
            link: None,
            kind: RunKind::Text,
        }
    }
    pub(in crate::tui) fn slice(&self, part: Range<usize>) -> Self {
        let source = self.source.as_ref().map(|r| {
            if self.kind != RunKind::Diagram && r.len() == self.span.content.len() {
                r.start + part.start..r.start + part.end
            } else {
                r.clone()
            }
        });
        Self {
            span: Span::styled(self.span.content[part].to_owned(), self.span.style),
            source,
            link: self.link.clone(),
            kind: self.kind,
        }
    }
    pub(in crate::tui) fn width(&self) -> usize {
        markdown_width(&self.span.content)
    }
}

// Markdown uses the selectable renderer's zero-width tabs. UnicodeWidthStr
// otherwise counts each tab as one column, shifting selection and hit regions.
fn markdown_width(text: &str) -> usize {
    text.split('\t').map(UnicodeWidthStr::width).sum()
}

pub(super) fn wrap(runs: Vec<Run>, width: usize) -> Vec<Vec<Run>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut used = 0;
    for run in runs {
        let text = run.span.content.as_ref();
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

type Position = SelectableTextPosition;

impl MarkdownPreviewText {
    fn fragments(&self, base: usize) -> impl Iterator<Item = (Position, &Run)> {
        self.layout.iter().enumerate().flat_map(move |(i, row)| {
            let mut column = 0;
            row.iter().map(move |r| {
                let pos = Position {
                    row: base + i,
                    column,
                };
                column += r.width();
                (pos, r)
            })
        })
    }

    pub(in crate::tui) fn offset_at(&self, base: usize, pos: Position) -> Option<usize> {
        let mut column = 0;
        let mut last = None;
        for run in self.layout.get(pos.row - base)? {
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
    pub(in crate::tui) fn position_of(&self, base: usize, offset: usize) -> Option<Position> {
        for (mut pos, run) in self.fragments(base) {
            if let Some(r) = &run.source
                && (r.start..=r.end).contains(&offset)
            {
                let text = run.span.content.as_ref();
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

    pub(in crate::tui) fn link_at(&self, row: usize, column: usize) -> Option<String> {
        let mut x = 0;
        for r in self.layout.get(row)? {
            x += r.width();
            if column < x {
                return r.link.as_ref().map(|l| l.destination.clone());
            }
        }
        None
    }

    pub(in crate::tui) fn copy_fragment(
        &self,
        base: usize,
        start: Position,
        end: Position,
        all: bool,
    ) -> String {
        let source = self.source_lines.join("\n");
        if all {
            return source;
        }
        let span = |row: usize| {
            self.line_source_spans
                .get(row - base)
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
        let mut incomplete = std::collections::HashSet::new();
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
                let limit = Position {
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
            let text = run.span.content.as_ref();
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
            let mut emitted = std::collections::HashSet::new();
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
        let mut included = std::collections::HashSet::new();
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

#[derive(Clone, Debug)]
pub(in crate::tui) struct DocumentLink {
    pub row: usize,
    pub columns: Range<usize>,
    pub link: SharedLink,
    pub anchor_row: Option<usize>,
}
pub(in crate::tui) fn document_links(
    documents: &[(usize, MarkdownPreviewText)],
) -> Vec<DocumentLink> {
    documents
        .iter()
        .flat_map(|(base, doc)| {
            let mut headings = None;
            doc.fragments(*base).filter_map(move |(pos, r)| {
                let link = r.link.as_ref()?;
                let anchor_row = link.destination.strip_prefix('#').and_then(|name| {
                    let rows = headings.get_or_insert_with(|| doc.heading_rows(*base));
                    let name = percent_encoding::percent_decode_str(name)
                        .decode_utf8()
                        .ok()?;
                    rows.get(name.as_ref()).copied()
                });
                Some(DocumentLink {
                    anchor_row,
                    row: pos.row,
                    columns: pos.column..pos.column + r.width(),
                    link: link.clone(),
                })
            })
        })
        .collect()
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
