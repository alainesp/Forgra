use super::*;
use crate::tui::display_width as terminal_display_width;
use ratatui::text::Span;

fn span_text(spans: &[Span<'_>]) -> String {
    spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

#[test]
fn span_width_and_truncation_use_terminal_display_width() {
    let spans = vec![Span::raw("a界"), Span::raw("b界c")];

    assert_eq!(spans_width(&spans), 7);

    let truncated = truncate_spans_to_width(spans, 6);
    let text = span_text(&truncated);

    assert_eq!(text, "a界b界");
    assert_eq!(terminal_display_width(&text), 6);
}
