use super::*;

#[test]
fn composer_wrap_reuses_continuations_and_preserves_separator_offsets() {
    for (text, rows, row, col) in [
        ("abcd", ["", "abcd", ""], 1, 4),
        ("abcde", ["abcde", "", ""], 1, 0),
        ("abcdef", ["abcde", "f", ""], 1, 1),
        ("abcde ", ["abcde", "", ""], 1, 0),
        ("abcd  ", ["abcd ", "", ""], 1, 0),
        ("      ", ["     ", "", ""], 1, 0),
        ("abcde f", ["abcde", "f", ""], 1, 1),
        ("abcde\n", ["abcde", "", ""], 1, 0),
        ("abcde \nf", ["abcde", "f", ""], 1, 1),
        ("abcdefghij", ["abcde", "fghij", ""], 2, 0),
        ("abcde\nfghij", ["abcde", "fghij", ""], 2, 0),
        ("ab cde", ["ab", "cde", ""], 1, 3),
        ("abc界", ["abc界", "", ""], 1, 0),
        ("abc👩‍💻", ["abc👩‍💻", "", ""], 1, 0),
    ] {
        let view = dialog_text_viewport_at(text, 5, text.len());
        assert_eq!(view.rows, rows, "{text:?}");
        assert_eq!((view.cursor_row, view.cursor_col), (row, col), "{text:?}");
        assert_eq!(composer_cursor_for_click(text, &view, row, col), text.len());
    }

    for text in ["abcde", "abcdef", "abcde f", "abcde\nf", "abcd  "] {
        let boundary = dialog_text_viewport_at(text, 5, 5);
        let before = dialog_text_viewport_at(text, 5, 4);
        assert_eq!(boundary.row_ranges, before.row_ranges);
        assert_eq!((boundary.cursor_row, boundary.cursor_col), (1, 0));
        assert_eq!((before.cursor_row, before.cursor_col), (0, 4));
    }
}

#[test]
fn composer_long_prompt_wraps_and_auto_follows_visual_rows() {
    let viewport =
        composer_prompt_viewport_with_rows("alpha beta gamma delta epsilon zeta theta", 12, 4);

    assert_eq!(
        viewport.rows,
        vec![
            "alpha beta".to_owned(),
            "gamma delta".to_owned(),
            "epsilon zeta".to_owned(),
            "theta".to_owned()
        ]
    );
    assert_eq!(viewport.marker_row, 0);
    assert_eq!(viewport.end_row, 3);
}
