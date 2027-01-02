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

fn composer_editing_app(
    prompt_width: u16,
) -> (
    TestTempDir,
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<TaskEvent>,
) {
    let (temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.slash_completion = None;
    app.composer.file_completion = None;
    app.layout.composer_prompt = Some(Rect::new(
        0,
        0,
        prompt_width.saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16),
        3,
    ));
    (temp, app, tx, logs)
}

fn send_key(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    logs: &mpsc::UnboundedSender<TaskEvent>,
    code: KeyCode,
) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), tx, logs)
        .unwrap();
}

#[test]
fn composer_up_down_navigates_explicit_lines_and_preserves_preferred_column() {
    let (_temp, mut app, tx, logs) = composer_editing_app(40);
    app.composer.set_prompt("abcdefgh\nxy\n12345678".to_owned());
    app.composer.cursor = "abcdef".len();

    // Down across shorter middle line clamps to row 1 end, then restores col 6 on row 2.
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.cursor, "abcdefgh\nxy".len());
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.cursor, "abcdefgh\nxy\n123456".len());

    // Up reverses through shorter middle line and restores col 6 on row 0.
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, "abcdefgh\nxy".len());
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, "abcdef".len());

    // Wide graphemes map by display column across rows.
    app.composer.set_prompt("a界cd\n123456".to_owned());
    app.composer.cursor = "a界".len(); // display col 3
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.cursor, "a界cd\n123".len());
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, "a界".len());
}

#[test]
fn composer_up_down_navigates_soft_wrapped_rows_before_history() {
    let (_temp, mut app, tx, logs) = composer_editing_app(12);
    app.composer.prompt_history = vec!["older entry".to_owned()];
    let wrapped = "alpha beta gamma delta epsilon";
    app.composer.set_prompt(wrapped.to_owned());
    app.composer.cursor = wrapped.len();

    // Visual rows at width 12: "alpha beta" (0..10), "gamma delta" (11..22), "epsilon" (23..30).
    // Up from row 2 moves to row 1 (col 7 -> "gamma d|elta"), not history.
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, wrapped);
    assert_eq!(app.composer.cursor, "alpha beta gamma d".len());

    // Up from row 1 moves to row 0 (col 7 -> "alpha b|eta"), still not history.
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, wrapped);
    assert_eq!(app.composer.cursor, "alpha b".len());

    // Up from row 0 falls back to prompt history.
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, "older entry");
    assert_eq!(app.composer.cursor, "older entry".len());

    // Down from the last visual row of the single-line history entry restores the draft at end.
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.prompt, wrapped);
    assert_eq!(app.composer.cursor, wrapped.len());
}

#[test]
fn composer_history_recall_handles_multiline_soft_wrap_and_oldest_boundary() {
    let (_temp, mut app, tx, logs) = composer_editing_app(5);
    app.composer.prompt_history = vec![
        "oldest".to_owned(),
        "aa\nbb".to_owned(),
        "abcdefghij".to_owned(),
    ];
    app.composer.set_prompt("d1\nd2".to_owned());
    app.composer.cursor = 1; // row 0 ("d|1")

    // Recall newest entry ("abcdefghij"), whose row 0 ("abcde") fills max_width=5.
    // Cursor must stay strictly on visual row 0 (before 'e' at byte 4, not byte 5 which maps to row 1).
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, "abcdefghij");
    assert_eq!(app.composer.cursor, 4);

    // Repeated Up steps immediately to the older multiline entry without getting stuck on row 1.
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, "aa\nbb");
    assert_eq!(app.composer.cursor, 2); // end of row 0 ("aa")

    // Down enters row 1 ("bb").
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.prompt, "aa\nbb");
    assert_eq!(app.composer.cursor, "aa\nbb".len());

    // Down at last row steps forward to "abcdefghij" at prompt.len() (last visual row).
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.prompt, "abcdefghij");
    assert_eq!(app.composer.cursor, "abcdefghij".len());

    // Down at last row restores history_draft ("d1\nd2") at prompt.len() (last visual row).
    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.prompt, "d1\nd2");
    assert_eq!(app.composer.cursor, "d1\nd2".len());

    // Navigate all the way back to the oldest history entry (index 0).
    send_key(&mut app, &tx, &logs, KeyCode::Up); // row 1 -> row 0 of draft
    assert_eq!(app.composer.prompt, "d1\nd2");
    assert_eq!(app.composer.cursor, 2);
    send_key(&mut app, &tx, &logs, KeyCode::Up); // -> "abcdefghij" (row 0)
    send_key(&mut app, &tx, &logs, KeyCode::Up); // -> "aa\nbb" (row 0)
    send_key(&mut app, &tx, &logs, KeyCode::Up); // -> "oldest" (row 0)
    assert_eq!(app.composer.prompt, "oldest");
    assert_eq!(app.composer.history_index, Some(0));

    // Move cursor to col 2 on row 0 of oldest entry; pressing Up must NOT snap cursor to end.
    app.composer.cursor = 2;
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.prompt, "oldest");
    assert_eq!(app.composer.cursor, 2);
    assert_eq!(app.composer.history_index, Some(0));

    // With empty history, pressing Up on row 0 leaves cursor in place.
    app.composer.prompt_history.clear();
    app.composer.history_index = None;
    app.composer.set_prompt("hello\nworld".to_owned());
    app.composer.cursor = 2;
    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, 2);
}

#[test]
fn composer_home_end_stay_prompt_wide_and_vertical_moves_respect_collapsed_pastes() {
    let (_temp, mut app, tx, logs) = composer_editing_app(40);
    app.composer.set_prompt("first\nsecond\nthird".to_owned());
    app.composer.cursor = "first\nsec".len();

    send_key(&mut app, &tx, &logs, KeyCode::Home);
    assert_eq!(app.composer.cursor, 0);
    send_key(&mut app, &tx, &logs, KeyCode::End);
    assert_eq!(app.composer.cursor, app.composer.prompt.len());

    // Collapsed paste block between line1 and line3: vertical moves never land inside raw bytes
    // and preserve preferred column across the marker row.
    let prompt = "line1\nPASTE_CONTENT\nline3";
    let paste_start = "line1\n".len();
    let paste_end = "line1\nPASTE_CONTENT".len();
    app.composer.set_prompt(prompt.to_owned());
    app.composer.collapsed_pastes = vec![CollapsedPasteBlock {
        start: paste_start,
        end: paste_end,
        line_count: 4,
    }];
    app.composer.cursor = "lin".len(); // row 0, col 3

    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.cursor, paste_end);

    send_key(&mut app, &tx, &logs, KeyCode::Down);
    assert_eq!(app.composer.cursor, "line1\nPASTE_CONTENT\nlin".len());

    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, paste_start);

    send_key(&mut app, &tx, &logs, KeyCode::Up);
    assert_eq!(app.composer.cursor, "lin".len());
}
