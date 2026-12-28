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
    let mut item = SteeringSubmission {
        id: uuid::Uuid::new_v4(),
        status: Pending,
        launch: codex_launch_options("provider prompt"),
        original: "edit".into(),
        fallback_turn: None,
        queued_before: 0,
        position: 0,
    };
    for (status, label) in [
        (Pending, "Steering"),
        (Dispatched, "Steering"),
        (Queued, "Queued"),
        (Unconfirmed, "Unconfirmed"),
        (NotSent, "Not sent"),
    ] {
        item.status = status;
        assert_eq!(item.event().body(), format!("{label} - edit"));
    }
    item.status = Accepted;
    item.launch.image_attachments = vec![
        HarnessImageAttachment {
            name: "one.png".into(),
            path: "one.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 4,
        };
        2
    ];
    item.original.clear();
    assert_eq!(item.event().body(), "[2 image(s)]");
    item.original = "edit\n--api-key=abcdefghijk".into();
    assert_eq!(
        item.event().body(),
        "edit\n--api-key=[REDACTED] [2 image(s)]"
    );
    let events = [
        codex_session_prompt_marker_event(1, "abcdefghijk").unwrap(),
        codex_session_answer_marker_event(1, "yes").unwrap(),
        item.event(),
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
        for (icon_mode, marker) in [
            (IconMode::Ascii, "->"),
            (IconMode::Unicode, "↪"),
            (IconMode::Nerd, "↪"),
        ] {
            for width in [8, 40] {
                let text = render_semantic_transcript_with_options(
                    &events,
                    &TranscriptFoldState::default(),
                    palette,
                    SemanticTranscriptRenderOptions {
                        icon_mode,
                        ..Default::default()
                    },
                );
                assert_eq!(text.text.lines[4].spans[0].style.fg, Some(palette.accent));
                let body = text.selectable_body(width);
                let (anchor, focus) = body.select_all_positions().unwrap();
                let range = SelectableTextRange { anchor, focus };
                assert_eq!(
                    body.selected_text(range).unwrap().trim_end(),
                    format!(
                        "> abcdefghijk\n\n> yes\n\n{marker} edit\n--api-key=[REDACTED] [2 image(s)]\n\nreply"
                    )
                );
                let mut terminal = Terminal::new(TestBackend::new(width as u16, 24)).unwrap();
                let bg = user_message_background(palette.composer_bg);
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
