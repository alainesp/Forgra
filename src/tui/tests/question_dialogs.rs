use super::*;

fn show_question(
    app: &mut TuiApp,
    kind: HarnessQuestionKind,
    question: &str,
    choices: &[&str],
) -> TaskKey {
    let (task_key, _) = seed_active_task_tab(app, "test");
    let (tx, _rx) = mpsc::unbounded_channel();
    let options = choices
        .iter()
        .map(|label| UserQuestionOption {
            label: (*label).into(),
            ..Default::default()
        })
        .collect();
    seed_live_harness_question(
        app,
        task_key,
        uuid::Uuid::new_v4(),
        tx,
        HarnessUserQuestion {
            question: question.into(),
            kind,
            options,
        },
    );
    task_key
}

#[test]
fn reopened_acp_question_hides_only_actions_after_recorded_other() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Choose an answer",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let path = pending_question_path(&run, "confirm");
    let mut saved: serde_json::Value = read_json(&path).unwrap();
    saved["question_kind"] = serde_json::json!(HarnessQuestionKind::AcpQuestion { other_index: 2 });
    saved["options"] = serde_json::json!([
        {"label":"Skip","recommended":true}, {"label":"Decline"}, {"label":"Other"},
        {"label":"Skip"}, {"label":"Cancel form"}, {"label":"Decline"}
    ]);
    write_json(&path, &saved).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Cancel form"));
    let dialog = app.pending_user_question_dialog().unwrap();
    assert_eq!(
        dialog
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        ["Skip", "Decline", "Other"]
    );
    assert!(dialog.options[0].recommended);
    assert_eq!(
        app.layout
            .user_question_option_hits
            .iter()
            .map(|hit| hit.option_index)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn workflow_question_uses_available_height_before_scrolling() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        &format!("First line\n\n{}Last line", "More details\n".repeat(14)),
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    for height in [30, 20] {
        let text = render_to_text(&mut app, 100, height);
        assert!(text.contains("First line"));
        assert!(text.contains("Last line"), "{text}");
        assert!(text.contains("Proceed") && !text.contains("PgUp/PgDn"));
        assert!(app.layout.approval_body_hit.is_none());
    }
    let text = render_to_text(&mut app, 100, 12);
    assert!(text.contains("PgUp/PgDn  1–9 of 17"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 12);
    assert!(text.contains("PgUp/PgDn  9–17 of 17") && text.contains("Last line"));
}

#[test]
fn question_wrap_keeps_graphemes_and_trailing_punctuation_visible() {
    for symbol in ["⚠️", "👩‍💻"] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let question = format!("First\nSecond\n{}{symbol}?", "a".repeat(68));
        show_question(
            &mut app,
            HarnessQuestionKind::CodexUpdate,
            &question,
            &["OK"],
        );

        let buffer = render_to_buffer(&mut app, 80, 6);
        let body = app.layout.approval_body_hit.as_ref().expect("four rows");
        assert_eq!(body.wrapped_row_count, 4);
        let area = body.body_area;
        assert_eq!(buffer[(area.x + 68, area.y + 2)].symbol(), symbol);
        app.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let buffer = render_to_buffer(&mut app, 80, 6);
        assert_eq!(buffer[(area.x, area.y + 2)].symbol(), "?");
    }
}

#[test]
fn harness_questions_wrap_oversized_titles_and_show_the_last_line() {
    for kind in [
        HarnessQuestionKind::CodexAppServerUserInput,
        HarnessQuestionKind::CodexAppServerApproval,
        HarnessQuestionKind::AcpForm,
        HarnessQuestionKind::AcpPermission,
        HarnessQuestionKind::AcpQuestion { other_index: 1 },
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        let mut question = format!(
            "Start {} title-end\n{}Final café",
            "界".repeat(36),
            "Context\n".repeat(14)
        );
        let token = kind
            .is_acp()
            .then(|| crate::acp::tag_question_request(&mut question));
        show_question(&mut app, kind, &question, &["Continue", "Other"]);
        let text = render_to_text(&mut app, 80, 30);
        assert!(text.contains("Question"), "{text}");
        assert!(text.contains("Start"));
        assert!(text.contains("title-end") && text.contains("Final café"));
        assert_eq!(text.matches('界').count(), 36);
        assert!(!text.contains("PgUp/PgDn"));
        if let Some(token) = token {
            assert!(!text.contains(&token));
        }
    }
}

#[test]
fn single_line_forms_and_permissions_hide_request_tokens() {
    for kind in [
        HarnessQuestionKind::AcpForm,
        HarnessQuestionKind::AcpPermission,
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        let mut question = String::from("Confirm changes?");
        let token = crate::acp::tag_question_request(&mut question);
        show_question(&mut app, kind, &question, &["OK"]);
        let text = render_to_text(&mut app, 100, 20);
        assert!(text.contains("Confirm changes?"));
        assert!(!text.contains(&token), "{text}");
    }
}

#[test]
fn wide_terminal_expands_only_when_the_normal_width_does_not_fit() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let question = format!("{}Paragraph end", "word ".repeat(260));
    let kind = HarnessQuestionKind::CodexUpdate;
    show_question(&mut app, kind, &question, &["OK"]);
    let text = render_to_text(&mut app, 200, 32);
    assert!(text.contains("Paragraph end"));
    assert_eq!(app.layout.user_question_option_hits[0].area.width, 114);
    assert!(render_to_text(&mut app, 124, 14).contains("PgUp/PgDn"));
    let text = render_to_text(&mut app, 200, 14);
    assert_eq!(app.layout.user_question_option_hits[0].area.width, 190);
    assert!(text.contains("Paragraph end"), "{text}");
    assert!(!text.contains("PgUp/PgDn"));
}

#[test]
fn short_dialog_keeps_selection_and_editor_visible() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    show_question(
        &mut app,
        HarnessQuestionKind::CodexUpdate,
        &"Details\n".repeat(20),
        &["Alpha", "Beta", "Gamma", "Delta", "None of the above"],
    );
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    for index in 0..5 {
        let text = render_to_text(&mut app, 80, 6);
        assert!(text.contains(&format!("> {}.", index + 1)), "{text}");
        let hits = &app.layout.user_question_option_hits;
        assert!(hits.iter().any(|hit| hit.option_index == index));
        if index < 4 {
            key(&mut app, KeyCode::Down);
        }
    }
    key(&mut app, KeyCode::Enter);
    app.handle_user_question_paste("one\ntwo\nlast draft row");
    for height in [12, 10, 7] {
        let text = render_to_text(&mut app, 80, height);
        assert!(text.contains("PgUp/PgDn") && text.contains("> 5."));
        assert!(text.contains("Details (optional)"), "{text}");
        assert!(text.contains("last draft row"), "{text}");
        if height >= 10 {
            assert_eq!(app.layout.user_question_option_hits.len(), 5);
        }
    }
    let body = app.layout.approval_body_hit.as_ref().unwrap().body_area;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.y));
    assert_eq!(approval_body_scroll(&app), 1);
    key(&mut app, KeyCode::Up);
    assert!(render_to_text(&mut app, 80, 6).contains("> 4."));
}

#[test]
fn pages_and_wheel_reach_both_ends_while_editing() {
    for kind in [
        HarnessQuestionKind::CodexAppServerUserInput,
        HarnessQuestionKind::AcpForm,
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let question = format!("Header\nFirst\n{}Last", "Info\n".repeat(22));
        let choices = ["Enter value", "None of the above"];
        show_question(&mut app, kind, &question, &choices);
        let key = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
                .unwrap();
        };
        render_to_text(&mut app, 80, 16);
        let shortcut = if kind.is_acp() { '1' } else { '2' };
        key(&mut app, KeyCode::Char(shortcut));
        app.handle_user_question_paste("answer draft");
        let text = render_to_text(&mut app, 80, 16);
        assert!(text.contains("PgUp/PgDn  1–8 of 24"), "{text}");
        let body = app.layout.approval_body_hit.as_ref().unwrap().body_area;
        app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.bottom()));
        assert_eq!(approval_body_scroll(&app), 0);
        for wheel in [false, true] {
            for down in [true, false] {
                for _ in 0..6 {
                    if wheel {
                        let event = if down {
                            MouseEventKind::ScrollDown
                        } else {
                            MouseEventKind::ScrollUp
                        };
                        app.handle_mouse_event(mouse(event, body.x, body.y));
                    } else {
                        let code = if down {
                            KeyCode::PageDown
                        } else {
                            KeyCode::PageUp
                        };
                        key(&mut app, code);
                    }
                }
                let text = render_to_text(&mut app, 80, 16);
                let (line, range) = if down {
                    ("Last", "17–24 of 24")
                } else {
                    ("First", "1–8 of 24")
                };
                assert!(text.contains(line) && text.contains(range), "{text}");
                assert!(text.contains("answer draft"));
            }
        }
    }
}

#[test]
fn draft_restores_the_same_passage_after_rewrap_edit_and_dismissal() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let paragraph = (0..400)
        .map(|n| format!("café{n:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let task = show_question(
        &mut app,
        HarnessQuestionKind::CodexUpdate,
        &paragraph,
        &["Proceed", "None of the above"],
    );
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    let first_row = |app: &mut TuiApp, width| {
        let buffer = render_to_buffer(app, width, 16);
        let area = app.layout.approval_body_hit.as_ref().unwrap().body_area;
        buffer_row_text(&buffer, area.y, area.x, area.width)
    };
    render_to_text(&mut app, 80, 16);
    key(&mut app, KeyCode::PageDown);
    let original = first_row(&mut app, 80);
    let word = original.split_whitespace().next().unwrap();
    assert_ne!(word, "café000");
    assert!(first_row(&mut app, 110).contains(word));
    key(&mut app, KeyCode::Char('2'));
    app.handle_user_question_paste("saved answer");
    assert!(first_row(&mut app, 65).contains(word));
    assert!(!render_to_text(&mut app, 200, 60).contains("PgUp/PgDn"));
    assert_eq!(first_row(&mut app, 80), original);
    key(&mut app, KeyCode::Esc);
    let owner = TaskCardSelection::Active(task);
    click_dashboard_resume(&mut app, owner, &app_tx, &log_tx);
    assert_eq!(first_row(&mut app, 80), original);
    key(&mut app, KeyCode::Enter);
    assert_eq!(first_row(&mut app, 80), original);
    assert!(render_to_text(&mut app, 80, 16).contains("saved answer"));
}
