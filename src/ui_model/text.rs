use std::borrow::Cow;

use super::TextStyle;

#[allow(dead_code)] // Wave 1/2 rich-text builders produce StyledSpan/StyledLine/StyledText.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct StyledSpan {
    pub(crate) content: Cow<'static, str>,
    pub(crate) style: TextStyle,
}

#[allow(dead_code)] // Wave 1/2 rich-text builders compose StyledSpan values.
impl StyledSpan {
    pub(crate) fn raw(content: impl Into<Cow<'static, str>>) -> Self {
        Self {
            content: content.into(),
            style: TextStyle::default(),
        }
    }

    pub(crate) fn styled(content: impl Into<Cow<'static, str>>, style: TextStyle) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }

    pub(crate) fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn patch_style(mut self, style: TextStyle) -> Self {
        self.style = self.style.patch(style);
        self
    }

    pub(crate) fn content(&self) -> &str {
        self.content.as_ref()
    }
}

impl From<&'static str> for StyledSpan {
    fn from(content: &'static str) -> Self {
        Self::raw(content)
    }
}

impl From<String> for StyledSpan {
    fn from(content: String) -> Self {
        Self::raw(content)
    }
}

impl From<Cow<'static, str>> for StyledSpan {
    fn from(content: Cow<'static, str>) -> Self {
        Self::raw(content)
    }
}

#[allow(dead_code)] // Wave 1/2 rich-text builders produce StyledLine.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct StyledLine {
    pub(crate) spans: Vec<StyledSpan>,
    pub(crate) style: TextStyle,
}

#[allow(dead_code)] // Wave 1/2 rich-text builders compose StyledLine values.
impl StyledLine {
    pub(crate) fn raw(content: impl Into<Cow<'static, str>>) -> Self {
        let spans = match content.into() {
            Cow::Borrowed("") => Vec::new(),
            Cow::Borrowed(text) if !text.contains(['\n', '\r']) => {
                vec![StyledSpan::raw(Cow::Borrowed(text))]
            }
            Cow::Borrowed(text) => text
                .lines()
                .map(|line| StyledSpan::raw(Cow::Borrowed(line)))
                .collect(),
            Cow::Owned(text) if text.is_empty() => Vec::new(),
            Cow::Owned(text) if !text.contains(['\n', '\r']) => {
                vec![StyledSpan::raw(Cow::Owned(text))]
            }
            Cow::Owned(text) => text
                .lines()
                .map(|line| StyledSpan::raw(line.to_owned()))
                .collect(),
        };
        Self {
            spans,
            style: TextStyle::default(),
        }
    }

    pub(crate) fn styled(content: impl Into<Cow<'static, str>>, style: TextStyle) -> Self {
        Self::raw(content).style(style)
    }

    pub(crate) fn from_spans(spans: impl Into<Vec<StyledSpan>>) -> Self {
        Self {
            spans: spans.into(),
            style: TextStyle::default(),
        }
    }

    pub(crate) fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn patch_style(mut self, style: TextStyle) -> Self {
        self.style = self.style.patch(style);
        self
    }

    pub(crate) fn push_span(&mut self, span: impl Into<StyledSpan>) {
        self.spans.push(span.into());
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
}

impl From<&'static str> for StyledLine {
    fn from(content: &'static str) -> Self {
        Self::raw(content)
    }
}

impl From<String> for StyledLine {
    fn from(content: String) -> Self {
        Self::raw(content)
    }
}

impl From<Cow<'static, str>> for StyledLine {
    fn from(content: Cow<'static, str>) -> Self {
        Self::raw(content)
    }
}

impl From<StyledSpan> for StyledLine {
    fn from(span: StyledSpan) -> Self {
        Self::from_spans(vec![span])
    }
}

impl From<Vec<StyledSpan>> for StyledLine {
    fn from(spans: Vec<StyledSpan>) -> Self {
        Self::from_spans(spans)
    }
}

#[allow(dead_code)] // Wave 1/2 rich-text builders produce StyledText.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct StyledText {
    pub(crate) lines: Vec<StyledLine>,
    pub(crate) style: TextStyle,
}

#[allow(dead_code)] // Wave 1/2 rich-text builders compose StyledText values.
impl StyledText {
    pub(crate) fn raw(content: impl Into<Cow<'static, str>>) -> Self {
        let lines = match content.into() {
            Cow::Borrowed("") => vec![StyledLine::raw("")],
            Cow::Borrowed(text) if !text.contains(['\n', '\r']) => {
                vec![StyledLine::raw(Cow::Borrowed(text))]
            }
            Cow::Borrowed(text) => text
                .lines()
                .map(|line| StyledLine::raw(Cow::Borrowed(line)))
                .collect(),
            Cow::Owned(text) if text.is_empty() => vec![StyledLine::raw("")],
            Cow::Owned(text) if !text.contains(['\n', '\r']) => {
                vec![StyledLine::raw(Cow::Owned(text))]
            }
            Cow::Owned(text) => text
                .lines()
                .map(|line| StyledLine::raw(line.to_owned()))
                .collect(),
        };
        Self {
            lines,
            style: TextStyle::default(),
        }
    }

    pub(crate) fn styled(content: impl Into<Cow<'static, str>>, style: TextStyle) -> Self {
        Self::raw(content).style(style)
    }

    pub(crate) fn from_lines(lines: impl Into<Vec<StyledLine>>) -> Self {
        Self {
            lines: lines.into(),
            style: TextStyle::default(),
        }
    }

    pub(crate) fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn patch_style(mut self, style: TextStyle) -> Self {
        self.style = self.style.patch(style);
        self
    }

    pub(crate) fn push_line(&mut self, line: impl Into<StyledLine>) {
        self.lines.push(line.into());
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

impl From<&'static str> for StyledText {
    fn from(content: &'static str) -> Self {
        Self::raw(content)
    }
}

impl From<String> for StyledText {
    fn from(content: String) -> Self {
        Self::raw(content)
    }
}

impl From<Cow<'static, str>> for StyledText {
    fn from(content: Cow<'static, str>) -> Self {
        Self::raw(content)
    }
}

impl From<StyledLine> for StyledText {
    fn from(line: StyledLine) -> Self {
        Self::from_lines(vec![line])
    }
}

impl From<Vec<StyledLine>> for StyledText {
    fn from(lines: Vec<StyledLine>) -> Self {
        Self::from_lines(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_model::{ColorValue, TextModifiers};

    #[test]
    fn styled_span_borrowed_owned_and_style_patching() {
        let borrowed = StyledSpan::from("hello");
        assert!(matches!(borrowed.content, Cow::Borrowed("hello")));
        assert_eq!(borrowed.content(), "hello");
        assert!(borrowed.style.is_default());

        let owned = StyledSpan::from(String::from("world"));
        assert!(matches!(owned.content, Cow::Owned(_)));
        assert_eq!(owned.content(), "world");

        let from_cow = StyledSpan::from(Cow::Borrowed("cow"));
        assert_eq!(from_cow.content(), "cow");

        let base = TextStyle::new().fg(ColorValue::Cyan).bold();
        let patched = StyledSpan::styled("label", base)
            .patch_style(TextStyle::new().bg(ColorValue::Black).italic());
        assert_eq!(patched.style.fg, Some(ColorValue::Cyan));
        assert_eq!(patched.style.bg, Some(ColorValue::Black));
        assert_eq!(
            patched.style.modifiers,
            TextModifiers::BOLD | TextModifiers::ITALIC
        );

        let replaced = patched.style(TextStyle::new().fg(ColorValue::Red));
        assert_eq!(replaced.style.fg, Some(ColorValue::Red));
        assert_eq!(replaced.style.bg, None);
        assert!(replaced.style.modifiers.is_empty());
    }

    #[test]
    fn styled_line_construction_and_conversions() {
        assert!(StyledLine::default().is_empty());
        assert!(StyledLine::raw("").is_empty());

        let mut line = StyledLine::from("first");
        assert!(!line.is_empty());
        assert!(matches!(line.spans[0].content, Cow::Borrowed("first")));

        line.push_span(StyledSpan::styled(
            " second",
            TextStyle::new().fg(ColorValue::Green),
        ));
        assert_eq!(line.spans.len(), 2);

        let styled_line = StyledLine::styled("dimmed", TextStyle::new().dim())
            .patch_style(TextStyle::new().fg(ColorValue::Gray));
        assert_eq!(styled_line.style.fg, Some(ColorValue::Gray));
        assert_eq!(styled_line.style.modifiers, TextModifiers::DIM);
        assert!(styled_line.spans[0].style.is_default());

        let from_span = StyledLine::from(StyledSpan::raw("solo"));
        assert_eq!(from_span.spans, vec![StyledSpan::raw("solo")]);

        let from_vec = StyledLine::from(vec![StyledSpan::raw("a"), StyledSpan::raw("b")]);
        assert_eq!(from_vec.spans.len(), 2);

        let from_owned = StyledLine::from(String::from("owned"));
        assert!(matches!(from_owned.spans[0].content, Cow::Owned(_)));
    }

    #[test]
    fn styled_text_multiline_splitting_and_style_precedence() {
        assert!(StyledText::default().is_empty());

        let empty_raw = StyledText::raw("");
        assert_eq!(empty_raw.lines, vec![StyledLine::default()]);

        let single_borrowed = StyledText::raw("single line");
        assert_eq!(single_borrowed.lines.len(), 1);
        assert!(matches!(
            single_borrowed.lines[0].spans[0].content,
            Cow::Borrowed("single line")
        ));

        let single_owned = StyledText::from(String::from("owned single"));
        assert_eq!(single_owned.lines.len(), 1);
        assert!(matches!(
            single_owned.lines[0].spans[0].content,
            Cow::Owned(_)
        ));

        let multi_borrowed = StyledText::raw("alpha\nbeta\r\ngamma");
        assert_eq!(
            multi_borrowed.lines,
            vec![
                StyledLine::raw("alpha"),
                StyledLine::raw("beta"),
                StyledLine::raw("gamma"),
            ]
        );
        for line in &multi_borrowed.lines {
            assert!(matches!(line.spans[0].content, Cow::Borrowed(_)));
        }

        let multi_owned = StyledText::styled(
            String::from("one\n\ntwo"),
            TextStyle::new().fg(ColorValue::Yellow),
        )
        .patch_style(TextStyle::new().bold());
        assert_eq!(
            multi_owned.lines,
            vec![
                StyledLine::raw("one"),
                StyledLine::raw(""),
                StyledLine::raw("two"),
            ]
        );
        assert_eq!(multi_owned.style.fg, Some(ColorValue::Yellow));
        assert_eq!(multi_owned.style.modifiers, TextModifiers::BOLD);

        let mut built = StyledText::from(StyledLine::raw("head"));
        built.push_line("tail");
        assert_eq!(built.lines.len(), 2);

        let from_vec = StyledText::from(vec![StyledLine::raw("x"), StyledLine::raw("y")]);
        assert_eq!(from_vec.lines.len(), 2);
    }
}
