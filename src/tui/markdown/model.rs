use std::ops::{BitOr, Range};
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use super::layout::markdown_width;
pub(super) use super::table::TableState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::tui) enum SemanticColor {
    Reset,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    Rgb(u8, u8, u8),
    Indexed(u8),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::tui) struct SemanticModifiers(u16);

impl SemanticModifiers {
    pub(in crate::tui) const EMPTY: Self = Self(0);
    pub(in crate::tui) const BOLD: Self = Self(1 << 0);
    pub(in crate::tui) const DIM: Self = Self(1 << 1);
    pub(in crate::tui) const ITALIC: Self = Self(1 << 2);
    pub(in crate::tui) const UNDERLINED: Self = Self(1 << 3);
    pub(in crate::tui) const SLOW_BLINK: Self = Self(1 << 4);
    pub(in crate::tui) const RAPID_BLINK: Self = Self(1 << 5);
    pub(in crate::tui) const REVERSED: Self = Self(1 << 6);
    pub(in crate::tui) const HIDDEN: Self = Self(1 << 7);
    pub(in crate::tui) const CROSSED_OUT: Self = Self(1 << 8);

    pub(in crate::tui) const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub(in crate::tui) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(in crate::tui) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(in crate::tui) const fn bits(self) -> u16 {
        self.0
    }

    pub(in crate::tui) const fn from_bits_truncate(bits: u16) -> Self {
        const ALL_MASK: u16 = SemanticModifiers::BOLD.0
            | SemanticModifiers::DIM.0
            | SemanticModifiers::ITALIC.0
            | SemanticModifiers::UNDERLINED.0
            | SemanticModifiers::SLOW_BLINK.0
            | SemanticModifiers::RAPID_BLINK.0
            | SemanticModifiers::REVERSED.0
            | SemanticModifiers::HIDDEN.0
            | SemanticModifiers::CROSSED_OUT.0;
        Self(bits & ALL_MASK)
    }
}

impl BitOr for SemanticModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::tui) struct SemanticStyle {
    pub(in crate::tui) fg: Option<SemanticColor>,
    pub(in crate::tui) bg: Option<SemanticColor>,
    pub(in crate::tui) modifiers: SemanticModifiers,
}

impl SemanticStyle {
    pub(in crate::tui) const fn fg(mut self, color: SemanticColor) -> Self {
        self.fg = Some(color);
        self
    }

    pub(in crate::tui) const fn bg(mut self, color: SemanticColor) -> Self {
        self.bg = Some(color);
        self
    }

    pub(in crate::tui) const fn add_modifier(mut self, modifier: SemanticModifiers) -> Self {
        self.modifiers = self.modifiers.union(modifier);
        self
    }

    pub(in crate::tui) const fn patch(self, other: Self) -> Self {
        Self {
            fg: match other.fg {
                Some(color) => Some(color),
                None => self.fg,
            },
            bg: match other.bg {
                Some(color) => Some(color),
                None => self.bg,
            },
            modifiers: self.modifiers.union(other.modifiers),
        }
    }

    pub(in crate::tui) fn strip_color(&mut self) {
        self.fg = None;
        self.bg = None;
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(in crate::tui) struct SemanticSpan {
    pub(in crate::tui) content: String,
    pub(in crate::tui) style: SemanticStyle,
}

impl SemanticSpan {
    pub(in crate::tui) fn raw(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            style: SemanticStyle::default(),
        }
    }

    pub(in crate::tui) fn styled(content: impl Into<String>, style: SemanticStyle) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }

    pub(in crate::tui) fn width(&self) -> usize {
        UnicodeWidthStr::width(self.content.as_str())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(in crate::tui) struct SemanticAnsiLine {
    pub(in crate::tui) spans: Vec<SemanticSpan>,
}

impl SemanticAnsiLine {
    pub(in crate::tui) fn from_spans(spans: Vec<SemanticSpan>) -> Self {
        Self { spans }
    }

    pub(in crate::tui) fn raw(content: impl Into<String>) -> Self {
        Self {
            spans: vec![SemanticSpan::raw(content)],
        }
    }

    pub(in crate::tui) fn styled(content: impl Into<String>, style: SemanticStyle) -> Self {
        Self {
            spans: vec![SemanticSpan::styled(content, style)],
        }
    }

    pub(in crate::tui) fn width(&self) -> usize {
        self.spans.iter().map(SemanticSpan::width).sum()
    }

    pub(in crate::tui) fn is_blank(&self) -> bool {
        self.spans.iter().all(|span| span.content.is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::tui) struct SemanticMarkdownPalette {
    pub(in crate::tui) text: SemanticColor,
    pub(in crate::tui) muted: SemanticColor,
    pub(in crate::tui) accent: SemanticColor,
    pub(in crate::tui) renamed: SemanticColor,
    pub(in crate::tui) warning: SemanticColor,
    pub(in crate::tui) error: SemanticColor,
    pub(in crate::tui) success: SemanticColor,
    pub(in crate::tui) link: SemanticColor,
}

impl SemanticMarkdownPalette {
    pub(in crate::tui) const fn text_style(self) -> SemanticStyle {
        SemanticStyle {
            fg: Some(self.text),
            bg: None,
            modifiers: SemanticModifiers::EMPTY,
        }
    }

    pub(in crate::tui) const fn muted_style(self) -> SemanticStyle {
        SemanticStyle {
            fg: Some(self.muted),
            bg: None,
            modifiers: SemanticModifiers::EMPTY,
        }
    }

    pub(in crate::tui) const fn sky(self) -> SemanticColor {
        self.link
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct MarkdownPreviewOptions {
    pub(in crate::tui) max_width: Option<usize>,
    pub(in crate::tui) ascii: bool,
    pub(in crate::tui) color: bool,
}

impl Default for MarkdownPreviewOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            ascii: false,
            color: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct MarkdownSourceLineSpan {
    pub(in crate::tui) start: usize,
    pub(in crate::tui) end: usize,
}

impl MarkdownSourceLineSpan {
    pub(super) fn merge(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

pub(super) fn merge_optional_source_span(
    current: Option<MarkdownSourceLineSpan>,
    next: Option<MarkdownSourceLineSpan>,
) -> Option<MarkdownSourceLineSpan> {
    match (current, next) {
        (Some(current), Some(next)) => Some(current.merge(next)),
        (Some(current), None) => Some(current),
        (None, Some(next)) => Some(next),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) struct MarkdownPosition {
    pub(in crate::tui) row: usize,
    pub(in crate::tui) column: usize,
}

#[derive(Debug)]
pub(in crate::tui) struct MarkdownLink {
    pub range: Range<usize>,
    pub destination: String,
    pub definition: Option<Range<usize>>,
}

pub(in crate::tui) type SharedLink = Arc<MarkdownLink>;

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
    pub span: SemanticSpan,
    /// UTF-8 bytes in the original document. Borders, padding, and hints have no source.
    pub source: Option<Range<usize>>,
    /// All pieces of the label and hint share the complete link range and destination.
    pub link: Option<SharedLink>,
    pub(super) kind: RunKind,
}

impl Run {
    pub(in crate::tui) fn decoration(
        text: impl Into<String>,
        style: impl Into<SemanticStyle>,
    ) -> Self {
        Self {
            span: SemanticSpan::styled(text.into(), style.into()),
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
            span: SemanticSpan::styled(self.span.content[part].to_owned(), self.span.style),
            source,
            link: self.link.clone(),
            kind: self.kind,
        }
    }

    pub(in crate::tui) fn width(&self) -> usize {
        markdown_width(&self.span.content)
    }
}

#[derive(Clone, Debug)]
pub(in crate::tui) struct DocumentLink {
    pub row: usize,
    pub columns: Range<usize>,
    pub link: SharedLink,
    pub anchor_row: Option<usize>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) struct SemanticMarkdownDocument {
    pub(in crate::tui) lines: Vec<SemanticAnsiLine>,
    pub(in crate::tui) layout: Vec<Vec<Run>>,
    pub(in crate::tui) source_lines: Vec<String>,
    pub(in crate::tui) line_source_spans: Vec<Option<MarkdownSourceLineSpan>>,
    /// Source lines where a recovered outer `markdown` fence has no
    /// intended closer; their final line is content, not a fence.
    pub(in crate::tui) recovered_unclosed_starts: Vec<usize>,
}

#[cfg(test)]
impl SemanticMarkdownDocument {
    pub(super) fn layout_ref(&self) -> super::layout::SemanticLayoutRef<'_> {
        super::layout::SemanticLayoutRef::new(
            &self.layout,
            &self.source_lines,
            &self.line_source_spans,
            &self.recovered_unclosed_starts,
        )
    }
}
