use super::*;

#[test]
fn chat_modes_click_scrolled_mode_and_skill_rows() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.cached_skill_names = (0..10).map(|i| format!("skill{i}")).collect();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    for (input, name) in [("/", "/review"), ("/review /", "/skill8")] {
        app.composer.set_prompt(input.into());
        app.refresh_slash_completion(false);
        let index = app
            .composer_slash_command_matches()
            .iter()
            .position(|command| command.name == name)
            .unwrap();
        assert!(index >= 6);
        for _ in 0..index {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        let screen = render_to_text(&mut app, 120, 28);
        let hit = popover_hit(
            &app,
            |kind| matches!(kind, PopoverHitKind::ComposerSlashCommand(i) if *i == index),
        );
        assert!(
            screen
                .lines()
                .nth(hit.area.y as usize)
                .unwrap()
                .contains(name)
        );
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
        if name == "/review" {
            assert!(app.review_picker.is_some());
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        assert_eq!(app.composer.interactive_harness, InteractiveHarness::Codex);
    }
    assert_eq!(app.composer.prompt, "/review /skill8 ");
}

#[test]
fn steering_wrapped_background_and_copy() {
    use super::super::{SelectableTextRange, render_selectable_text_body};
    use crate::acp::Delivery::*;
    let attachment = || HarnessImageAttachment {
        name: "one.png".into(),
        path: "one.png".into(),
        mime_type: "image/png".into(),
        width: 1,
        height: 1,
        size_bytes: 4,
    };
    let mut item = SteeringSubmission {
        id: uuid::Uuid::new_v4(),
        status: Pending,
        launch: codex_launch_options("provider prompt"),
        original: "edit".into(),
        fallback_turn: None,
        queued_before: 0,
        position: 0,
    };
    let named_statuses = [
        (Pending, "Steering", "Steering"),
        (Dispatched, "Steering", "Steering"),
        (Queued, "Queued", "Queued"),
        (Unconfirmed, "Unconfirmed", "Unconfirmed"),
        (NotSent, "Not sent", "Not sent"),
    ];
    for (status, name, label) in named_statuses {
        item.status = status;
        let event = item.event();
        let TranscriptEvent::ToolOutput {
            method,
            name: event_name,
            body,
            ..
        } = &event
        else {
            panic!("expected steering event");
        };
        assert_eq!(method.as_deref(), Some("forgra/steer"));
        assert_eq!(event_name.as_deref(), Some(name));
        assert_eq!(body, &format!("{label} - edit"));
        assert_eq!(item.label(), format!("{label} - edit"));
    }
    item.status = Accepted;
    assert_eq!(item.event().body(), "edit");
    assert_eq!(item.label(), "Accepted - edit");

    item.launch.image_attachments = vec![attachment(), attachment()];
    for (status, name, label) in named_statuses {
        item.status = status;
        let event = item.event();
        let TranscriptEvent::ToolOutput {
            name: event_name,
            body,
            ..
        } = &event
        else {
            panic!("expected steering event");
        };
        assert_eq!(event_name.as_deref(), Some(name));
        assert_eq!(body, &format!("{label} - edit [2 image(s)]"));
        assert_eq!(item.label(), format!("{label} [2 image(s)] - edit"));
    }
    item.status = Accepted;
    assert_eq!(item.event().body(), "edit [2 image(s)]");
    assert_eq!(item.label(), "Accepted [2 image(s)] - edit");

    item.original.clear();
    for (status, _name, label) in named_statuses {
        item.status = status;
        assert_eq!(item.event().body(), format!("{label} - [2 image(s)]"));
        assert_eq!(item.label(), format!("{label} [2 image(s)] - "));
    }
    item.status = Accepted;
    assert_eq!(item.event().body(), "[2 image(s)]");
    assert_eq!(item.label(), "Accepted [2 image(s)] - ");

    item.original = "edit\n--api-key=abcdefghijk".into();
    item.status = Accepted;
    assert_eq!(
        item.event().body(),
        "edit\n--api-key=[REDACTED] [2 image(s)]"
    );
    item.status = NotSent;
    assert_eq!(
        item.event().body(),
        "Not sent - edit\n--api-key=[REDACTED] [2 image(s)]"
    );

    let steering = |status: crate::acp::Delivery, original: &str| {
        let mut launch = codex_launch_options("provider prompt");
        launch.image_attachments = vec![attachment(), attachment()];
        SteeringSubmission {
            id: uuid::Uuid::new_v4(),
            status,
            launch,
            original: original.into(),
            fallback_turn: None,
            queued_before: 0,
            position: 0,
        }
        .event()
    };
    let events = [
        codex_session_prompt_marker_event(1, "abcdefghijk").unwrap(),
        codex_session_answer_marker_event(1, "yes").unwrap(),
        steering(Pending, "edit\n--api-key=abcdefghijk"),
        steering(Dispatched, "edit"),
        steering(Queued, "edit"),
        steering(Unconfirmed, "edit"),
        steering(NotSent, "edit"),
        steering(Accepted, "edit\nsecond"),
        steering(Accepted, ""),
        TranscriptEvent::agent("reply"),
    ];
    let _guard = super::super::guarded_fs::forbid_io();
    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
        ThemePalette {
            accent: Color::Indexed(37),
            composer_bg: Color::Rgb(1, 2, 3),
            ..Default::default()
        },
    ] {
        let bg = user_message_background(palette.composer_bg);
        for (icon_mode, marker) in [
            (IconMode::Ascii, "-> "),
            (IconMode::Unicode, "↪ "),
            (IconMode::Nerd, "↪ "),
        ] {
            let text = render_semantic_transcript_with_options(
                &events,
                &TranscriptFoldState::default(),
                palette,
                SemanticTranscriptRenderOptions {
                    icon_mode,
                    ..Default::default()
                },
            );
            let expected_rows = [
                (
                    Some("Steering - "),
                    "edit",
                    Some("--api-key=[REDACTED] [2 image(s)]"),
                    palette.muted,
                ),
                (
                    Some("Steering - "),
                    "edit [2 image(s)]",
                    None,
                    palette.muted,
                ),
                (Some("Queued - "), "edit [2 image(s)]", None, palette.muted),
                (
                    Some("Unconfirmed - "),
                    "edit [2 image(s)]",
                    None,
                    palette.warning,
                ),
                (
                    Some("Not sent - "),
                    "edit [2 image(s)]",
                    None,
                    palette.error,
                ),
                (None, "edit", Some("second [2 image(s)]"), palette.accent),
                (None, "[2 image(s)]", None, palette.accent),
            ];
            let marker_width = crate::tui::shared::display_width(marker);
            assert_eq!(text.messages.len(), 2 + expected_rows.len());
            for (message, (prefix, first_line, second_line, color)) in
                text.messages[2..].iter().zip(expected_rows)
            {
                assert_eq!(message.indent, marker_width);
                assert_eq!(message.lines.len(), 1 + usize::from(second_line.is_some()));
                let line = &text.text.lines[message.lines.start];
                assert_eq!(line.style.bg, Some(bg));
                let mut expected_spans = vec![(marker, color)];
                if let Some(prefix) = prefix {
                    expected_spans.push((prefix, color));
                }
                expected_spans.push((first_line, palette.text));
                assert_eq!(line.spans.len(), expected_spans.len());
                for (span, (content, fg)) in line.spans.iter().zip(expected_spans) {
                    assert_eq!(span.content.as_ref(), content);
                    assert_eq!(span.style.fg, Some(fg));
                    assert_eq!(span.style.bg, None);
                }
                let expected_line = format!("{marker}{}{first_line}", prefix.unwrap_or_default());
                assert_eq!(line.to_string(), expected_line);
                if let Some(second) = second_line {
                    let next = &text.text.lines[message.lines.start + 1];
                    assert_eq!(next.style.bg, Some(bg));
                    assert_eq!(next.spans.len(), 1);
                    assert_eq!(next.spans[0].content.as_ref(), second);
                    assert_eq!(next.spans[0].style.fg, Some(palette.text));
                    assert_eq!(next.spans[0].style.bg, None);
                }
            }
            let expected_selection = format!(
                "> abcdefghijk\n\n> yes\n\n\
                 {marker}Steering - edit\n--api-key=[REDACTED] [2 image(s)]\n\n\
                 {marker}Steering - edit [2 image(s)]\n\n\
                 {marker}Queued - edit [2 image(s)]\n\n\
                 {marker}Unconfirmed - edit [2 image(s)]\n\n\
                 {marker}Not sent - edit [2 image(s)]\n\n\
                 {marker}edit\nsecond [2 image(s)]\n\n\
                 {marker}[2 image(s)]\n\nreply"
            );
            let steering_ranges: Vec<std::ops::Range<usize>> = text.messages[2..]
                .iter()
                .map(|message| message.lines.clone())
                .collect();
            for width in [8, 40] {
                let body = text.clone().selectable_body(width);
                let (anchor, focus) = body.select_all_positions().unwrap();
                let range = SelectableTextRange { anchor, focus };
                assert_eq!(
                    body.selected_text(range).unwrap().trim_end(),
                    expected_selection
                );
                let indent = " ".repeat(marker_width);
                for range in &steering_ranges {
                    if width == 8 {
                        let first_rows = body.rows_for_exact_line(range.start);
                        if range.len() == 1 {
                            assert!(first_rows.len() > 1, "expected wrapped steering row");
                        }
                        for &row in first_rows.iter().skip(1) {
                            assert!(
                                body.rows[row].text.starts_with(&indent),
                                "{:?}",
                                body.rows[row].text
                            );
                        }
                    }
                    for line in range.start + 1..range.end {
                        for row in body.rows_for_exact_line(line) {
                            assert!(
                                body.rows[row].text.starts_with(&indent),
                                "{:?}",
                                body.rows[row].text
                            );
                        }
                    }
                }
                let height = body.rows.len().max(24) as u16;
                let mut terminal = Terminal::new(TestBackend::new(width as u16, height)).unwrap();
                for selection in [None, Some(range)] {
                    terminal
                        .draw(|frame| {
                            render_selectable_text_body(
                                frame,
                                frame.area(),
                                &body,
                                0,
                                selection,
                                palette,
                            )
                        })
                        .unwrap();
                    let buffer = terminal.backend().buffer();
                    for (y, row) in body.rows.iter().enumerate() {
                        if row.text == "reply" || row.text.is_empty() {
                            assert_ne!(buffer[(width as u16 - 1, y as u16)].bg, bg);
                        } else {
                            assert_eq!(
                                buffer[(0, y as u16)].bg,
                                if selection.is_some() {
                                    palette.selection_bg
                                } else {
                                    bg
                                }
                            );
                            assert_eq!(
                                buffer[(width as u16 - 1, y as u16)].bg,
                                if selection.is_some() && row.display_width == width {
                                    palette.selection_bg
                                } else {
                                    bg
                                }
                            );
                        }
                    }
                }
            }
        }
    }
}
