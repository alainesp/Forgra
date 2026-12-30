use super::*;

#[test]
fn dialog_text_box_wrap_keeps_cursor_on_continuation_inside_final_grapheme() {
    let mut terminal = Terminal::new(TestBackend::new(16, 8)).unwrap();
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let palette = ThemePalette::default();
    for text in ["abc👩‍💻", "abcde\u{301}"] {
        let mut edit = DialogTextEditState::new();
        edit.insert_str_at_cursor(text);
        edit.move_cursor_left();
        let view = dialog_text_viewport_at(text, 5, edit.cursor);
        assert_eq!((view.cursor_row, view.cursor_col), (1, 0), "{text:?}");
        assert_eq!(view.rows[0], text);
        edit.caret_epoch = Instant::now() + Duration::from_secs(60);
        terminal
            .draw(|frame| {
                let target = render_dialog_text_box(frame, area, &edit, None, palette);
                frame.set_cursor_position(target.unwrap());
            })
            .unwrap();
        assert_eq!(
            terminal.backend().cursor_position(),
            Position::new(x, area.y + 1)
        );
        assert_eq!(edit.text, text);
    }
}

#[test]
fn dialog_text_box_wrap_places_backend_cursor_after_a_full_row() {
    let mut edit = DialogTextEditState::new();
    let mut terminal = Terminal::new(TestBackend::new(16, 8)).unwrap();
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let palette = ThemePalette::default();
    for (text, row) in [
        ("abcde", 1),
        ("abcde ", 1),
        ("abcde\n", 1),
        ("abcde\n\n", 2),
        ("abcde\n12345", 2),
    ] {
        edit.text = text.to_owned();
        edit.cursor = text.len();
        edit.caret_epoch = Instant::now() + Duration::from_secs(60);
        terminal
            .draw(|frame| {
                let target = render_dialog_text_box(frame, area, &edit, None, palette);
                frame.set_cursor_position(target.unwrap());
            })
            .unwrap();
        let backend = terminal.backend();
        assert_eq!(backend.cursor_position(), Position::new(x, area.y + row));
        assert_eq!(buffer_row_text(backend.buffer(), area.y, x, 5), "abcde");
        assert_eq!(edit.text, text);
    }
}

#[test]
fn dialog_text_delete_forward_deletes_unicode_and_is_noop_at_end() {
    let mut edit = DialogTextEditState::new();
    edit.text = "aébc".to_owned();
    edit.cursor = 1;
    edit.delete_at_cursor();
    assert_eq!(edit.text, "abc");
    assert_eq!(edit.cursor, 1);
    edit.cursor = edit.text.len();
    edit.delete_at_cursor();
    assert_eq!(edit.text, "abc");
    let action = handle_dialog_text_edit_key(
        &mut edit,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
    );
    assert_eq!(action, DialogTextEditKeyAction::Edited);
    assert_eq!(edit.text, "abc");
}
