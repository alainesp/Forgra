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
fn centered_rect_clamps_to_small_areas() {
    let area = Rect {
        x: 10,
        y: 20,
        width: 7,
        height: 3,
    };

    assert_eq!(centered_rect(20, 9, area), area);
    assert_eq!(
        centered_rect(3, 1, area),
        Rect {
            x: 12,
            y: 21,
            width: 3,
            height: 1,
        }
    );
    assert_eq!(
        centered_rect(
            4,
            2,
            Rect {
                x: 3,
                y: 4,
                width: 0,
                height: 8,
            }
        ),
        Rect {
            x: 3,
            y: 4,
            width: 0,
            height: 0,
        }
    );
}

#[test]
fn anchored_rect_clamps_to_small_areas() {
    let area = Rect {
        x: 10,
        y: 5,
        width: 8,
        height: 4,
    };
    let anchor = Rect {
        x: 16,
        y: 8,
        width: 4,
        height: 2,
    };

    assert_eq!(anchored_rect(anchor, 20, 9, area), area);
    assert_eq!(
        anchored_rect(
            Rect {
                x: 18,
                y: 10,
                width: 2,
                height: 1,
            },
            4,
            3,
            Rect {
                x: 10,
                y: 5,
                width: 10,
                height: 6,
            }
        ),
        Rect {
            x: 16,
            y: 7,
            width: 4,
            height: 3,
        }
    );
}

#[test]
fn move_index_applies_signed_saturating_offsets() {
    assert_eq!(move_index(2, 5, 0), 2);
    assert_eq!(move_index(1, 5, 2), 3);
    assert_eq!(move_index(3, 5, -2), 1);
    assert_eq!(move_index(2, 5, 99), 4);
    assert_eq!(move_index(2, 5, -99), 0);
    assert_eq!(move_index(2, 0, 1), 0);
    assert_eq!(next_index(3, 5), 4);
    assert_eq!(previous_index(1, 5), 0);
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
