use super::*;

#[test]
fn terminal_and_interactive_launches_follow_current_target() {
    let (_temp, root) = temp_git_root();
    let first_target = root.join("crates/one");
    let second_target = root.join("crates/two");
    fs::create_dir_all(&first_target).unwrap();
    fs::create_dir_all(&second_target).unwrap();
    let args_path = root.join("launch-args.txt");
    let input_path = root.join("launch-input.bin");
    let exe = build_fake_interactive_recorder(&root, "launch-cwd", &args_path, &input_path);
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);

    app.target_input = first_target.to_string();
    app.open_process_tab(
        ProcessCommandSpec {
            title: "fake terminal".to_owned(),
            command: exe.clone(),
            args: Vec::new(),
            transcript_slug: "fake-terminal".to_owned(),
            transcript_header_command: "fake terminal".to_owned(),
            refresh_git_on_exit: false,
        },
        &app_tx,
    )
    .unwrap();
    let process = match &app.tabs[app.active_tab].kind {
        MainTabKind::Process(tab) => tab,
        _ => panic!("expected process tab"),
    };
    assert_same_path(&process.cwd, &first_target);
    assert!(process.transcript_path.starts_with(forgra_root(&root)));

    app.target_input = second_target.to_string();
    app.open_process_tab(
        ProcessCommandSpec {
            title: "fake terminal two".to_owned(),
            command: exe.clone(),
            args: Vec::new(),
            transcript_slug: "fake-terminal-two".to_owned(),
            transcript_header_command: "fake terminal two".to_owned(),
            refresh_git_on_exit: false,
        },
        &app_tx,
    )
    .unwrap();
    let second_process = match &app.tabs[app.active_tab].kind {
        MainTabKind::Process(tab) => tab,
        _ => panic!("expected process tab"),
    };
    assert_same_path(&second_process.cwd, &second_target);
    assert!(
        second_process
            .transcript_path
            .starts_with(forgra_root(&root))
    );

    app.open_process_tab(
        ProcessCommandSpec {
            title: "fake git".to_owned(),
            command: exe,
            args: Vec::new(),
            transcript_slug: "fake-git".to_owned(),
            transcript_header_command: "fake git".to_owned(),
            refresh_git_on_exit: true,
        },
        &app_tx,
    )
    .unwrap();
    let git_process = match &app.tabs[app.active_tab].kind {
        MainTabKind::Process(tab) => tab,
        _ => panic!("expected git process tab"),
    };
    assert_same_path(&git_process.cwd, &root);

    app.kill_all_process_tabs();
}

#[test]
fn windows_vt_keypad_enter_accepts_the_highlighted_question_option() {
    let labels = ["First", "Second", "Third", "None of the above"];
    for (selection, accept, index) in [
        ("", "\r", 0),
        ("", "\x1b[57414u", 0),
        ("\x1b[B", "\r", 1),
        ("\x1b[B", "\x1b[57414;129u", 1),
        ("\x1b[57420u", "\x1b[57414u", 1),
        ("", "\x1b[57402;129u", 2),
        ("\x1b[B\x1b[B\x1b[B", "\r", 3),
        ("\x1b[B\x1b[B\x1b[B", "\x1b[57414u", 3),
        ("", "4", 3),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let (task_key, _) = seed_active_task_tab(&mut app, "test");
        let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
        seed_live_user_question(
            &mut app,
            task_key,
            uuid::Uuid::new_v4(),
            answer_tx,
            "Pick one.",
            labels
                .map(|label| UserQuestionOption {
                    label: label.to_owned(),
                    description: String::new(),
                    recommended: label == "First",
                })
                .to_vec(),
        );
        let mut converter = WindowsVtInputConverter::new();
        let mut replay = |app: &mut TuiApp, input: &str| {
            for event in converter.parse_bytes(input.as_bytes(), false) {
                handle_terminal_event(app, &app_tx, &log_tx, event).unwrap();
            }
        };
        replay(&mut app, selection);
        replay(&mut app, accept);
        if index == 3 {
            let state = app.user_question_state.as_ref().unwrap();
            assert_eq!(state.selected_option, index);
            assert!(state.editing_notes);
            assert!(state.notes.text.is_empty());
            assert!(answer_rx.try_recv().is_err());
            replay(&mut app, "first\x1b[57414;130usecond");
            assert_eq!(
                app.user_question_state.as_ref().unwrap().notes.text,
                "first\nsecond"
            );
            assert!(answer_rx.try_recv().is_err());
            replay(&mut app, "\x1b[57414u");
        }
        if let Some(pending) = &app.pending_user_question_submission {
            app.service_pending_user_question_submission(pending.deadline, &app_tx, &log_tx)
                .unwrap();
        }
        let answer = answer_rx.try_recv().unwrap();
        assert_eq!(answer.selected_index, index);
        assert_eq!(answer.answer["answer"], labels[index]);
        assert_eq!(
            answer.notes.as_deref(),
            (index == 3).then_some("first\nsecond")
        );
        assert!(answer_rx.try_recv().is_err());
    }
}

#[cfg(windows)]
#[test]
fn windows_vt_win32_backspace_edits_the_prompt_once_per_press() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut converter = WindowsVtInputConverter::new();
    app.composer.prompt = "abc".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    for expected in ["ab", "a"] {
        let mut events = Vec::new();
        for unit in "\x1b[8;14;8;1;0;1_\x1b[8;14;8;0;0;1_".encode_utf16() {
            events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
        }
        events.extend(converter.flush());
        handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now())
            .unwrap();
        assert_eq!(app.composer.prompt, expected);
        assert_eq!(app.composer.cursor, expected.len());
    }
}

#[test]
fn windows_vt_modified_enter_inserts_one_newline_without_submitting() {
    for (input, expected) in [
        ("a\x1b[13;130ub", "a\nb"),
        ("a\x1b[13;131ub", "a\nb"),
        ("[13;130u", "[13;130u"),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let mut converter = WindowsVtInputConverter::new();
        let mut events = converter.parse_bytes(input.as_bytes(), false);
        events.extend(converter.flush());
        handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now())
            .unwrap();

        assert_eq!(app.composer.prompt, expected, "{input:?}");
        assert!(app.confirmation.is_none());
        assert!(app.active_tasks.is_empty());
    }
}

#[test]
fn windows_vt_keypad_types_arithmetic_into_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut converter = WindowsVtInputConverter::new();
    let mut events = Vec::new();
    for code in [57400, 57401, 57402, 57413, 57403, 57404, 57409, 57405] {
        for unit in format!("\x1b[{code};129u").encode_utf16() {
            events.extend(converter.parse_utf16_unit(unit, KeyModifiers::NONE, true));
        }
    }
    events.extend(converter.flush());
    assert_eq!(events.len(), 8);
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now()).unwrap();

    assert_eq!(app.composer.prompt, "123+45.6");
}

#[tokio::test(flavor = "current_thread")]
async fn windows_vt_mixed_input_submits_exact_composer_prompt_once() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut converter = WindowsVtInputConverter::new();
    let mut guard = ComposerPlainEnterPasteGuard::default();
    let now = Instant::now();
    let (edit, newline) = if cfg!(windows) {
        (
            "x\x1b[8;14;8;1;0;1_\x1b[8;14;8;0;0;1_",
            "\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_",
        )
    } else {
        ("", "\n")
    };
    let input =
        format!("a\x1b[57400;129u{edit}\x1b[13;194u\x1b[200~café{newline}🦀\x1b[201~\x1b[13;195uz");
    for unit in input.encode_utf16() {
        let events = converter.parse_utf16_unit(unit, KeyModifiers::NONE, true);
        handle_guarded_terminal_events_at(&mut app, &app_tx, &log_tx, events, &mut guard, now);
        assert!(app.confirmation.is_none());
        assert!(app.active_tasks.is_empty());
    }
    assert!(converter.flush().is_empty());
    let expected = "a1\ncafé\n🦀\nz";
    assert_eq!(app.composer.prompt, expected);
    assert_eq!(app.composer.cursor, expected.len());

    let submit_at = now + COMPOSER_PASTE_ENTER_GUARD + Duration::from_millis(1);
    let mut events = converter.parse_bytes(b"\x1b[13;", true);
    events.extend(converter.parse_bytes(b"193u", false));
    assert_eq!(events, [Event::Key(KeyCode::Enter.into())]);
    assert!(converter.flush().is_empty());
    handle_guarded_terminal_events_at(&mut app, &app_tx, &log_tx, events, &mut guard, submit_at);

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    active.cancellation_token.cancel();
    assert_eq!(metadata.input.as_ref().unwrap().user_prompt, expected);
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.cursor, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn windows_vt_bracketed_paste_inserts_multiline_without_enter_submit() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let mut converter = WindowsVtInputConverter::new();
    let mut should_quit = false;

    for event in converter.parse_bytes(b"\x1b[200~first\nsecond\x1b[201~", false) {
        should_quit |= handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert!(!should_quit);
    assert_eq!(app.composer.prompt, "first\nsecond");
    assert!(app.active_tasks.is_empty());
    assert!(app.command_palette.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    for active in app.active_tasks.values() {
        active.cancellation_token.cancel();
    }
}

#[test]
fn windows_vt_bracketed_paste_collapses_large_paste() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    let mut converter = WindowsVtInputConverter::new();

    for event in converter.parse_bytes(b"\x1b[200~first\nsecond\nthird\x1b[201~", false) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.composer.prompt, "first\nsecond\nthird");
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    let rendered = render_to_text(&mut app, 100, 20);
    assert!(rendered.contains("[3 lines pasted]"));
    assert!(!rendered.contains("second"));
    assert!(app.active_tasks.is_empty());
}

#[cfg(windows)]
#[test]
fn windows_vt_bracketed_paste_decodes_enter_pairs_across_reads() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, log_tx) = test_channels();
    let mut converter = WindowsVtInputConverter::new();

    let mut events = converter.parse_bytes(b"\x1b[200~first\x1b[13;28;13;", true);
    events.extend(converter.parse_bytes(b"1;0;1_\x1b[13;28;13;0;0;1_\x1b[13;28;13;1;0;1_", true));
    events.extend(converter.parse_bytes(b"\x1b[13;28;13;0;0;1_  third\x1b[201~", false));
    assert!(matches!(events.as_slice(), [Event::Paste(_)]));
    for event in events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }

    assert_eq!(app.composer.prompt, "first\n\n  third");
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    assert_eq!(app.composer.collapsed_pastes.len(), 1);
    assert!(render_to_text(&mut app, 100, 20).contains("[3 lines pasted]"));
    assert!(app.active_tasks.is_empty());
}

#[cfg(windows)]
#[test]
fn windows_composer_paste_only_decodes_complete_escaped_enter_pairs() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.handle_composer_paste(concat!(
        "α\r\n\tβ\r\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_\n🦀",
        "[13;28;13;1;0;1_[13;28;13;0;0;1_",
        "\x1b[13;28;13;1;0;1_\x1b[31m",
    ));

    assert_eq!(
        app.composer.prompt,
        "α\n\tβ\n\n\n🦀[13;28;13;1;0;1_[13;28;13;0;0;1_[13;28;13;1;0;1_[31m"
    );
    assert_eq!(app.composer.cursor, app.composer.prompt.len());
    assert!(render_to_text(&mut app, 100, 20).contains("[5 lines pasted]"));
    assert!(app.active_tasks.is_empty());
}

#[test]
fn windows_vt_bracketed_paste_split_across_reads_stays_one_paste() {
    let mut converter = WindowsVtInputConverter::new();

    let mut emitted = converter.parse_bytes(b"\x1b[200~first\n", true);
    emitted.extend(converter.parse_bytes(b"second\x1b[201~", false));

    assert_eq!(
        emitted
            .iter()
            .filter_map(|event| match event {
                Event::Paste(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["first\nsecond"]
    );
}

#[test]
fn windows_vt_sgr_mouse_coordinates_match_hit_test_coordinates() {
    let mut converter = WindowsVtInputConverter::new();

    let events = converter.parse_bytes(b"\x1b[<0;42;12M", false);

    assert_eq!(
        events,
        vec![Event::Mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            41,
            11,
        ))]
    );
}

#[test]
fn windows_vt_right_click_attaches_one_image_per_press() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_clipboard_text("fallback").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    render_to_buffer(&mut app, 100, 24);
    let prompt = rendered_composer_prompt_area(&app);
    let mut decoder = WindowsVtInputConverter::new();
    let x = prompt.x + 1;
    let y = prompt.y + 1;
    let reports = format!("\x1b[<2;{x};{y}M\x1b[<34;{x};{y}M\x1b[<2;{x};{y}m");
    let mut events = Vec::new();
    for unit in reports.encode_utf16() {
        events.extend(decoder.parse_utf16_unit(unit, KeyModifiers::NONE, true));
    }
    events.extend(decoder.flush());
    assert_eq!(events.len(), 3);
    for event in events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(app.composer.prompt.is_empty());

    render_to_buffer(&mut app, 100, 24);
    let prompt = rendered_composer_prompt_area(&app);
    let press = MouseEventKind::Down(MouseButton::Right);
    app.handle_mouse_event(mouse(press, prompt.x, prompt.y - 1));
    assert_eq!(app.composer.image_attachments.len(), 1);
    for _ in 0..5 {
        app.handle_mouse_event(mouse(press, prompt.x, prompt.y));
    }
    assert_eq!(app.composer.image_attachments.len(), 5);
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment limit is 5")
    );
    set_test_clipboard_image(None);
    take_test_clipboard_text();
}

#[test]
fn windows_vt_ctrl_v_pastes_one_visible_image_then_clipboard_text() {
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    set_clipboard_text("fallback text").unwrap();
    set_test_clipboard_image(Some(tiny_clipboard_image()));

    let mut decoder = WindowsVtInputConverter::new();
    let mut paste = |app: &mut TuiApp| {
        let mut events = decoder.parse_utf16_unit(0x16, KeyModifiers::CONTROL, true);
        events.extend(decoder.flush());
        assert_eq!(events.len(), 1);
        handle_terminal_event(app, &app_tx, &log_tx, events.pop().unwrap()).unwrap();
    };
    paste(&mut app);

    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.image_attachments.len(), 1);
    let screen = render_to_text(&mut app, 80, 24);
    assert_eq!(screen.matches("image-1.png").count(), 1, "{screen}");
    let prompt = app.layout.composer_prompt.unwrap();
    assert!(
        screen
            .lines()
            .nth(usize::from(prompt.y - 1))
            .unwrap()
            .contains("image-1.png")
    );

    set_test_clipboard_image(None);
    paste(&mut app);
    assert_eq!(app.composer.prompt, "fallback text");
    assert_eq!(app.composer.image_attachments.len(), 1);
    take_test_clipboard_text();
}

#[test]
fn windows_vt_empty_bracketed_paste_attaches_image_once_complete_and_fragmented() {
    for fragmented in [false, true] {
        set_test_clipboard_image(Some(tiny_clipboard_image()));
        set_clipboard_text("fallback text").unwrap();
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.composer.set_prompt("keep draft".to_owned());
        app.composer.cursor = 5;

        let events = decode_windows_vt_input("\x1b[200~\x1b[201~", fragmented);
        assert_eq!(
            events,
            vec![Event::Paste(String::new())],
            "fragmented={fragmented}"
        );
        for event in events {
            assert!(!handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap());
        }

        assert_eq!(app.composer.prompt, "keep draft");
        assert_eq!(app.composer.cursor, 5);
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
        assert_eq!(app.composer.image_attachments[0].width, 2);
        assert_eq!(app.composer.image_attachments[0].height, 1);
        assert!(app.error_message.is_none());
        assert!(app.error_message_deadline().is_none());
        assert!(app.active_tasks.is_empty());
        assert!(app.confirmation.is_none());
        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Core(MainView::Dashboard))
        ));
        let screen = render_to_text(&mut app, 80, 24);
        assert_eq!(screen.matches("image-1.png").count(), 1, "{screen}");
        let prompt = app.layout.composer_prompt.unwrap();
        assert!(
            screen
                .lines()
                .nth(usize::from(prompt.y - 1))
                .unwrap()
                .contains("image-1.png"),
            "{screen}"
        );
        assert_eq!(take_test_clipboard_text().as_deref(), Some("fallback text"));
    }
    set_test_clipboard_image(None);
}

#[test]
fn windows_vt_empty_bracketed_paste_numbers_repeated_images_and_enforces_limit() {
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    set_clipboard_text("fallback text").unwrap();
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);

    for expected in 1..=5 {
        for event in events.clone() {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }
        assert_eq!(app.composer.image_attachments.len(), expected);
        assert_eq!(
            app.composer.image_attachments.last().unwrap().name,
            format!("image-{expected}.png")
        );
        assert!(app.composer.prompt.is_empty());
        assert!(app.active_tasks.is_empty());
    }

    for event in events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 5);
    assert_eq!(
        app.error_message.as_deref(),
        Some("image attachment limit is 5")
    );
    assert!(app.error_message_deadline().is_none());
    assert!(app.composer.prompt.is_empty());
    assert!(app.active_tasks.is_empty());
    take_test_clipboard_text();
    set_test_clipboard_image(None);
}

#[test]
fn windows_composer_paste_empty_clipboard_reports_no_image_briefly_and_preserves_draft() {
    set_test_clipboard_image(None);
    take_test_clipboard_text();
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("keep draft".to_owned());
    app.composer.cursor = 4;
    app.composer
        .image_attachments
        .push(composer_png_attachment("existing.png", 1, 1, 4));
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);
    let before = Instant::now();

    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }

    assert_eq!(app.composer.prompt, "keep draft");
    assert_eq!(app.composer.cursor, 4);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "existing.png");
    assert_eq!(
        app.error_message.as_deref(),
        Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE)
    );
    let deadline = app.error_message_deadline().unwrap();
    assert!(deadline >= before + COMPOSER_CLIPBOARD_NO_IMAGE_FEEDBACK);
    assert!(deadline <= Instant::now() + COMPOSER_CLIPBOARD_NO_IMAGE_FEEDBACK);
    assert!(app.active_tasks.is_empty());
    assert!(render_to_text(&mut app, 100, 24).contains(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE));
    assert!(!app.service_error_message_timeout(deadline - Duration::from_millis(1)));
    assert_eq!(
        app.error_message.as_deref(),
        Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE)
    );
    assert!(app.service_error_message_timeout(deadline));
    assert!(app.error_message.is_none());
    assert!(app.error_message_deadline().is_none());
    assert!(!render_to_text(&mut app, 100, 24).contains(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE));

    set_clipboard_text("clipboard text").unwrap();
    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }
    assert_eq!(app.composer.prompt, "keep draft");
    assert_eq!(app.composer.cursor, 4);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(
        app.error_message.as_deref(),
        Some(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE)
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "keepx draft");
    assert!(app.error_message.is_none());
    assert!(app.error_message_deadline().is_none());
    take_test_clipboard_text();
}

#[test]
fn windows_composer_paste_empty_clipboard_errors_and_unsupported_images_preserve_draft() {
    struct ResetClipboard;
    impl Drop for ResetClipboard {
        fn drop(&mut self) {
            set_test_clipboard_error(None);
            set_test_clipboard_image(None);
            take_test_clipboard_text();
        }
    }
    let _reset = ResetClipboard;
    set_test_clipboard_image(None);
    take_test_clipboard_text();

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("draft α".to_owned());
    app.composer.cursor = 5;
    app.composer
        .image_attachments
        .push(composer_png_attachment("existing.png", 1, 1, 4));
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);

    set_test_clipboard_error(Some("display clipboard unavailable".to_owned()));
    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("paste failed")
                && message.contains("display clipboard unavailable")),
        "unexpected error message: {:?}",
        app.error_message
    );
    assert!(app.error_message_deadline().is_none());
    assert_eq!(app.composer.prompt, "draft α");
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "existing.png");
    assert!(app.active_tasks.is_empty());

    set_test_clipboard_error(None);
    set_test_clipboard_unsupported_image(Some("unsupported clipboard image".to_owned()));
    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }
    assert_eq!(
        app.error_message.as_deref(),
        Some("unsupported clipboard image")
    );
    assert!(app.error_message_deadline().is_none());
    assert_eq!(app.composer.prompt, "draft α");
    assert_eq!(app.composer.cursor, 5);
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "existing.png");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn windows_composer_paste_nonempty_bracketed_text_precedes_clipboard_image() {
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    set_clipboard_text("clipboard fallback").unwrap();
    for fragmented in [false, true] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let events = decode_windows_vt_input("\x1b[200~ \tα\r\nβ\rline\n🦀  \x1b[201~", fragmented);

        for event in events {
            handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
        }

        assert_eq!(app.composer.prompt, " \tα\nβ\nline\n🦀  ");
        assert_eq!(app.composer.cursor, app.composer.prompt.len());
        assert!(app.composer.image_attachments.is_empty());
        assert!(app.error_message.is_none());
        assert!(app.error_message_deadline().is_none());
        assert!(app.active_tasks.is_empty());
    }

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    for event in decode_windows_vt_input("\x1b[200~ \t \x1b[201~", false) {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }
    assert_eq!(app.composer.prompt, " \t ");
    assert!(app.composer.image_attachments.is_empty());
    assert!(app.error_message.is_none());
    assert!(app.active_tasks.is_empty());
    take_test_clipboard_text();
    set_test_clipboard_image(None);
}

#[test]
fn windows_composer_paste_empty_bracketed_paste_respects_focus_dialogs_and_busy_state() {
    struct ResetClipboard;
    impl Drop for ResetClipboard {
        fn drop(&mut self) {
            set_test_clipboard_error(None);
            set_test_clipboard_image(None);
            take_test_clipboard_text();
        }
    }
    let _reset = ResetClipboard;
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    set_test_clipboard_error(Some("unavailable".to_owned()));
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.set_prompt("draft".to_owned());
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);
    let paste = |app: &mut TuiApp| {
        for event in &events {
            handle_terminal_event(app, &app_tx, &log_tx, event.clone()).unwrap();
        }
        assert_eq!(app.composer.prompt, "draft");
        assert!(app.composer.image_attachments.is_empty());
        assert!(app.error_message.is_none());
        assert!(app.active_tasks.is_empty());
    };

    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Prompt;
    paste(&mut app);

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Mode;
    paste(&mut app);

    app.composer.focus = ComposerFocus::Prompt;
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    paste(&mut app);
    assert!(app.composer.popover.is_some());
    app.composer.popover = None;

    app.modal_dialog_reveal_override = true;
    app.confirmation = Some((
        "Abort all?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    paste(&mut app);
    assert!(app.confirmation.is_some());
    app.confirmation = None;
    app.modal_dialog_reveal_override = false;

    app.commit_generation = Some(CommitGeneration {
        id: uuid::Uuid::new_v4(),
        token: CancellationToken::new(),
        result: None,
    });
    assert!(app.dashboard_composer_busy());
    paste(&mut app);
    app.commit_generation = None;

    app.shared_composer_expanded = false;
    paste(&mut app);
}

#[test]
fn windows_vt_empty_bracketed_paste_attaches_images_in_new_chat_and_follow_up() {
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
    assert!(app.composer.prompt.is_empty());
    assert!(app.active_tasks.is_empty());
    let Some(MainTabKind::CodexSession(tab)) = active_tab_kind(&app) else {
        panic!("expected new chat draft");
    };
    assert!(tab.is_draft);
    assert!(tab.queued_turns.is_empty());

    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let cwd = app.base_dir.clone();
    let Some(MainTabKind::CodexSession(tab)) = active_tab_kind_mut(&mut app) else {
        panic!("expected interactive chat");
    };
    tab.is_draft = false;
    tab.status = CodexSessionStatus::Running;
    tab.cwd = cwd;
    for event in &events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event.clone()).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.image_attachments[0].name, "image-1.png");
    assert!(app.composer.prompt.is_empty());
    assert!(app.active_tasks.is_empty());
    let Some(MainTabKind::CodexSession(tab)) = active_tab_kind(&app) else {
        panic!("expected interactive follow-up chat");
    };
    assert!(!tab.is_draft);
    assert!(tab.queued_turns.is_empty());
    assert!(tab.transcript.is_empty());
    set_test_clipboard_image(None);
}

#[test]
fn windows_vt_empty_bracketed_paste_image_only_submission_retains_attachment() {
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);

    for event in events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert!(app.composer.prompt.is_empty());
    assert!(app.active_tasks.is_empty());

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
    assert_eq!(input.image_attachments.len(), 1);
    assert_eq!(input.image_attachments[0].name, "image-1.png");
    active.cancellation_token.cancel();
    set_test_clipboard_image(None);
}

#[test]
fn windows_composer_paste_empty_image_repainting_is_disk_free_cold_and_warm() {
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    take_test_clipboard_text();
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let guard = super::super::guarded_fs::forbid_io();
    let events = decode_windows_vt_input("\x1b[200~\x1b[201~", false);
    for event in events {
        handle_terminal_event(&mut app, &app_tx, &log_tx, event).unwrap();
    }
    assert!(app.composer.prompt.is_empty());
    assert_eq!(app.composer.image_attachments.len(), 1);
    for width in [100, 100, 85] {
        assert!(render_to_text(&mut app, width, 26).contains("image-1.png"));
    }
    for width in [100, 85] {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(render_to_text(&mut app, width, 26).contains("image-1.png"));
    }
    assert_eq!(app.composer.prompt, "xx");
    assert!(app.active_tasks.is_empty());
    drop(guard);
    set_test_clipboard_image(None);
}

#[test]
fn terminal_focus_events_update_focus_state_and_reset_caret() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    app.handle_terminal_focus_lost();
    assert!(!app.terminal_focused);

    let old_epoch = Instant::now() - Duration::from_secs(10);
    app.composer.caret_epoch = old_epoch;
    app.handle_terminal_focus_gained();

    assert!(app.terminal_focused);
    assert!(app.composer.caret_epoch > old_epoch);
}

#[test]
fn terminal_command_specs_follow_shell_kind() {
    let powershell =
        terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", Some("echo hi"));
    assert_eq!(
        powershell.args,
        vec!["-NoLogo", "-NoProfile", "-Command", "echo hi"]
    );
    assert_eq!(powershell.transcript_header_command, "echo hi");

    let cmd = terminal_command_spec_for(ShellKind::Cmd, "cmd.exe", Some("echo hi"));
    assert_eq!(cmd.args, vec!["/C", "echo hi"]);
    assert_eq!(cmd.transcript_header_command, "echo hi");

    let sh = terminal_command_spec_for(ShellKind::Sh, "sh", Some("echo hi"));
    assert_eq!(sh.args, vec!["-lc", "echo hi"]);
    assert_eq!(sh.transcript_header_command, "echo hi");

    let bare = terminal_command_spec_for(ShellKind::PowerShell, "powershell.exe", None);
    assert_eq!(bare.title, "terminal");
    assert_eq!(bare.args, vec!["-NoLogo", "-NoProfile"]);
    assert_eq!(bare.transcript_header_command, "powershell");

    let git = git_command_spec(vec![
        "commit".to_owned(),
        "-m".to_owned(),
        "hello world".to_owned(),
    ]);
    assert_eq!(git.transcript_header_command, "git commit -m 'hello world'");
}

#[test]
fn pty_process_zero_exit_drains_and_closes_tab() {
    let (_temp, root) = temp_root();
    let exe = build_fake_harness_executable(&root, "terminal-clean-exit", 0);
    let mut app = test_app(root);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let tab_id = app.next_tab_id;

    app.open_process_tab(
        ProcessCommandSpec {
            title: "successful terminal process".to_owned(),
            command: exe,
            args: Vec::new(),
            transcript_slug: "successful-terminal-process".to_owned(),
            transcript_header_command: "successful terminal process".to_owned(),
            refresh_git_on_exit: false,
        },
        &app_tx,
    )
    .unwrap();
    let transcript_path = process_tab_ref(&app, tab_id).transcript_path.clone();

    pump_tui_messages_until_tab_closes(&mut app, &mut app_rx, tab_id);

    assert!(!app.tabs.iter().any(|tab| tab.id == tab_id));
    let transcript = fs::read_to_string(transcript_path).unwrap();
    assert!(transcript.contains("fake-output"), "{transcript}");
    assert_eq!(
        app.status_message.as_deref(),
        Some("successful terminal process exited successfully")
    );
}

#[test]
fn process_pty_scrolling_matches_interactive_direction() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    render_to_text(&mut app, 100, 18);
    append_process_lines(&mut app, tab_id, 1, 48);
    render_to_text(&mut app, 100, 18);

    app.scroll_process_by_id(tab_id, -6);
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 6);
    append_process_lines(&mut app, tab_id, 49, 56);
    render_to_text(&mut app, 100, 18);
    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 6);

    app.scroll_process_by_id(tab_id, 6);
    append_process_lines(&mut app, tab_id, 57, 60);
    let text = render_to_text(&mut app, 100, 18);

    assert_eq!(process_tab_ref(&app, tab_id).scrollback, 0);
    assert!(text.contains("process transcript line 60"));
}

#[test]
fn pty_backed_tabs_forward_paste_to_writers() {
    let (_process_temp, process_root) = temp_root();
    let mut process_app = test_app(process_root.clone());
    let process_written = Arc::new(Mutex::new(Vec::new()));
    let mut process = process_stub(&process_root, "shell");
    process.writer = Some(recording_writer(process_written.clone()));
    process_app.push_tab(MainTabKind::Process(Box::new(process)));
    process_app.focus_pane = FocusPane::Main;

    process_app.handle_paste("alpha\r\nbeta").unwrap();

    assert_eq!(&*process_written.lock().unwrap(), b"alpha\r\nbeta");
}
