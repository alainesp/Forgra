use super::*;

#[test]
fn live_user_question_notes_text_uses_composer_prefix_and_wrapped_rows() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    let single = text_position(&buffer, "> custom").expect("single-line notes");
    assert_eq!(single.1, label.1.saturating_add(2));
    assert!(!lines[label.1.saturating_add(1) as usize].contains("custom"));
    assert!(!lines[label.1.saturating_add(3) as usize].contains("custom"));

    let notes = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let state = app.user_question_state.as_mut().unwrap();
    state.notes.text = notes.to_owned();
    state.notes.cursor = notes.len();
    state.notes.caret_epoch = Instant::now();

    let buffer = render_to_buffer(&mut app, 60, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    let first = text_position(&buffer, "alpha beta").expect("first notes row");
    let second = text_position(&buffer, "iota kappa").expect("second notes row");

    assert_eq!(first.1, label.1.saturating_add(1));
    assert_eq!(second.1, label.1.saturating_add(2));
    assert_eq!(first.0, second.0);
    assert!(lines[first.1 as usize].contains("> alpha beta"));
    assert!(!lines[second.1 as usize].contains("> iota kappa"));
}

#[test]
fn composer_edits_prompt_and_tabs_between_chips() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "fi");
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    let buffer = render_to_buffer(&mut app, 120, 20);
    for (chip, focused) in [(ComposerChip::Mode, true), (ComposerChip::Target, false)] {
        let hit = composer_control_hit(&app, chip);
        let cell = &buffer[(hit.x_start, hit.y)];
        assert_eq!(
            cell.modifier.contains(Modifier::UNDERLINED),
            focused,
            "{chip:?}"
        );
    }

    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.focus_pane, FocusPane::Main);
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.focus_pane, FocusPane::Composer);
}

#[test]
fn composer_prompt_accepts_modifier_bearing_printable_chars() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for key in [
        KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        KeyEvent::new(
            KeyCode::Char('{'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "@{");
    assert!(app.command_palette.is_none());
}

#[test]
fn composer_prompt_treats_bare_r_as_text_not_refresh() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    write_tui_config(
        &root,
        r#"{"icons":"ascii","theme":"light","footer":{"fields":["workspace_path"]}}"#,
    );

    for ch in "amor".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }

    assert_eq!(app.composer.prompt, "amor");
    assert_eq!(app.icon_mode, IconMode::Unicode);
    assert_ne!(app.palette, ThemePalette::light());
}

#[tokio::test(flavor = "current_thread")]
async fn composer_paste_inserts_multiline_and_waits_for_plain_enter() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    let should_quit = handle_terminal_event(
        &mut app,
        &app_tx,
        &log_tx,
        Event::Paste("first\r\nsecond".to_owned()),
    )
    .unwrap();

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, "first\nsecond");
    assert!(app.active_tasks.is_empty());
    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::File(_) | MainTabKind::GitDiff(_)))
    );
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("> first"));
    assert!(rendered.contains("second"));
    assert!(!rendered.contains("lines pasted"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.composer.prompt, "");
    for active in app.active_tasks.values() {
        active.cancellation_token.cancel();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn large_composer_paste_collapses_until_plain_enter_submits_full_prompt() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let prompt = "first\nsecond\nthird";

    let should_quit = handle_terminal_event(
        &mut app,
        &app_tx,
        &log_tx,
        Event::Paste("first\r\nsecond\r\nthird\n".to_owned()),
    )
    .unwrap();

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, format!("{prompt}\n"));
    assert_eq!(
        app.composer.collapsed_pastes,
        vec![CollapsedPasteBlock {
            start: 0,
            end: format!("{prompt}\n").len(),
            line_count: 3,
        }]
    );
    assert!(app.active_tasks.is_empty());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    assert_eq!(buffer[marker].fg, app.palette.accent);
    assert!(!buffer_to_text(&buffer).contains("second"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.input.as_ref().unwrap().user_prompt,
        format!("{prompt}\n")
    );
    assert_eq!(app.composer.prompt, "");
    active.cancellation_token.cancel();
}

#[test]
fn composer_paste_normalizes_cr_unicode_controls_and_cursor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "ab".to_owned();
    app.composer.cursor = "a".len();

    app.handle_paste("é\r\nsecond\rthird\t\u{7}ok").unwrap();

    assert_eq!(app.composer.prompt, "aé\nsecond\nthird\tokb");
    assert_eq!(app.composer.cursor, "aé\nsecond\nthird\tok".len());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn composer_model_and_effort_popover_paste_is_single_line_without_committing() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.popover = Some(ComposerPopover::Model {
        value: "base".to_owned(),
        open_effort_after_selection: false,
        selected_preset: None,
    });

    app.handle_paste("-model\r\nnext\u{7}").unwrap();

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Model { value, selected_preset: None, .. })
            if value == "base-model next"
    ));
    assert!(
        app.composer
            .active_target_config()
            .model
            .as_deref()
            .is_none()
    );

    app.composer.popover = Some(ComposerPopover::Effort {
        value: "very".to_owned(),
        selected_entry: None,
    });

    app.handle_paste("\rhigh").unwrap();

    assert!(matches!(
        &app.composer.popover,
        Some(ComposerPopover::Effort { value, selected_entry: None }) if value == "very high"
    ));
    assert!(
        app.composer
            .active_target_config()
            .effort
            .as_deref()
            .is_none()
    );
}

#[test]
fn composer_image_paste_adds_chips_enforces_cap_and_backspace_removes() {
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_test_clipboard_image(Some(tiny_clipboard_image()));

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.image_attachments.len(), 2);
    assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
    assert_eq!(app.composer.image_attachments[1].name, "image-2.png");
    let text = render_to_text(&mut app, 140, 24);
    assert!(text.contains("image-1.png"));
    assert!(text.contains("image-2.png"));
    assert!(text.contains("2x1"));

    let narrow = render_to_text(&mut app, 38, 24);
    let prompt = app.layout.composer_prompt.unwrap();
    assert!(
        narrow
            .lines()
            .nth(usize::from(prompt.y - 1))
            .unwrap()
            .contains("2 image-2.png")
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.image_attachments.len(), 1);

    let screen = render_to_text(&mut app, 100, 24);
    assert!(screen.contains("image-1.png") && !screen.contains("image-2.png"));
    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let before = app.layout.composer.unwrap();
    assert!(!render_to_text(&mut app, 100, 24).contains("image-1.png"));
    assert_eq!(app.layout.composer.unwrap().height + 1, before.height);

    for _ in 0..5 {
        app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 5);
    set_clipboard_text("fallback text").unwrap();
    app.error_message = None;
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.image_attachments.len(), 5);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment limit is 5")
    );
    take_test_clipboard_text();
    set_test_clipboard_image(None);
}

#[test]
fn composer_rejects_oversized_encoded_png_attachment() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    app.add_composer_png_attachment(composer_png_attachment(
        "too-large.png",
        1,
        1,
        20 * 1024 * 1024 + 1,
    ))
    .unwrap();

    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment PNG is over 20 MB")
    );
}

#[test]
fn composer_paste_shortcut_reports_unsupported_image_without_mutating_composer() {
    set_test_clipboard_image(None);
    set_test_clipboard_unsupported_image(Some("unsupported clipboard image".to_owned()));
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("draft".to_owned());
    app.composer
        .image_attachments
        .push(composer_png_attachment("existing.png", 1, 1, 4));

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "draft");
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "existing.png");
    assert_eq!(
        app.error_message.as_deref(),
        Some("unsupported clipboard image")
    );
    set_test_clipboard_unsupported_image(None);
}

#[test]
fn composer_right_click_focuses_and_pastes_at_caret_without_selection() {
    let (_temp, root) = temp_root();
    let (mut app, _, _) = test_app_with_channels(root);
    for mode in [ComposerMode::Workflow, ComposerMode::Interactive] {
        set_clipboard_text("new ").unwrap();
        app.composer.mode = mode;
        app.composer.set_prompt("a draft".to_owned());
        app.composer.cursor = 2;
        app.focus_pane = FocusPane::Main;
        app.composer.focus = ComposerFocus::Mode;
        render_to_buffer(&mut app, 100, 24);
        let prompt = rendered_composer_prompt_area(&app);
        let click = mouse(
            MouseEventKind::Down(MouseButton::Right),
            prompt.right() - 1,
            prompt.bottom() - 1,
        );
        app.handle_mouse_event(click);
        assert_eq!(app.focus_pane, FocusPane::Composer);
        assert_eq!(app.composer.focus, ComposerFocus::Prompt);
        assert_eq!(app.composer.prompt, "a new draft");
        assert_eq!(app.composer.cursor, 6);
        take_test_clipboard_text();
    }
    set_test_clipboard_image(None);
}

#[test]
fn composer_right_click_selected_prompt_copies_before_paste_and_preserves_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let text = "hello world\nsecond line";
    app.composer.set_prompt(text.to_owned());
    app.composer.cursor = 9;
    app.composer.selection = Some(ComposerTextSelection {
        anchor: 6,
        focus: 11,
        dragging: false,
    });
    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Mode;
    render_to_buffer(&mut app, 100, 24);
    let prompt = rendered_composer_prompt_area(&app);
    let click = mouse(
        MouseEventKind::Down(MouseButton::Right),
        prompt.right() - 1,
        prompt.bottom() - 1,
    );
    let selection = app.composer.selection;
    let status_before = app.status_message.clone();

    set_clipboard_text("outside").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    for event in [
        MouseEvent {
            modifiers: KeyModifiers::SHIFT,
            ..mouse(MouseEventKind::Down(MouseButton::Right), prompt.x, prompt.y)
        },
        MouseEvent {
            modifiers: KeyModifiers::CONTROL,
            ..mouse(MouseEventKind::Down(MouseButton::Right), prompt.x, prompt.y)
        },
        MouseEvent {
            modifiers: KeyModifiers::ALT,
            ..mouse(MouseEventKind::Down(MouseButton::Right), prompt.x, prompt.y)
        },
        mouse(MouseEventKind::Up(MouseButton::Right), prompt.x, prompt.y),
        mouse(MouseEventKind::Drag(MouseButton::Right), prompt.x, prompt.y),
    ] {
        app.handle_mouse_event(event);
    }
    assert_eq!(take_test_clipboard_text().as_deref(), Some("outside"));
    assert_eq!(app.composer.prompt, text);
    assert_eq!(app.composer.cursor, 9);
    assert_eq!(app.composer.selection, selection);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert!(app.composer.image_attachments.is_empty());
    assert!(app.error_message.is_none());

    set_clipboard_text("outside again").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_mouse_event(click);
    assert_eq!(take_test_clipboard_text().as_deref(), Some("world"));
    assert_eq!(app.composer.prompt, text);
    assert_eq!(app.composer.cursor, 9);
    assert_eq!(app.composer.selection, selection);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.error_message, None);
    assert_eq!(app.status_message, status_before);

    set_clipboard_text("outside failure").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    set_test_clipboard_error(Some("unavailable".to_owned()));
    app.handle_mouse_event(click);
    set_test_clipboard_error(None);
    set_test_clipboard_image(None);
    assert_eq!(
        app.error_message.as_deref(),
        Some("copy failed: unavailable")
    );
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("outside failure")
    );
    assert_eq!(app.composer.prompt, text);
    assert_eq!(app.composer.cursor, 9);
    assert_eq!(app.composer.selection, selection);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert!(app.composer.image_attachments.is_empty());
    let _ = (app_tx, log_tx);
}

#[test]
fn composer_right_click_without_selection_keeps_focus_and_selection_on_empty_or_failed_paste() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("draft".to_owned());
    app.composer.cursor = 2;
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    for error in [None, Some("unavailable")] {
        app.focus_pane = FocusPane::Main;
        app.composer.focus = ComposerFocus::Mode;
        render_to_buffer(&mut app, 100, 24);
        let prompt = rendered_composer_prompt_area(&app);
        set_test_clipboard_error(error.map(str::to_owned));
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Right),
            prompt.x,
            prompt.y,
        ));
        set_test_clipboard_error(None);
        assert_eq!(app.focus_pane, FocusPane::Composer);
        assert_eq!(app.composer.focus, ComposerFocus::Prompt);
        assert_eq!(app.composer.prompt, "draft");
        assert_eq!(app.composer.cursor, 2);
        assert_eq!(composer_selection_bounds(&app), None);
        assert_eq!(
            app.error_message,
            error.map(|e| format!("paste failed: {e}"))
        );
    }
    let _ = (app_tx, log_tx);
}

#[test]
fn composer_right_click_ignores_modifiers_other_buttons_and_non_prompt_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.focus_pane = FocusPane::Main;
    app.composer.mode = ComposerMode::Workflow;
    set_clipboard_text("ignored").unwrap();
    render_to_buffer(&mut app, 120, 28);
    let prompt = rendered_composer_prompt_area(&app);
    let press = MouseEventKind::Down(MouseButton::Right);
    for modifiers in [
        KeyModifiers::SHIFT,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
    ] {
        app.handle_mouse_event(MouseEvent {
            modifiers,
            ..mouse(press, prompt.x, prompt.y)
        });
    }
    for kind in [
        MouseEventKind::Up(MouseButton::Right),
        MouseEventKind::Drag(MouseButton::Right),
        MouseEventKind::Down(MouseButton::Middle),
    ] {
        app.handle_mouse_event(mouse(kind, prompt.x, prompt.y));
    }
    let header = app.layout.composer_control_hits.first().unwrap();
    app.handle_mouse_event(mouse(press, header.x_start, header.y));
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    app.handle_mouse_event(mouse(press, preview.x, preview.y));
    app.handle_mouse_event(mouse(press, prompt.x, prompt.bottom()));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.composer.prompt.is_empty());
    assert!(app.composer.popover.is_none());
    take_test_clipboard_text();
}

#[test]
fn composer_paste_shortcut_inserts_text_when_clipboard_has_no_image() {
    set_test_clipboard_image(None);
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_clipboard_text("pasted\ntext").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "pasted\ntext");
    take_test_clipboard_text();
}

#[test]
fn composer_mixed_attachment_row_keeps_newest_image_and_text_summary_across_widths() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.add_composer_png_attachment(composer_png_attachment("first.png", 2, 1, 8))
        .unwrap();
    app.add_composer_png_attachment(composer_png_attachment("second.png", 2, 1, 8))
        .unwrap();
    app.composer
        .text_files
        .push(super::super::opencode::Snapshot::sample());
    app.composer
        .text_files
        .push(super::super::opencode::Snapshot::sample());

    let wide = render_to_text(&mut app, 160, 26);
    assert!(wide.contains("image-1.png"), "{wide}");
    assert!(wide.contains("image-2.png"), "{wide}");
    assert!(wide.contains("sample.md"), "{wide}");

    let compact = render_to_text(&mut app, 52, 26);
    let prompt = app.layout.composer_prompt.unwrap();
    let compact_row = compact.lines().nth(usize::from(prompt.y - 1)).unwrap();
    assert!(
        compact_row.contains("image-2.png · 2 text files"),
        "{compact}"
    );
    assert!(!compact_row.contains("image-1.png"), "{compact}");

    let narrow = render_to_text(&mut app, 24, 26);
    let prompt = app.layout.composer_prompt.unwrap();
    let narrow_row = narrow.lines().nth(usize::from(prompt.y - 1)).unwrap();
    assert!(narrow_row.contains("2 image-2.png"), "{narrow}");
    assert!(!narrow_row.contains("text files"), "{narrow}");
    assert!(!narrow_row.contains("image-1.png"), "{narrow}");
}

#[test]
fn composer_paste_shortcut_collapses_large_clipboard_text() {
    set_test_clipboard_image(None);
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_clipboard_text("pasted\ntext\nthird").unwrap();

    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();

    assert_eq!(app.composer.prompt, "pasted\ntext\nthird");
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("[3 lines pasted]"));
    assert!(!rendered.contains("third"));
    take_test_clipboard_text();
}

#[test]
fn composer_image_only_workflow_submit_retains_attachment_in_task_metadata() {
    set_test_clipboard_image(None);
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    set_test_clipboard_image(None);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert!(app.composer.image_attachments.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    let input = metadata.input.as_ref().unwrap();
    let expected_prompt = PromptCatalog::load_from_owner(&root)
        .unwrap()
        .render("tui.image_only_fallback", None, &PromptValues::new())
        .unwrap();
    assert_eq!(input.user_prompt, expected_prompt);
    assert_eq!(input.image_attachments.len(), 1);
    let attachment = &input.image_attachments[0];
    assert_eq!(attachment.name, "image-1.png");
    assert_eq!(attachment.mime_type, "image/png");
    assert_eq!(attachment.width, 2);
    assert_eq!(attachment.height, 1);
    let path = attachment.path.as_str();
    assert!(path.starts_with("attachments/image-01-sha256-"));
    assert!(
        active
            .task_dir
            .as_ref()
            .unwrap()
            .join(attachment.path.as_str())
            .is_file()
    );
    assert_same_path(&metadata.target, &root);
}

#[test]
fn composer_prompt_render_cache_reuses_and_invalidates_on_prompt_and_width() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "/for".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    render_to_buffer(&mut app, 100, 20);
    let first_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    render_to_buffer(&mut app, 100, 20);
    assert_eq!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .generation(),
        first_generation
    );

    app.composer.prompt.push_str("-each");
    app.composer.cursor = app.composer.prompt.len();
    render_to_buffer(&mut app, 100, 20);
    let prompt_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(prompt_generation > first_generation);
    assert_eq!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .prompt(),
        "/for-each"
    );

    render_to_buffer(&mut app, 120, 20);
    let width_generation = app
        .composer
        .prompt_render_cache
        .as_ref()
        .unwrap()
        .generation();
    assert!(width_generation > prompt_generation);
    assert!(
        app.composer
            .prompt_render_cache
            .as_ref()
            .unwrap()
            .key()
            .prompt_width()
            > 0
    );
}

#[test]
fn composer_for_each_prompt_highlighting_is_tolerant_for_incomplete_input() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "/for-each --items [a,b".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 100, 20);
    let command = composer_prompt_text_position(&buffer, &app, "/for-each");
    let items = composer_prompt_text_position(&buffer, &app, "--items");
    let list = composer_prompt_text_position(&buffer, &app, "[a,b");
    let item = composer_prompt_text_position(&buffer, &app, "a,b");

    assert_eq!(buffer[command].fg, app.palette.accent);
    assert_eq!(buffer[items].fg, app.palette.warning);
    assert_eq!(buffer[list].fg, app.palette.skipped);
    assert_eq!(buffer[item].fg, app.palette.success);
    assert_ne!(buffer[items].fg, app.palette.error);
}

#[test]
fn composer_interactive_selector_sets_harness_preset_and_keeps_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.composer.prompt = "/agy-plan inspect routing".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.mode, ComposerMode::Interactive);
    assert_eq!(
        app.composer.interactive_harness,
        InteractiveHarness::Antigravity
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert_eq!(app.composer.prompt, "inspect routing");
}

#[test]
fn composer_empty_workflow_prompt_sets_error() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.error_message.as_deref(), Some("task is required"));
    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
}

#[test]
fn composer_cursor_edits_prompt_at_character_boundaries() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    for ch in "abcd".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    for key in [
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('^'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "^ab\ncd!");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());

    app.composer.set_prompt("aéb".to_owned());
    for key in [
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
    ] {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    }

    assert_eq!(app.composer.prompt, "aXéb");
}

#[test]
fn composer_collapsed_paste_blocks_are_atomic_for_cursor_click_and_backspace() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("ab".to_owned());
    app.composer.cursor = 1;

    app.handle_paste(pasted).unwrap();
    assert_eq!(app.composer.prompt, format!("a{pasted}b"));
    assert_eq!(
        app.composer.collapsed_pastes,
        vec![CollapsedPasteBlock {
            start: 1,
            end: 1 + pasted.len(),
            line_count: 3,
        }]
    );

    app.composer.cursor = 1;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("aX{pasted}b"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 2);

    app.composer.cursor = app.composer.collapsed_pastes[0].end;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("aX{pasted}Yb"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 2);
    assert_eq!(app.composer.collapsed_pastes[0].end, 2 + pasted.len());

    let block_start = app.composer.collapsed_pastes[0].start;
    let block_end = app.composer.collapsed_pastes[0].end;
    app.composer.cursor = block_start - 1;
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_start);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_end);

    app.composer.cursor = block_end + 'Y'.len_utf8();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, block_end);
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].start);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].end);

    app.composer.cursor = app.composer.collapsed_pastes[0].start;
    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("a{pasted}Yb"));
    assert_eq!(app.composer.collapsed_pastes[0].start, 1);
    assert_eq!(app.composer.collapsed_pastes[0].end, 1 + pasted.len());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            marker.0.saturating_add(2),
            marker.1,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.cursor, app.composer.collapsed_pastes[0].end);

    app.composer.cursor = app.composer.collapsed_pastes[0].start + 2;
    app.handle_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "aYb");
    assert!(app.composer.collapsed_pastes.is_empty());
}

#[test]
fn composer_double_click_selects_core_word_and_typing_replaces_selection() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer
        .set_prompt("run alpha-beta, then gamma".to_owned());

    let buffer = render_to_buffer(&mut app, 100, 20);
    let word = text_position(&buffer, "alpha-beta").expect("word position");
    let click = mouse(
        MouseEventKind::Down(MouseButton::Left),
        word.0.saturating_add(2),
        word.1,
    );
    app.handle_mouse_event_with_channels(click, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click, &app_tx, &log_tx)
        .unwrap();

    let start = app.composer.prompt.find("alpha-beta").unwrap();
    let end = start + "alpha-beta".len();
    assert_eq!(composer_selection_bounds(&app), Some((start, end)));

    let buffer = render_to_buffer(&mut app, 100, 20);
    let selected = (word.0.saturating_add(2), word.1);
    assert_eq!(buffer[selected].fg, app.palette.selection_fg);
    assert_eq!(buffer[selected].bg, app.palette.selection_bg);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "run X, then gamma");
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, "run X".len());
}

#[test]
fn composer_ctrl_a_c_delete_and_ctrl_x_selection_behavior() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("copy me".to_owned());
    let _ = take_test_clipboard_text();

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert_eq!(composer_selection_bounds(&app), Some((0, "copy me".len())));

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("copy me"));

    app.handle_key(ctrl_key('x'), &app_tx, &log_tx).unwrap();
    assert_eq!(app.composer.prompt, "copy me");
    assert_eq!(composer_selection_bounds(&app), Some((0, "copy me".len())));

    app.handle_key(
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.selection.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "");
}

#[test]
fn composer_collapsed_paste_marker_selects_copies_and_replaces_underlying_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("pre  post".to_owned());
    app.composer.cursor = "pre ".len();
    app.handle_paste(pasted).unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let marker = text_position(&buffer, "[3 lines pasted]").expect("collapsed paste marker");
    let click_marker = mouse(
        MouseEventKind::Down(MouseButton::Left),
        marker.0.saturating_add(3),
        marker.1,
    );
    app.handle_mouse_event_with_channels(click_marker, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_marker, &app_tx, &log_tx)
        .unwrap();

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(pasted));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "pre X post");
    assert!(app.composer.collapsed_pastes.is_empty());
}

#[test]
fn composer_selection_adjacent_to_collapsed_paste_does_not_expand_to_marker() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("left  right".to_owned());
    app.composer.cursor = "left ".len();
    app.handle_paste(pasted).unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let left = text_position(&buffer, "left").expect("left word");
    let click_left = mouse(MouseEventKind::Down(MouseButton::Left), left.0, left.1);
    app.handle_mouse_event_with_channels(click_left, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_left, &app_tx, &log_tx)
        .unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("left"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('L'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("L {pasted} right"));
    assert_eq!(app.composer.collapsed_pastes.len(), 1);

    let buffer = render_to_buffer(&mut app, 100, 20);
    let right = text_position(&buffer, "right").expect("right word");
    let click_right = mouse(MouseEventKind::Down(MouseButton::Left), right.0, right.1);
    app.handle_mouse_event_with_channels(click_right, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_right, &app_tx, &log_tx)
        .unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("right"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, format!("L {pasted} R"));
}

#[test]
fn composer_double_click_first_text_after_collapsed_paste_selects_text_not_marker() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("".to_owned());
    app.handle_paste(pasted).unwrap();
    app.handle_paste("after").unwrap();

    let buffer = render_to_buffer(&mut app, 100, 20);
    let after = text_position(&buffer, "after").expect("text after marker");
    let click_after = mouse(MouseEventKind::Down(MouseButton::Left), after.0, after.1);
    app.handle_mouse_event_with_channels(click_after, &app_tx, &log_tx)
        .unwrap();
    app.handle_mouse_event_with_channels(click_after, &app_tx, &log_tx)
        .unwrap();

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("after"));
}

#[test]
fn composer_drag_selects_wrapped_rows_and_autoscrolls_one_row_per_event() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer
        .set_prompt("aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll mmm nnn ooo ppp".to_owned());
    app.composer.cursor = 0;

    let buffer = render_to_buffer(&mut app, 26, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let start = text_position(&buffer, "aaa").expect("first visible word");
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), start.0, start.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            start.0,
            prompt_area.y.saturating_add(prompt_area.height),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let first_focus = app.composer.selection.as_ref().unwrap().focus;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            start.0,
            prompt_area.y.saturating_add(prompt_area.height),
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let second_focus = app.composer.selection.as_ref().unwrap().focus;

    assert!(first_focus > 0);
    assert!(second_focus > first_focus);
    assert!(composer_selection_bounds(&app).is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.composer.prompt.starts_with('X'));
    assert!(app.composer.selection.is_none());
}

#[test]
fn composer_keyboard_shift_horizontal_selection_shrinks_crosses_and_reaches_boundaries() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.set_prompt("abcdef".to_owned());
    app.composer.cursor = 3;

    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((3, 4)));
    assert_eq!(app.composer.selection.unwrap().anchor, 3);
    assert_eq!(app.composer.selection.unwrap().focus, 4);
    assert!(!app.composer.selection.unwrap().dragging);
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((3, 5)));
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((3, 4)));
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), None);
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, 3);

    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((2, 3)));
    assert_eq!(app.composer.selection.unwrap().anchor, 3);
    assert_eq!(app.composer.selection.unwrap().focus, 2);
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((1, 3)));
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((0, 3)));
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((0, 3)));
    assert_eq!(app.composer.cursor, 0);

    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((1, 3)));
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((2, 3)));
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 3);
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((3, 4)));

    send(&mut app, shift_key(KeyCode::End));
    assert_eq!(composer_selection_bounds(&app), Some((3, 6)));
    assert_eq!(app.composer.cursor, 6);
    send(&mut app, shift_key(KeyCode::Home));
    assert_eq!(composer_selection_bounds(&app), Some((0, 3)));
    assert_eq!(app.composer.cursor, 0);
    send(&mut app, shift_key(KeyCode::End));
    assert_eq!(composer_selection_bounds(&app), Some((3, 6)));

    app.handle_key(
        KeyEvent::new_with_kind(KeyCode::Left, KeyModifiers::SHIFT, KeyEventKind::Release),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new_with_kind(KeyCode::Right, KeyModifiers::SHIFT, KeyEventKind::Repeat),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(composer_selection_bounds(&app), Some((3, 6)));
    assert_eq!(app.composer.cursor, 6);

    send(&mut app, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 6);
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), Some((5, 6)));
    send(&mut app, KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 5);

    app.composer.cursor = 6;
    app.composer.clear_selection();
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 6);
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Left));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 0);
}

#[test]
fn composer_keyboard_selection_uses_graphemes_and_collapsed_paste_units() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    let prompt = "aé👩‍💻e\u{301}界";
    let boundaries = unicode_segmentation::UnicodeSegmentation::grapheme_indices(prompt, true)
        .map(|(index, _)| index)
        .chain(std::iter::once(prompt.len()))
        .collect::<Vec<_>>();
    assert_eq!(boundaries.len(), 6);
    app.composer.set_prompt(prompt.to_owned());
    app.composer.cursor = 0;
    for boundary in boundaries.iter().copied().skip(1) {
        send(&mut app, shift_key(KeyCode::Right));
        assert_eq!(
            composer_selection_bounds(&app),
            Some((0, boundary)),
            "{boundary}"
        );
        let (start, end) = composer_selection_bounds(&app).unwrap();
        assert_eq!(&app.composer.prompt[start..end], &prompt[..boundary]);
    }
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(prompt));

    app.composer.clear_selection();
    app.composer.cursor = prompt.len();
    for boundary in boundaries.iter().copied().rev().skip(1) {
        send(&mut app, KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.composer.cursor, boundary);
    }
    for boundary in boundaries.iter().copied().skip(1) {
        send(&mut app, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.composer.cursor, boundary);
    }

    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("x  y".to_owned());
    app.composer.cursor = 2;
    app.handle_paste(pasted).unwrap();
    let block_end = 2 + pasted.len();
    assert_eq!(app.composer.prompt, format!("x {pasted} y"));
    app.composer.clear_selection();
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((0, 1)));
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((0, 2)));
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((0, block_end)));
    assert_eq!(&app.composer.prompt[..block_end], format!("x {pasted}"));
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(format!("x {pasted}").as_str())
    );

    app.composer.set_prompt("x  y".to_owned());
    app.composer.cursor = 2;
    app.handle_paste(pasted).unwrap();
    app.composer.clear_selection();
    app.composer.cursor = 2;
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((2, block_end)));
    send(
        &mut app,
        KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE),
    );
    assert_eq!(app.composer.prompt, "x Z y");
    assert!(app.composer.collapsed_pastes.is_empty());
    assert_eq!(app.composer.cursor, 3);
    assert!(app.composer.selection.is_none());
}

#[test]
fn composer_keyboard_vertical_selection_tracks_newlines_empty_lines_and_preferred_column() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.mode = ComposerMode::Interactive;
    let prompt = "0123456789\nab\n0123456789";
    app.composer.set_prompt(prompt.to_owned());
    render_to_text(&mut app, 100, 20);
    let area = rendered_composer_prompt_area(&app);
    assert!(
        usize::from(area.width).saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH) >= 10,
        "{area:?}"
    );
    app.composer.cursor = 7;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((7, 13)));
    assert_eq!(app.composer.cursor, 13);
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((7, 21)));
    assert_eq!(app.composer.cursor, 21);
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((7, 13)));
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 7);

    let prompt = "abcdef\n\nabcdef";
    app.composer.set_prompt(prompt.to_owned());
    render_to_text(&mut app, 100, 20);
    app.composer.cursor = 4;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((4, 7)));
    assert_eq!(&app.composer.prompt[4..7], "ef\n");
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((4, 12)));
    assert_eq!(&app.composer.prompt[4..12], "ef\n\nabcd");

    let prompt = "ab\ncd";
    app.composer.set_prompt(prompt.to_owned());
    render_to_text(&mut app, 100, 20);
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, 3)));
    assert_eq!(&app.composer.prompt[0..3], "ab\n");
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, 5)));
    assert_eq!(app.composer.cursor, 5);
    app.composer.cursor = 4;
    app.composer.clear_selection();
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((1, 4)));
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((0, 4)));
    assert_eq!(app.composer.cursor, 0);

    let prompt = "abcdef";
    app.composer.set_prompt(prompt.to_owned());
    render_to_text(&mut app, 100, 20);
    app.composer.cursor = 3;
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((0, 3)));
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((3, 6)));
    send(&mut app, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 3);
    app.composer.clear_selection();
    send(&mut app, shift_key(KeyCode::End));
    assert_eq!(composer_selection_bounds(&app), Some((3, 6)));
    send(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 6);
}

#[test]
fn composer_keyboard_vertical_selection_stops_before_collapsed_paste_at_row_start() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.mode = ComposerMode::Interactive;
    app.layout.composer_prompt = Some(Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 24, 4));
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("top\n\nbottom".to_owned());
    app.composer.cursor = "top\n".len();
    app.handle_paste(pasted).unwrap();
    assert_eq!(app.composer.prompt, format!("top\n{pasted}\nbottom"));
    let block = app.composer.collapsed_pastes[0].clone();
    assert_eq!(block.start, "top\n".len());
    assert_eq!(block.end, block.start + pasted.len());

    app.composer.cursor = 0;
    app.composer.clear_selection();
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, block.start)));
    assert_eq!(app.composer.cursor, block.start);
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("top\n"));

    app.composer.clear_selection();
    app.composer.cursor = block.end + 1;
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(
        composer_selection_bounds(&app),
        Some((block.start, block.end + 1))
    );
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((0, block.end + 1)));
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(
        composer_selection_bounds(&app),
        Some((block.start, block.end + 1))
    );
    assert_eq!(app.composer.cursor, block.start);
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    let expected = format!("{pasted}\n");
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(expected.as_str())
    );
    send(
        &mut app,
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
    );
    assert_eq!(app.composer.prompt, "top\nXbottom");
}

#[test]
fn composer_keyboard_vertical_selection_resets_preferred_column_on_resize() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.mode = ComposerMode::Interactive;
    let prompt = "0123456789\nxy\n0123456789";
    app.composer.set_prompt(prompt.to_owned());
    render_to_text(&mut app, 100, 24);
    app.composer.cursor = 7;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((7, 13)));
    render_to_text(&mut app, 120, 24);
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((7, 16)));
}

#[test]
fn composer_keyboard_vertical_selection_scrolls_active_endpoint_into_view() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.mode = ComposerMode::Interactive;
    app.terminal_focused = true;
    let prompt = (0..12)
        .map(|index| format!("row-{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.composer.set_prompt(prompt);
    app.composer.cursor = 0;
    render_to_text(&mut app, 100, 16);
    for _ in 0..9 {
        send(&mut app, shift_key(KeyCode::Down));
    }
    assert_eq!(
        app.composer.cursor,
        "row-0\nrow-1\nrow-2\nrow-3\nrow-4\nrow-5\nrow-6\nrow-7\nrow-8\n".len()
    );
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, visible, position) = render_to_backend_state(&mut app, 100, 16);
    let area = rendered_composer_prompt_area(&app);
    let text = buffer_to_text(&buffer);
    assert!(visible);
    assert!(position.1 >= area.y && position.1 < area.y.saturating_add(area.height));
    assert!(position.0 >= area.x && position.0 < area.x.saturating_add(area.width));
    assert!(text.contains("row-8"), "{text}");
    assert!(text.contains("row-9"), "{text}");
}

#[test]
fn composer_keyboard_selection_dismisses_suggestions_and_delayed_refreshes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.prompt_history = vec!["old".to_owned(), "new".to_owned()];
    app.composer.set_prompt("/pla".to_owned());
    app.refresh_slash_completion(false);
    assert!(app.composer.slash_completion.is_some());
    send(&mut app, shift_key(KeyCode::Left));
    assert!(app.composer.slash_completion.is_none());
    assert_eq!(composer_selection_bounds(&app), Some((3, 4)));
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((0, 4)));
    assert_eq!(app.composer.prompt, "/pla");
    assert!(app.composer.history_index.is_none());

    send(&mut app, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 0);
    assert_eq!(app.composer.prompt, "/pla");
    assert!(app.composer.history_index.is_none());

    app.composer.set_prompt("draft".to_owned());
    app.composer.prompt_history = vec!["old".to_owned(), "new".to_owned()];
    send(&mut app, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.composer.prompt, "new");

    app.composer.set_prompt("draft".to_owned());
    app.composer.prompt_history = vec!["old".to_owned(), "new".to_owned()];
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::End));
    assert_eq!(composer_selection_bounds(&app), Some((0, 5)));
    send(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.prompt, "draft");
    assert!(app.composer.history_index.is_none());

    app.composer.set_prompt("/".to_owned());
    app.refresh_slash_completion(false);
    assert!(app.composer.slash_completion.is_some());
    send(&mut app, shift_key(KeyCode::Left));
    assert!(app.composer.slash_completion.is_none());
    assert_eq!(composer_selection_bounds(&app), Some((0, 1)));

    seed_file_mention_candidates(&mut app, &["choice-a.txt"]);
    app.composer.set_prompt("@choice".to_owned());
    app.refresh_file_completion(false);
    assert!(app.composer.file_completion.is_some());
    send(&mut app, shift_key(KeyCode::Left));
    assert!(app.composer.file_completion.is_none());
    assert_eq!(composer_selection_bounds(&app), Some((6, 7)));

    let refresh_id = 77;
    app.file_mention_candidate_refresh_pending = Some(refresh_id);
    app.handle_file_mention_candidates_loaded(
        refresh_id,
        vec![FileMentionCandidate {
            path: "choice-a.txt".to_owned(),
            changed: false,
        }],
    );
    assert!(app.composer.file_completion.is_none());
    assert_eq!(composer_selection_bounds(&app), Some((6, 7)));
    assert_eq!(app.file_mention_candidates.len(), 1);
    assert_eq!(app.composer.prompt, "@choice");

    send(&mut app, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    assert_eq!(composer_selection_bounds(&app), None);
    assert_eq!(app.composer.cursor, 7);
    app.refresh_file_completion(true);
    assert!(app.composer.file_completion.is_some());
}

#[test]
fn composer_keyboard_selection_newline_highlight_copy_edit_paste_and_delete() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    app.composer.mode = ComposerMode::Interactive;
    app.composer.set_prompt("ab\ncd".to_owned());
    render_to_text(&mut app, 100, 24);
    app.composer.cursor = 2;
    app.composer.clear_selection();
    send(&mut app, shift_key(KeyCode::Right));
    assert_eq!(composer_selection_bounds(&app), Some((2, 3)));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x.saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    let selection = app.palette.selection_style();
    let newline_cell = &buffer[(x.saturating_add(2), area.y)];
    assert_eq!(newline_cell.symbol(), " ");
    assert_eq!(Some(newline_cell.fg), selection.fg);
    assert_eq!(Some(newline_cell.bg), selection.bg);
    assert!(newline_cell.modifier.contains(Modifier::BOLD));
    let d_cell = &buffer[(x.saturating_add(1), area.y.saturating_add(1))];
    assert_eq!(d_cell.symbol(), "d");
    assert_ne!(Some(d_cell.bg), selection.bg);
    let c_cell = &buffer[(x, area.y.saturating_add(1))];
    assert_eq!(c_cell.symbol(), "c");
    assert_ne!(Some(c_cell.bg), selection.bg);

    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("\n"));
    send(
        &mut app,
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
    );
    assert_eq!(app.composer.prompt, "abXcd");
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, 3);

    app.composer.set_prompt("one\ntwo".to_owned());
    render_to_text(&mut app, 100, 24);
    send(&mut app, ctrl_key('a'));
    send(&mut app, KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, 0);

    app.composer.set_prompt("abc".to_owned());
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Right));
    send(
        &mut app,
        KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE),
    );
    assert_eq!(app.composer.prompt, "Zbc");
    assert_eq!(app.composer.cursor, 1);

    app.composer.set_prompt("hello world".to_owned());
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::End));
    app.handle_paste("hi").unwrap();
    assert_eq!(app.composer.prompt, "hi");
    assert!(app.composer.selection.is_none());
    assert_eq!(app.composer.cursor, 2);

    app.composer.set_prompt("keep".to_owned());
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Right));
    send(
        &mut app,
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    );
    assert_eq!(app.composer.prompt, "eep");
    assert!(app.composer.selection.is_none());

    app.composer.set_prompt("a\n\nb".to_owned());
    render_to_text(&mut app, 100, 24);
    send(&mut app, ctrl_key('a'));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x.saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    for (dx, dy) in [(1, 0), (0, 1)] {
        let cell = &buffer[(x.saturating_add(dx), area.y.saturating_add(dy))];
        assert_eq!(cell.symbol(), " ", "({dx}, {dy})");
        assert_eq!(Some(cell.bg), selection.bg, "({dx}, {dy})");
    }
    assert_eq!(buffer[(x, area.y)].symbol(), "a");
    assert_eq!(buffer[(x, area.y.saturating_add(2))].symbol(), "b");
}

#[test]
fn composer_keyboard_selection_works_in_workflow_chat_and_ask_composers_without_io() {
    let (_temp, root) = temp_root();
    let (mut workflow, tx, logs) = test_app_with_channels(root.clone());
    workflow.composer.mode = ComposerMode::Workflow;
    workflow
        .composer
        .set_prompt("first line\nsecond line with 界".to_owned());
    workflow.composer.cursor = 0;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        workflow
            .handle_key(shift_key(KeyCode::Down), &tx, &logs)
            .unwrap();
        assert_eq!(
            composer_selection_bounds(&workflow),
            Some((0, "first line\n".len()))
        );
        let cold = render_to_text(&mut workflow, 100, 24);
        let warm = render_to_text(&mut workflow, 100, 24);
        assert!(cold.contains("first line"), "{cold}");
        assert!(warm.contains("second line with 界"), "{warm}");
        assert_eq!(
            composer_selection_bounds(&workflow),
            Some((0, "first line\n".len()))
        );
    }

    let (_temp, root) = temp_root();
    let (mut chat, tx, logs) = test_app_with_channels(root);
    chat.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    chat.composer.set_prompt("chat draft\nwith 界".to_owned());
    chat.composer.cursor = 0;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        chat.handle_key(shift_key(KeyCode::End), &tx, &logs)
            .unwrap();
        let prompt_len = chat.composer.prompt.len();
        assert_eq!(composer_selection_bounds(&chat), Some((0, prompt_len)));
        let cold = render_to_text(&mut chat, 120, 30);
        let warm = render_to_text(&mut chat, 120, 30);
        assert!(cold.contains("chat draft"), "{cold}");
        assert!(warm.contains("chat draft"), "{warm}");
        assert_eq!(composer_selection_bounds(&chat), Some((0, prompt_len)));
    }

    let (_temp, root) = temp_root();
    let (mut ask, tx, logs) = test_app_with_channels(root);
    clear_startup_tab(&mut ask);
    let mut tab = codex_session_stub("Ask");
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    tab.ask = Some(super::super::ask_chat::AskKey {
        task: tab.session_id,
        sequence: 1,
    });
    ask.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    ask.focus_pane = FocusPane::Composer;
    ask.composer.focus = ComposerFocus::Prompt;
    ask.composer.set_prompt("ask draft\nwith 界".to_owned());
    ask.composer.cursor = 0;
    assert!(ask.focused_ask().is_some());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        ask.handle_key(shift_key(KeyCode::Right), &tx, &logs)
            .unwrap();
        ask.handle_key(shift_key(KeyCode::Down), &tx, &logs)
            .unwrap();
        assert_eq!(composer_selection_bounds(&ask), Some((0, 11)));
        let cold = render_to_text(&mut ask, 120, 30);
        let warm = render_to_text(&mut ask, 120, 30);
        assert!(cold.contains("ask draft"), "{cold}");
        assert!(warm.contains("ask draft"), "{warm}");
        assert_eq!(composer_selection_bounds(&ask), Some((0, 11)));
        assert!(ask.focused_ask().is_some());
    }
}

#[test]
fn composer_history_persists_dedupes_and_keeps_latest_100() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    for index in 0..102 {
        app.composer.set_prompt(format!("item {index}"));
        app.record_composer_prompt_history();
    }
    app.composer.set_prompt("item 50".to_owned());
    app.record_composer_prompt_history();

    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history.len(), 100);
    assert_eq!(
        state.prompt_history.last().map(String::as_str),
        Some("item 50")
    );
    assert_eq!(
        state
            .prompt_history
            .iter()
            .filter(|entry| entry.as_str() == "item 50")
            .count(),
        1
    );

    let app = test_app(root);
    assert_eq!(app.composer.prompt_history, state.prompt_history);
}

#[test]
fn composer_history_records_failed_non_empty_enter_but_ignores_whitespace() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    for ch in "/nope".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt_history, vec!["/nope".to_owned()]);
    assert!(app.error_message.is_some());

    app.composer.set_prompt("   ".to_owned());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let (state, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(state.prompt_history, vec!["/nope".to_owned()]);
}

#[test]
fn composer_history_records_full_collapsed_paste_and_recalls_visible_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let prompt = "one\ntwo\nthree";

    app.handle_paste(prompt).unwrap();
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    app.record_composer_prompt_history();
    app.composer.clear_prompt();

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, prompt);
    assert!(app.composer.collapsed_pastes.is_empty());
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("> one"));
    assert!(rendered.contains("two"));
    assert!(rendered.contains("three"));
    assert!(!rendered.contains("lines pasted"));
}

#[test]
fn composer_viewport_follows_cursor_instead_of_always_following_end() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("one\ntwo\nthree\nfour".to_owned());
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
    assert!(!lines[prompt_area.y.saturating_add(3) as usize].contains("four|"));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add(4),
            prompt_area.y.saturating_add(3)
        )
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 20);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();

    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(!lines[prompt_area.y as usize].contains("> |one"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("two"));
    assert!(lines[prompt_area.y.saturating_add(2) as usize].contains("three"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16),
            prompt_area.y
        )
    );
}

#[test]
fn composer_cursor_uses_backend_cursor_without_shifting_prompt_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("abcd".to_owned());
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let (visible_buffer, cursor_visible, cursor_position) =
        render_to_backend_state(&mut app, 100, 20);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let visible_text = buffer_to_text(&visible_buffer);
    let visible_lines = visible_text.lines().collect::<Vec<_>>();
    let prompt_line = visible_lines[prompt_area.y.saturating_add(1) as usize];

    assert!(prompt_line.contains("> abcd"));
    assert!(!prompt_line.contains('|'));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            composer
                .x
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add(2),
            prompt_area.y.saturating_add(1)
        )
    );

    app.composer.caret_epoch = Instant::now() - Duration::from_millis(500);
    let (hidden_buffer, hidden_cursor_visible, _) = render_to_backend_state(&mut app, 100, 20);
    assert_eq!(buffer_to_text(&hidden_buffer), visible_text);
    assert!(!hidden_cursor_visible);
}

#[test]
fn composer_mouse_click_places_cursor_on_visible_prompt_row() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("abcdef".to_owned());
    render_to_text(&mut app, 100, 20);
    let prompt_area = rendered_composer_prompt_area(&app);
    let prompt_x = prompt_area
        .x
        .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    let prompt_y = prompt_area.y.saturating_add(1);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            prompt_x.saturating_add(2),
            prompt_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "abXcdef");

    render_to_text(&mut app, 100, 20);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            prompt_x.saturating_add(40),
            prompt_y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "abXcdef!");
}

#[test]
fn composer_four_visible_prompt_rows_expand_instead_of_scrolling() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.focus_pane = FocusPane::Main;
    app.composer.prompt = "one\ntwo\nthree\nfour".to_owned();

    let text = render_to_text(&mut app, 100, 20);
    let composer = app.layout.composer.unwrap();
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT + 1);
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(1) as usize].contains("two"));
    assert!(lines[prompt_area.y.saturating_add(2) as usize].contains("three"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
}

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
fn composer_wrap_clicks_and_drag_select_across_a_full_row() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let width = usize::from(area.right() - x);
    let prompt = "a".repeat(width);
    app.composer.set_prompt(prompt.clone());
    render_to_text(&mut app, 100, 24);
    app.handle_composer_mouse_down(x, area.y + 1);
    assert_eq!(app.composer.cursor, width);
    assert!(app.handle_composer_mouse_drag(area.right() - 2, area.y));
    assert_eq!(composer_selection_bounds(&app), Some((width - 2, width)));
    app.finish_composer_selection_drag();

    let prompt = format!("{prompt} bc");
    app.composer.set_prompt(prompt.clone());
    render_to_text(&mut app, 100, 24);
    app.handle_composer_mouse_down(area.right() - 1, area.y);
    assert!(app.handle_composer_mouse_drag(x + 1, area.y + 1));
    let (start, end) = composer_selection_bounds(&app).unwrap();
    assert_eq!(&app.composer.prompt[start..end], "a b");
    let buffer = render_to_buffer(&mut app, 100, 24);
    for cell in [(area.right() - 1, area.y), (x, area.y + 1)] {
        assert_eq!(Some(buffer[cell].bg), app.palette.selection_style().bg);
    }
    assert_eq!(app.composer.prompt, prompt);
}

#[test]
fn composer_wrap_drag_above_viewport_advances_past_wide_row_endings() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    app.layout.composer_prompt = Some(area);
    let row = "abc界";
    let prompt = row.repeat(6);
    app.composer.set_prompt(prompt.clone());
    app.handle_composer_mouse_down(area.right() - 5, area.y);
    let anchor = 4 * row.len();
    assert_eq!(app.composer.cursor, anchor);

    for target in (0..4).rev() {
        assert!(app.handle_composer_mouse_drag(area.right() - 1, area.y - 1));
        let focus = target * row.len() + "abc".len();
        assert_eq!(composer_selection_bounds(&app), Some((focus, anchor)));
        let view = dialog_text_viewport_at(&prompt, 5, app.composer.cursor);
        assert_eq!((view.cursor_row, view.cursor_col), (0, 3));
        assert_eq!(view.row_ranges[0].unwrap().0, target * row.len());
    }
    assert_eq!(app.composer.prompt, prompt);
}

#[test]
fn composer_wrap_uses_collapsed_paste_width_and_keeps_raw_cursor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    render_to_text(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let marker = "[3 lines pasted]";
    let prefix = "a".repeat(usize::from(area.right() - x) - marker.len());
    app.composer.set_prompt(prefix.clone());
    app.handle_composer_paste_text("one\ntwo\nthree");
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, visible, position) = render_to_backend_state(&mut app, 100, 24);
    let marker_x = x + prefix.len() as u16;
    assert_eq!(
        buffer_row_text(&buffer, area.y, marker_x, marker.len() as u16),
        marker
    );
    assert!(visible);
    assert_eq!(position, (x, area.y + 1));
    app.handle_composer_mouse_down(x, area.y + 1);
    assert_eq!(app.composer.prompt, format!("{prefix}one\ntwo\nthree"));
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
}

#[test]
fn composer_wrap_resizes_and_scrolls_at_the_height_limit() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    render_to_text(&mut app, 100, 16);
    let area = rendered_composer_prompt_area(&app);
    let width = usize::from(area.width) - COMPOSER_PROMPT_PREFIX_WIDTH;
    let prompt = format!("{}界", "a".repeat(width - 2));
    app.composer.set_prompt(prompt.clone());
    for (terminal_width, col) in [(100, 0), (110, width), (100, 0)] {
        app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
        let (_, visible, position) = render_to_backend_state(&mut app, terminal_width, 16);
        let area = rendered_composer_prompt_area(&app);
        let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
        assert!(visible);
        assert_eq!(position, (x + col as u16, area.y + 1));
        assert_eq!(app.composer.prompt, prompt);
    }

    let prompt = format!("first\n{}{}", "middle\n".repeat(16), "z".repeat(width));
    app.composer.set_prompt(prompt.clone());
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, visible, position) = render_to_backend_state(&mut app, 100, 16);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    assert_eq!(
        app.layout.main_content.unwrap().height,
        COMPOSER_CONTEXT_RESERVE_ROWS
    );
    assert!(visible);
    assert_eq!(position, (x, area.bottom() - 1));
    assert_eq!(buffer[(area.right() - 1, area.bottom() - 2)].symbol(), "z");
    assert_eq!(buffer[(x, area.bottom() - 1)].symbol(), " ");
    app.composer.cursor = 0;
    let (buffer, _, position) = render_to_backend_state(&mut app, 100, 16);
    assert_eq!(position, (x, area.y));
    assert_eq!(buffer_row_text(&buffer, area.y, x, 5), "first");
    assert_eq!(app.composer.prompt, prompt);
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

#[test]
fn composer_height_shrinks_after_prompt_is_cleared() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "one\ntwo\nthree\nfour\nfive".to_owned();

    render_to_text(&mut app, 100, 20);
    assert_eq!(
        app.layout.composer.unwrap().height,
        COMPOSER_HEADER_ROWS + 5
    );

    app.composer.clear_prompt();
    render_to_text(&mut app, 100, 20);

    assert_eq!(app.layout.composer.unwrap().height, COMPOSER_HEIGHT);
    assert_eq!(
        rendered_composer_prompt_area(&app).height,
        COMPOSER_PROMPT_ROWS
    );
}

#[test]
fn composer_model_editor_scrolls_to_the_literal_suffix_and_keeps_rows_clickable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    let prefix = "custom-".repeat(14);
    let preset = format!("{prefix}preset");
    app.composer
        .targets
        .entry(InteractiveHarness::Codex)
        .or_default()
        .model_presets = vec![preset.clone()];
    app.composer.popover = Some(ComposerPopover::Model {
        value: prefix,
        open_effort_after_selection: false,
        selected_preset: None,
    });
    for ch in "typed".chars() {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    for width in [120, 40] {
        let buffer = render_to_buffer(&mut app, width, 20);
        let (_, typed_y) = text_position(&buffer, "custom-typed").unwrap();
        let (_, preset_y) = text_position(&buffer, "custom-preset").unwrap();
        assert!(preset_y > typed_y);
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 40, 20);
    assert!(text_position(&buffer, "custom-type").is_some());
    assert!(text_position(&buffer, "custom-typed").is_none());
    let (x, y) = text_position(&buffer, "custom-preset").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert_eq!(app.composer.active_target_config().model, Some(preset));
}

#[test]
fn interactive_composer_speed_chip_gates_and_resets_fast_on_user_edits() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("standard-only".to_owned()),
            effort: None,
            codex_service_tier: Some(CodexServiceTierOverride::Fast),
            model_presets: Vec::new(),
        },
    );
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            HarnessCatalogEntry {
                models: vec![HarnessModel {
                    value: "standard-only".to_owned(),
                    display: None,
                    is_default: true,
                    context_window_tokens: None,
                    input_modalities: None,
                    efforts: Vec::new(),
                    default_effort: None,
                    codex_fast: CodexFastCapability::Unsupported,
                    codex_ultrafast: CodexFastCapability::Unsupported,
                }],
                fallback_efforts: Vec::new(),
                ..Default::default()
            },
        )]),
    };

    let text = render_to_text(&mut app, 120, 20);
    assert!(
        app.layout
            .composer_control_hits
            .iter()
            .any(|hit| hit.control == ComposerChip::Speed),
        "{text}"
    );
    app.composer.popover = Some(ComposerPopover::Speed { selected: 1 });
    let text = render_to_text(&mut app, 120, 20);
    assert!(text.contains("Fast (unsupported by model)"), "{text}");

    app.composer.popover = Some(ComposerPopover::Model {
        value: "standard-only".to_owned(),
        open_effort_after_selection: false,
        selected_preset: Some(0),
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.codex_service_tier),
        None
    );

    app.composer
        .targets
        .get_mut(&InteractiveHarness::Codex)
        .unwrap()
        .codex_service_tier = Some(CodexServiceTierOverride::Fast);
    let selected = InteractiveHarness::all()
        .position(|harness| harness == InteractiveHarness::Antigravity)
        .unwrap();
    app.composer.popover = Some(ComposerPopover::Target { selected });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.composer
            .targets
            .get(&InteractiveHarness::Codex)
            .and_then(|target| target.codex_service_tier),
        None
    );
    let text = render_to_text(&mut app, 120, 20);
    assert!(
        !app.layout
            .composer_control_hits
            .iter()
            .any(|hit| hit.control == ComposerChip::Speed),
        "{text}"
    );
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(tui_config_path(&root)).unwrap()).unwrap();
    assert!(
        value["composer"]["targets"]["codex"]
            .get("codex_service_tier")
            .is_none()
    );
}

#[test]
fn composer_right_click_without_prompt_selection_pastes_despite_other_surface_selection() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "selectable dashboard card", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.set_side_panel_visible(false);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 160, 32);
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));
    assert!(app.dashboard_card_text_selection.is_some());

    app.composer.set_prompt("draft".to_owned());
    app.composer.cursor = 2;
    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Mode;
    set_clipboard_text("pasted").unwrap();
    set_test_clipboard_image(None);
    render_to_buffer(&mut app, 160, 32);
    let prompt = rendered_composer_prompt_area(&app);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        prompt.x,
        prompt.y,
    ));
    assert_eq!(app.composer.prompt, "drpastedaft");
    assert_eq!(app.composer.cursor, "drpasted".len());
    assert!(app.dashboard_card_text_selection.is_some());
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    take_test_clipboard_text();
    let _ = (app_tx, log_tx);
}

#[test]
fn focused_codex_session_embedded_composer_grows_with_prompt_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "one\ntwo\nthree\nfour".to_owned();

    let text = render_to_text(&mut app, 100, 24);
    let composer = app.layout.composer.expect("embedded composer");
    let prompt_area = rendered_composer_prompt_area(&app);
    let lines = text.lines().collect::<Vec<_>>();

    assert_eq!(composer.height, COMPOSER_HEADER_ROWS + 4);
    assert_eq!(prompt_area.height, 4);
    assert!(lines[prompt_area.y as usize].contains("> one"));
    assert!(lines[prompt_area.y.saturating_add(3) as usize].contains("four"));
}

#[test]
fn focused_codex_session_composer_renders_stop_button_in_prompt_gutter() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.terminal_focused = true;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer
        .set_prompt("typed text that should stay clear of the stop button".to_owned());

    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 24);
    let hit = app
        .layout
        .codex_composer_control_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .copied()
        .expect("Codex composer control hit");
    let prompt_area = rendered_composer_prompt_area(&app);
    let label_y = hit.area.y.saturating_add(hit.area.height / 2);
    let button = buffer_row_text(&buffer, label_y, hit.area.x, hit.area.width);
    let stop_text = " ■ Stop ";

    assert!(
        buffer_row_text(&buffer, prompt_area.y - 1, prompt_area.x, prompt_area.width)
            .contains("image-1.png")
    );
    let (text_x, text_y) = composer_prompt_text_position(&buffer, &app, "typed");
    app.handle_composer_mouse_down(text_x + 1, text_y);
    assert_eq!(app.composer.cursor, 1);
    assert!(app.handle_composer_mouse_drag(text_x + 5, text_y));
    assert_eq!(composer_selection_bounds(&app), Some((1, 5)));

    assert!(hit.enabled);
    assert_eq!(hit.area.height, 3);
    assert_eq!(hit.area.y, prompt_area.y);
    assert_eq!(label_y, prompt_area.y.saturating_add(1));
    assert_eq!(hit.area.x, prompt_area.right());
    assert_eq!(hit.area.width, UnicodeWidthStr::width(stop_text) as u16);
    assert_eq!(button, stop_text);
    assert!(
        buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width)
            .trim()
            .is_empty()
    );
    assert!(
        buffer_row_text(
            &buffer,
            hit.area.y.saturating_add(2),
            hit.area.x,
            hit.area.width
        )
        .trim()
        .is_empty()
    );
    for y in hit.area.y..hit.area.y.saturating_add(hit.area.height) {
        for x in hit.area.x..hit.area.x.saturating_add(hit.area.width) {
            let cell = &buffer[(x, y)];
            assert_eq!(cell.fg, app.palette.composer_bg);
            assert_eq!(cell.bg, app.palette.error);
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
    }
    assert!(cursor_visible);
    if cursor_position.1 >= hit.area.y
        && cursor_position.1 < hit.area.y.saturating_add(hit.area.height)
    {
        assert!(
            cursor_position.0 < hit.area.x,
            "{cursor_position:?} {hit:?}"
        );
    }

    {
        let MainTabKind::CodexSession(tab) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        tab.status = CodexSessionStatus::Idle;
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(app.layout.codex_composer_control_hits.is_empty());
    assert!(!text.contains("■ Stop"), "{text}");
}

#[test]
fn codex_running_composer_enter_enqueues_prompt_without_rendering_until_turn_start() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    attach_codex_session_record_for_tab(&mut app, tab_id, "test-model");
    app.focus_pane = FocusPane::Composer;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.set_prompt("next prompt".to_owned());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.queued_turns.len(), 1);
    assert_eq!(session.queued_turns[0].prompt, "next prompt");
    assert!(session.transcript.is_empty());
    assert!(session.semantic_transcript.is_empty());
    assert_eq!(app.composer.prompt, "");

    {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        session.progress.context = Some(crate::agent_progress::Context {
            used: 42,
            capacity: None,
        });
        prepare_next_queued_codex_session_turn(tab_id, session).expect("queued turn");
        assert_eq!(session.progress, Default::default());
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> next prompt"), "{text}");
}
