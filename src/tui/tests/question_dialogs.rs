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
            explain: None,
            question: question.into(),
            kind,
            options,
            restored_indices: Vec::new(),
        },
    );
    task_key
}

#[test]
fn reopened_acp_question_preserves_recorded_options_and_file() {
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
    saved["question_kind"] = serde_json::json!(HarnessQuestionKind::AcpQuestion {
        other_index: Some(2),
        multi: false
    });
    saved["options"] = serde_json::json!([
        {"label":"Skip","recommended":true}, {"label":"Decline"}, {"label":"Other"},
        {"label":"Skip"}, {"label":"Cancel form"}, {"label":"Decline"}
    ]);
    write_json(&path, &saved).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Question") && text.contains("Choose an answer"),
        "{text}"
    );
    assert!(text.contains("Cancel form"), "{text}");
    let dialog = app.pending_user_question_dialog().unwrap();
    assert_eq!(
        dialog
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        ["Skip", "Decline", "Other", "Skip", "Cancel form", "Decline"]
    );
    assert!(dialog.options[0].recommended);
    assert_eq!(
        app.layout
            .user_question_option_hits
            .iter()
            .map(|hit| hit.option_index)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5]
    );
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn reopened_opencode_question_uses_title_first_text_and_other_actions() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Old prompt",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let path = pending_question_path(&run, "confirm");
    let mut saved: serde_json::Value = read_json(&path).unwrap();
    saved["question_kind"] = serde_json::json!(HarnessQuestionKind::AcpOpenCodeQuestion {
        other_index: Some(2),
        multi: false
    });
    saved["question"] = serde_json::json!("How to read limits\nChoose how limits are reported.");
    saved["options"] = serde_json::json!([
        {"label":"Status bar","recommended":true}, {"label":"Report"}, {"label":"Other"},
        {"label":"Skip"}, {"label":"Cancel form"}, {"label":"Decline"}
    ]);
    write_json(&path, &saved).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("How to read limits"), "{text}");
    assert!(text.contains("Choose how limits are reported."), "{text}");
    assert!(!text.contains("Question"), "{text}");
    assert!(text.contains("Cancel form"), "{text}");
    let dialog = app.pending_user_question_dialog().unwrap();
    assert_eq!(
        dialog.question_kind,
        Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(2),
            multi: false
        })
    );
    assert_eq!(
        dialog
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect::<Vec<_>>(),
        [
            "Status bar",
            "Report",
            "Other",
            "Skip",
            "Cancel form",
            "Decline"
        ]
    );
    assert!(dialog.options[0].recommended);
    assert_eq!(
        app.layout
            .user_question_option_hits
            .iter()
            .map(|hit| hit.option_index)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5]
    );
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn opencode_choice_question_renders_title_body_other_selection_and_explain() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut question =
        "How to read limits\nChoose how limits are reported.\nSecond body line".into();
    let token = crate::acp::tag_question_request(&mut question);
    let mut identity = crate::user_questions::ExplainIdentity::new(false);
    identity.origin = Some((root, Default::default()));
    seed_live_harness_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        tx,
        HarnessUserQuestion {
            explain: Some(identity),
            question,
            kind: HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: Some(2),
                multi: false,
            },
            options: ["Status bar", "Report", "Other"]
                .map(|label| UserQuestionOption {
                    label: label.into(),
                    ..Default::default()
                })
                .to_vec(),
            restored_indices: Vec::new(),
        },
    );
    let text = render_to_text(&mut app, 100, 28);
    assert!(text.contains("How to read limits"), "{text}");
    assert!(text.contains("Choose how limits are reported."), "{text}");
    assert!(text.contains("Second body line"), "{text}");
    assert!(text.contains("[ E Explain ]"), "{text}");
    assert!(!text.contains("Question"), "{text}");
    assert!(!text.contains("(required)"), "{text}");
    assert!(text.contains("Status bar") && text.contains("Report") && text.contains("Other"));
    assert!(text.contains("1. Status bar"));
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    key(&mut app, KeyCode::Char('3'));
    let text = render_to_text(&mut app, 100, 28);
    assert!(text.contains("Your answer"), "{text}");
    app.handle_user_question_paste("custom answer");
    key(&mut app, KeyCode::Enter);
    let answer = rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 2);
    assert_eq!(answer.notes.as_deref(), Some("custom answer"));
    assert_eq!(answer.answer["acpRequest"], token);
}

#[test]
fn opencode_choice_question_shows_progress_custom_draft_and_validation_lines() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    show_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        },
        "First\nQuestion 1 of 2\nFirst description\nCustom answer · draft\nChoose a value allowed by this field.",
        &["Choice", "Other"],
    );
    let text = render_to_text(&mut app, 100, 28);
    assert!(text.contains("First"), "{text}");
    assert!(text.contains("Question 1 of 2"), "{text}");
    assert!(text.contains("First description"), "{text}");
    assert!(text.contains("Custom answer · draft"), "{text}");
    assert!(
        text.contains("Choose a value allowed by this field."),
        "{text}"
    );
    assert!(text.contains("Choice") && text.contains("Other"));
}

#[test]
fn opencode_choice_question_opens_custom_notes_when_other_is_first() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    show_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(0),
            multi: false,
        },
        "Write an answer\nType the missing value.",
        &["Other"],
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Write an answer"), "{text}");
    assert!(text.contains("Type the missing value."), "{text}");
    assert!(text.contains("Your answer"), "{text}");
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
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
    for height in [48, 52] {
        let text = render_to_text(&mut app, 100, height);
        assert!(text.contains("First line"));
        assert!(text.contains("Last line"), "{text}");
        assert!(text.contains("Proceed") && !text.contains("PgUp/PgDn"));
        assert!(app.layout.approval_body_hit.is_none());
    }
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("PgUp/PgDn"));
    assert!(
        app.layout
            .approval_body_hit
            .as_ref()
            .unwrap()
            .viewport_height
            >= 5
    );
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
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        },
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        },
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
        let text = render_to_text(&mut app, 80, 48);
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
    assert_eq!(app.layout.user_question_option_hits[0].area.width, 174);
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
        HarnessQuestionKind::AcpFormQuestion {
            other_index: Some(0),
            multi: false,
        },
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let question = format!("Header\nFirst\n{}Last", "Info\n".repeat(22));
        let choices = ["Other", "None of the above"];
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

#[tokio::test]
async fn explain_panel_preserves_editor_and_scroll_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    let task = show_question(
        &mut app,
        HarnessQuestionKind::CodexAppServerUserInput,
        &format!(
            "Choose a storage strategy for this application\n{}",
            "Details\n".repeat(30)
        ),
        &["First", "Second", "None of the above"],
    );
    let mut identity = crate::user_questions::ExplainIdentity::new(false);
    identity.origin = Some((root, Default::default()));
    let id = identity.id;
    app.active_tasks
        .get_mut(&task)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap()
        .explain = Some(identity);
    let key = |app: &mut TuiApp, code, modifiers| {
        app.handle_user_question_key(KeyEvent::new(code, modifiers), &tx, &log)
            .unwrap()
    };
    let plain = |app: &mut TuiApp, code| key(app, code, KeyModifiers::NONE);
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 100, 26);
    assert!(text.contains("[ E Explain ]"), "{text}");
    let hit = app.explanations[&id].button;
    assert!(hit.y < app.layout.user_question_option_hits[0].area.y);
    assert_eq!(hit.width, 13);
    plain(&mut app, KeyCode::PageDown);
    plain(&mut app, KeyCode::Char('3'));
    for c in ['e', 'E'] {
        plain(&mut app, KeyCode::Char(c));
    }
    plain(&mut app, KeyCode::Left);
    let text = render_to_text(&mut app, 100, 26);
    assert!(
        text.contains("[ Alt+E Explain ]") && !text.contains("Esc dismiss"),
        "{text}"
    );
    let draft = app.user_question_state.as_ref().unwrap().draft.clone();
    assert_eq!(draft.notes.text, "eE");
    let original = app.explanations[&id].button;
    let before = app.layout.user_question_option_hits[0].area;
    key(&mut app, KeyCode::Char('e'), KeyModifiers::ALT);
    let buffer = render_to_buffer(&mut app, 100, 26);
    let cancel = app.explanations[&id].button;
    assert_eq!(cancel.right(), original.right());
    assert_eq!(cancel.y, original.y);
    assert_eq!(before, app.layout.user_question_option_hits[0].area);
    assert_eq!(
        buffer_row_text(&buffer, cancel.y, cancel.x, cancel.width),
        "[ Alt+E Cancel ]"
    );
    assert!(
        buffer[(cancel.x - 2, cancel.y)]
            .modifier
            .contains(Modifier::ITALIC)
    );
    assert_eq!(app.explanations[&id].body.height, 0);
    render_to_text(&mut app, 72, 11);
    assert!(!app.explanations[&id].compact);
    let request = app.explanations[&id].request_id();
    // Hold publication until a second frame has completed.
    assert!(render_to_text(&mut app, 100, 26).contains("Generating explanation"));
    app.handle_tui_message(TuiMessage::Explanation(
        id,
        request,
        super::super::explain::Outcome::Text {
            text: "界 👩‍💻 consequences\n".repeat(35),
            cost: "$0.05".into(),
        },
    ));
    assert!(render_to_text(&mut app, 100, 26).contains("consequences"));
    let hide = app.explanations[&id].button;
    assert_eq!(hide.width, "[ Alt+E Hide ]".len() as u16);
    assert_eq!(hide.right(), cancel.right());
    assert!(render_to_text(&mut app, 100, 26).contains("$0.05 [ Alt+E Hide ]"));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hide.x - 2,
        hide.y,
    ));
    assert!(app.explanations[&id].open);
    plain(&mut app, KeyCode::PageDown);
    let before = app.explanations[&id].offset;
    let body = app.explanations[&id].body;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x, body.y));
    assert!(app.explanations[&id].offset > before);
    let buffer = render_to_buffer(&mut app, 60, 11);
    let header = buffer_row_text(&buffer, app.explanations[&id].button.y, 0, 60);
    assert!(header.contains("Question"), "{header}");
    assert!(header.contains("$0.05 [ Alt+E Hide ]"), "{header}");
    assert!(app.explanations[&id].compact);
    app.handle_user_question_paste("ignored");
    plain(&mut app, KeyCode::Enter);
    plain(&mut app, KeyCode::Char('e'));
    plain(&mut app, KeyCode::Esc);
    assert!(!app.explanations[&id].open);
    key(&mut app, KeyCode::Char('e'), KeyModifiers::ALT);
    app.handle_user_question_paste("before repaint");
    plain(&mut app, KeyCode::Enter);
    assert!(app.pending_user_question_submission.is_none());
    plain(&mut app, KeyCode::Esc);
    assert!(!render_to_text(&mut app, 100, 26).contains("$0.05"));
    let state = app.user_question_state.as_ref().unwrap();
    assert_eq!(state.notes, draft.notes);
    assert_eq!(state.selected_option, draft.selected_option);
    assert_eq!(state.question_position, draft.question_position);
    let button = app.explanations[&id].button;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        button.x,
        button.y,
    ));
    assert!(render_to_text(&mut app, 100, 26).contains("$0.05 [ Alt+E Hide ]"));
    let pending = app.pending_user_question_dialog().unwrap();
    plain(&mut app, KeyCode::Esc);
    plain(&mut app, KeyCode::Esc);
    assert!(app.pending_user_question_dialog().is_none());
    render_to_text(&mut app, 100, 26);
    app.restore_dismissed_user_question(&pending.key);
    render_to_text(&mut app, 100, 26);
    plain(&mut app, KeyCode::Char('E'));
    assert!(render_to_text(&mut app, 100, 26).contains("consequences"));
    plain(&mut app, KeyCode::Up);
    plain(&mut app, KeyCode::Enter);
    assert!(app.pending_user_question_submission.is_some());
    assert!(!app.explanations[&id].open);
    plain(&mut app, KeyCode::Esc);
    assert!(app.pending_user_question_submission.is_none());
}

#[tokio::test]
async fn explain_header_fallback_and_retry_restore_the_original_popup() {
    let (_temp, root) = temp_root();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    let task = show_question(
        &mut app,
        HarnessQuestionKind::CodexAppServerUserInput,
        &format!("Plan \u{754c}\n{}", "Details\n".repeat(40)),
        &["Yes", "No"],
    );
    let mut identity = crate::user_questions::ExplainIdentity::new(false);
    identity.origin = Some((root, Default::default()));
    let id = identity.id;
    app.active_tasks
        .get_mut(&task)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap()
        .explain = Some(identity);
    let press = |app: &mut TuiApp, code| {
        app.handle_user_question_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap()
    };
    let _guard = super::super::guarded_fs::forbid_io();
    for (width, height) in [(100, 30), (42, 11), (30, 11)] {
        render_to_text(&mut app, width, height);
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        let button = app.explanations[&id].button;
        assert_eq!(button.y, popup.y);
        assert_eq!(button.right(), popup.right() - 2);
        press(&mut app, KeyCode::Char('E'));
        let buffer = render_to_buffer(&mut app, width, height);
        assert_eq!(
            app.layout.approval_body_hit.as_ref().unwrap().dialog_area,
            popup
        );
        let cancel = app.explanations[&id].button;
        let status = buffer_row_text(&buffer, popup.y, popup.x, popup.width);
        match width {
            100 => assert!(status.contains("Generating explanation"), "{status}"),
            42 => assert!(status.contains("Generating\u{2026}"), "{status}"),
            _ => {
                let icon = &buffer[(cancel.x - 2, popup.y)];
                assert!(["-", "/", "|", "\\"].contains(&icon.symbol()), "{status}");
                assert!(icon.modifier.contains(Modifier::ITALIC));
            }
        }
        press(&mut app, KeyCode::PageDown);
        assert!(app.user_question_state.as_ref().unwrap().question_position > (0, 0));
        press(&mut app, KeyCode::Esc);
        assert!(!app.explanations[&id].open);
    }
    for outcome in [
        super::super::explain::Outcome::Unavailable,
        super::super::explain::Outcome::TimedOut,
    ] {
        press(&mut app, KeyCode::Char('E'));
        let request = app.explanations[&id].request_id();
        app.handle_tui_message(TuiMessage::Explanation(id, request, outcome));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let header = buffer_row_text(&buffer, app.explanations[&id].button.y, 0, 100);
        assert!(header.contains("[ E Retry"), "{header}");
        assert!(!header.contains('$'), "{header}");
        assert_eq!(app.explanations[&id].body.height, 10);
        press(&mut app, KeyCode::Char('E'));
        render_to_text(&mut app, 100, 30);
        assert!(app.explanations[&id].loading());
        assert_eq!(app.explanations[&id].body.height, 0);
        press(&mut app, KeyCode::Esc);
    }
    press(&mut app, KeyCode::Char('E'));
    let stale = app.explanations[&id].request_id();
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('E'));
    let request = app.explanations[&id].request_id();
    let success = |cost: &str| super::super::explain::Outcome::Text {
        text: "Explanation".into(),
        cost: cost.into(),
    };
    app.handle_tui_message(TuiMessage::Explanation(id, stale, success("$9.99")));
    assert!(!render_to_text(&mut app, 100, 30).contains("$9.99"));
    assert!(app.explanations[&id].loading());
    app.handle_tui_message(TuiMessage::Explanation(id, request, success("~<$0.01+")));
    for width in [100, 26, 100] {
        let buffer = render_to_buffer(&mut app, width, 11);
        let button = app.explanations[&id].button;
        let header = buffer_row_text(&buffer, button.y, 0, width);
        assert!(header.contains("[ E Hide ]"), "{header}");
        if width == 26 {
            assert!(!header.contains('$'), "{header}");
        } else {
            assert!(header.contains("~<$0.01+ [ E Hide ]"), "{header}");
        }
    }
}

#[test]
fn explain_saved_questions_require_safe_provider_metadata() {
    for kind in [
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        },
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        },
        HarnessQuestionKind::CodexAppServerUserInput,
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "ask",
            "confirm",
            "Choose",
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH,
        );
        let path = pending_question_path(&run, "confirm");
        let mut saved: serde_json::Value = read_json(&path).unwrap();
        saved["question_kind"] = json!(kind);
        write_json(&path, &saved).unwrap();
        assert!(
            TuiApp::prepare_question_dialog(&run, "confirm", None)
                .unwrap()
                .explain_id()
                .is_none()
        );
        let mut identity = crate::user_questions::ExplainIdentity::new(false);
        identity.origin = Some((root.clone(), Default::default()));
        for secret in [false, true] {
            identity.secret = secret;
            saved["explain"] = json!(identity);
            write_json(&path, &saved).unwrap();
            let q = TuiApp::prepare_question_dialog(&run, "confirm", None).unwrap();
            assert_eq!(q.explain_id(), (!secret).then_some(identity.id));
        }
    }
}

fn show_live_acp_question(
    app: &mut TuiApp,
    kind: HarnessQuestionKind,
    prompt: &str,
    choices: &[&str],
) -> (TaskKey, String, mpsc::UnboundedReceiver<HarnessLiveAnswer>) {
    let (task_key, _) = seed_active_task_tab(app, "test");
    let (answer_tx, answer_rx) = mpsc::unbounded_channel();
    let mut question = prompt.to_owned();
    let token = crate::acp::tag_question_request(&mut question);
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
        answer_tx,
        HarnessUserQuestion {
            explain: None,
            question,
            kind,
            options,
            restored_indices: Vec::new(),
        },
    );
    (task_key, token, answer_rx)
}

fn open_acp_chat(app: &mut TuiApp, root: &Utf8Path, harness: InteractiveHarness) -> u64 {
    clear_startup_tab(app);
    let mut tab = codex_session_stub("ACP chat");
    tab.harness = harness;
    tab.cwd = root.to_owned();
    tab.state_dir = root.to_owned();
    tab.markdown_log_path = root.join("chat.md");
    tab.jsonl_log_path = root.join("chat.jsonl");
    app.push_tab(MainTabKind::CodexSession(Box::new(tab)))
}

fn show_chat_acp_question(
    app: &mut TuiApp,
    tab_id: u64,
    prompt: &str,
    choices: &[&str],
) -> (String, mpsc::UnboundedReceiver<HarnessLiveAnswer>) {
    let mut question = prompt.to_owned();
    let token = crate::acp::tag_question_request(&mut question);
    let (answer_sender, answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question,
            options: choices
                .iter()
                .map(|label| UserQuestionOption {
                    label: (*label).into(),
                    ..Default::default()
                })
                .collect(),
            kind: HarnessQuestionKind::AcpQuestion {
                other_index: Some(choices.len() - 1),
                multi: false,
            },
            answer_sender,
        },
    );
    (token, answer_receiver)
}

#[test]
fn live_acp_question_non_default_digit_choice_holds_visible_selection_before_sending() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Choose an ACP option?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answers.try_recv().is_err());
    let pending = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed ACP answer");
    assert_eq!(pending.acp_request_token.as_deref(), Some(token.as_str()));
    let deadline = pending.deadline;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> 2."), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    assert!(answers.try_recv().is_err());
    assert!(
        !app.service_pending_user_question_submission(
            deadline - Duration::from_millis(1),
            &app_tx,
            &log_tx,
        )
        .unwrap()
    );
    assert!(answers.try_recv().is_err());

    assert!(
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Second");
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(answers.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_none());
    assert!(app.pending_user_question_submission.is_none());
}

#[test]
fn live_acp_question_non_default_mouse_choice_holds_before_sending() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Choose an ACP option?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);
    let second = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("non-default option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            second.area.x,
            second.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answers.try_recv().is_err());
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed ACP mouse answer")
        .deadline;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> 2."), "{text}");
    let first = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 0)
        .cloned()
        .expect("default option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            first.area.x,
            first.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    assert!(answers.try_recv().is_err());

    app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
        .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Second");
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(answers.try_recv().is_err());
}

#[test]
fn live_acp_question_default_choice_submits_immediately() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Choose an ACP option?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_user_question_submission.is_none());
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "First");
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn acp_permission_and_form_action_non_default_choices_submit_immediately() {
    for (kind, choices) in [
        (
            HarnessQuestionKind::AcpPermission,
            ["Allow once", "Deny"].as_slice(),
        ),
        (
            HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(2),
                multi: false,
            },
            ["First", "Second", "Other"].as_slice(),
        ),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let (_task_key, token, mut answers) =
            show_live_acp_question(&mut app, kind, "Confirm this action?", choices);
        let _ = render_to_text(&mut app, 100, 30);

        app.handle_key(
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        assert!(app.pending_user_question_submission.is_none());
        let answer = answers.try_recv().unwrap();
        assert_eq!(answer.selected_index, 1);
        assert_eq!(answer.answer["answer"], choices[1]);
        assert_eq!(answer.answer["acpRequest"], token);
        assert!(app.pending_user_question_dialog().is_none());
    }
}

#[test]
fn acp_chat_question_escape_during_hold_cancels_without_sending() {
    for harness in [
        InteractiveHarness::Antigravity,
        InteractiveHarness::OpenCode,
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        let tab_id = open_acp_chat(&mut app, &root, harness);
        let (token, mut answers) = show_chat_acp_question(
            &mut app,
            tab_id,
            "Choose an ACP option?",
            &["First", "Second", "Other"],
        );
        let _ = render_to_text(&mut app, 100, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let pending = app
            .pending_user_question_submission
            .as_ref()
            .expect("delayed ACP chat answer");
        assert_eq!(pending.acp_request_token.as_deref(), Some(token.as_str()));
        let deadline = pending.deadline;

        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_submission.is_none());
        assert!(app.pending_user_question_dialog().is_some());
        assert!(
            !app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
                .unwrap()
        );
        assert!(answers.try_recv().is_err());

        app.handle_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(
            app.user_question_state
                .as_ref()
                .map(|state| state.selected_option),
            Some(0)
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_none());
        assert!(answers.try_recv().is_err());
    }
}

#[test]
fn acp_chat_question_hidden_during_hold_cancels_without_sending() {
    for harness in [
        InteractiveHarness::Antigravity,
        InteractiveHarness::OpenCode,
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        let dashboard_id = app.active_pane_tab_id().expect("dashboard tab");
        let mut tab = codex_session_stub("ACP chat");
        tab.harness = harness;
        tab.cwd = root.clone();
        tab.state_dir = root.clone();
        tab.markdown_log_path = root.join("chat.md");
        tab.jsonl_log_path = root.join("chat.jsonl");
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
        let (token, mut answers) = show_chat_acp_question(
            &mut app,
            tab_id,
            "Choose an ACP option?",
            &["First", "Second", "Other"],
        );
        let _ = render_to_text(&mut app, 100, 24);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let pending = app
            .pending_user_question_submission
            .as_ref()
            .expect("delayed ACP chat answer");
        assert_eq!(pending.acp_request_token.as_deref(), Some(token.as_str()));
        let deadline = pending.deadline;

        app.activate_tab_by_id(dashboard_id);
        assert!(
            app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
                .unwrap()
        );
        assert!(app.pending_user_question_submission.is_none());
        assert!(answers.try_recv().is_err());
    }
}

#[test]
fn acp_live_question_replaced_during_hold_does_not_answer_replacement() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Original ACP question?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed ACP answer")
        .deadline;

    let mut replacement = "Replacement ACP question?".to_owned();
    let replacement_token = crate::acp::tag_question_request(&mut replacement);
    assert_ne!(token, replacement_token);
    let pending_question = app
        .active_tasks
        .get_mut(&task_key)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap();
    pending_question.question = replacement;
    pending_question.options = ["First", "Second", "Other"]
        .map(|label| UserQuestionOption {
            label: label.into(),
            ..Default::default()
        })
        .to_vec();

    assert!(
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    assert!(app.pending_user_question_submission.is_none());
    assert!(answers.try_recv().is_err());
    let dialog = app
        .pending_user_question_dialog()
        .expect("replacement ACP dialog");
    assert_eq!(dialog.acp_request_token(), Some(replacement_token.as_str()));
}

#[test]
fn acp_live_question_dismissal_during_hold_does_not_answer_queued_replacement() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Original ACP question?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed ACP answer")
        .deadline;

    let mut replacement = "Queued replacement?".to_owned();
    let replacement_token = crate::acp::tag_question_request(&mut replacement);
    assert_ne!(token, replacement_token);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".into(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: replacement,
                    options: ["First", "Second", "Other"]
                        .map(|label| UserQuestionOption {
                            label: label.into(),
                            ..Default::default()
                        })
                        .to_vec(),
                    kind: HarnessQuestionKind::AcpQuestion {
                        other_index: Some(2),
                        multi: false,
                    },
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_submission.is_none());
    assert!(
        !app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    assert!(answers.try_recv().is_err());
    let dialog = app
        .pending_user_question_dialog()
        .expect("queued replacement dialog");
    assert_eq!(dialog.acp_request_token(), Some(replacement_token.as_str()));

    let _ = render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "First");
    assert_eq!(answer.answer["acpRequest"], replacement_token);
}

#[test]
fn persisted_workflow_acp_question_records_encoded_selection_only_after_deadline() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "persisted ACP question",
        "ask",
        "Choose an option.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let task_id = run.metadata.id;
    let store = ArtifactStore::find_from(&root, task_id).unwrap();
    let step = Step::ask_user::<serde_json::Value>("ask", "Choose an option.", Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step])
        .final_step("ask")
        .build()
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(graph);
    store.replace_metadata(&metadata).unwrap();
    let mut question = "Choose an ACP option?".to_owned();
    let token = crate::acp::tag_question_request(&mut question);
    store
        .write_question(
            "ask",
            &json!({
                "task_id": metadata.id,
                "step_id": "ask",
                "question": question,
                "presentation": UserQuestionPresentation::Question,
                "question_kind": json!(HarnessQuestionKind::AcpQuestion { other_index: Some(2), multi: false }),
                "options": [
                    {"label": "Proceed", "description": "", "recommended": true},
                    {"label": "Wait", "description": "", "recommended": false},
                    {"label": "Other", "description": "", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    write_json(
        crate::harness_adapters::AcpRecovery::path(&store, "ask"),
        &json!({
            "step": "ask",
            "session": "session",
            "workspace": root.as_str(),
            "question": question,
            "consumed": false,
            "completed": false
        }),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let _ = render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(store.step_user_answers("ask").unwrap().is_empty());
    let pending = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed persisted ACP answer");
    assert_eq!(pending.acp_request_token.as_deref(), Some(token.as_str()));
    let deadline = pending.deadline;
    assert!(
        !app.service_pending_user_question_submission(
            deadline - Duration::from_millis(1),
            &app_tx,
            &log_tx,
        )
        .unwrap()
    );
    assert!(store.step_user_answers("ask").unwrap().is_empty());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );

    assert!(
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    assert!(app.pending_user_question_submission.is_none());
    assert!(app.pending_user_question_dialog().is_none());
    let answers = store.step_user_answers("ask").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].answer,
        json!([
            "forgra/acp-selection",
            {
                "index": 2,
                "answer": "Wait",
                "description": "",
                "acpRequest": token
            }
        ])
    );
    assert!(
        app.active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
    );
}

#[test]
fn acp_question_other_choice_opens_notes_editor_immediately() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: false,
        },
        "Choose an ACP option?",
        &["First", "Second", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_submission.is_none());
    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.editing_notes);
    assert_eq!(state.selected_option, 2);
    assert!(answers.try_recv().is_err());

    app.handle_user_question_paste("custom");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 2);
    assert_eq!(answer.notes.as_deref(), Some("custom"));
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(app.pending_user_question_submission.is_none());
}

#[test]
fn explain_chat_repeated_questions_replace_identity() {
    for harness in [InteractiveHarness::Codex, InteractiveHarness::Antigravity] {
        let (_temp, root) = temp_root();
        let paths = codex_session_log_paths(&root).unwrap();
        let (mut app, tx, log) = test_app_with_channels(root);
        clear_startup_tab(&mut app);
        let mut chat = codex_session_stub("Question");
        chat.markdown_log_path = paths.markdown;
        chat.jsonl_log_path = paths.jsonl;
        chat.harness = harness;
        let tab = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
        for _ in 0..2 {
            let identity = crate::user_questions::ExplainIdentity::new(false);
            let id = identity.id;
            let (answer_sender, _rx) = mpsc::unbounded_channel();
            app.handle_codex_session_event(
                tab,
                CodexSessionEvent::UserQuestion {
                    restored_indices: vec![],
                    explain: Some(identity),
                    question: "Choose".into(),
                    kind: if harness == InteractiveHarness::Codex {
                        HarnessQuestionKind::CodexAppServerUserInput
                    } else {
                        HarnessQuestionKind::AcpQuestion {
                            other_index: Some(1),
                            multi: false,
                        }
                    },
                    options: ["Continue", "Wait"]
                        .map(|label| UserQuestionOption {
                            label: label.into(),
                            ..Default::default()
                        })
                        .to_vec(),
                    answer_sender,
                },
            );
            assert!(render_to_text(&mut app, 100, 24).contains("[ E Explain ]"));
            assert_eq!(app.explanations.len(), 1);
            assert!(app.explanations.contains_key(&id));
            if harness == InteractiveHarness::Codex {
                for code in [KeyCode::Down, KeyCode::Enter, KeyCode::Esc] {
                    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
                        .unwrap();
                    assert_eq!(
                        app.pending_user_question_submission.is_some(),
                        code == KeyCode::Enter
                    );
                }
                assert!(app.pending_user_question_dialog().is_some());
            }
        }
    }
}

#[test]
fn question_exchange_stop_closes_pending_acp_once() {
    for harness in [
        InteractiveHarness::Antigravity,
        InteractiveHarness::OpenCode,
    ] {
        let (_temp, root) = temp_root();
        let paths = codex_session_log_paths(&root).unwrap();
        let mut app = test_app(root);
        let mut chat = codex_session_stub("Question");
        chat.harness = harness;
        chat.markdown_log_path = paths.markdown.clone();
        chat.jsonl_log_path = paths.jsonl;
        let tab = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
        let (answer_sender, _rx) = mpsc::unbounded_channel();
        app.handle_codex_session_event(
            tab,
            CodexSessionEvent::UserQuestion {
                restored_indices: vec![],
                explain: Some(crate::user_questions::ExplainIdentity::new(false)),
                question: "Choose".into(),
                kind: HarnessQuestionKind::AcpQuestion {
                    other_index: None,
                    multi: false,
                },
                options: vec![],
                answer_sender,
            },
        );
        app.stop_codex_session_turn(tab);
        app.handle_codex_session_event(tab, CodexSessionEvent::Stopped);
        let log = fs::read_to_string(paths.markdown).unwrap();
        assert_eq!(log.matches("> *No answer recorded*").count(), 1);
    }
}

#[test]
fn acp_multiselect_space_and_enter_toggle_and_confirm_checked_indices() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(2),
            multi: true,
        },
        "Select colors",
        &["Red", "Green", "Other"],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Space toggles · Enter confirms"), "{text}");
    assert!(
        text.contains("[ ] Red") && text.contains("[ ] Green"),
        "{text}"
    );
    assert!(!text.contains("Confirm selection"), "{text}");
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };

    key(&mut app, KeyCode::Enter);
    assert!(answers.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_some());

    key(&mut app, KeyCode::Char(' '));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("[x] Red") && text.contains("[ ] Green"),
        "{text}"
    );
    assert!(answers.try_recv().is_err());

    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("[x] Red") && text.contains("[x] Green"),
        "{text}"
    );
    assert!(answers.try_recv().is_err());

    key(&mut app, KeyCode::Enter);
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_indices, vec![0, 1]);
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["indices"], json!([1, 2]));
    assert_eq!(answer.answer["answers"], json!(["Red", "Green"]));
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(answer.notes.is_none());
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn acp_multiselect_mouse_toggles_and_other_commits_custom_with_checked_choices() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(2),
            multi: true,
        },
        "Select colors",
        &["Red", "Green", "Other"],
    );
    render_to_text(&mut app, 100, 30);
    let green = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("green hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            green.area.x,
            green.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(answers.try_recv().is_err());
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("[x] Green"), "{text}");
    let other = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 2)
        .cloned()
        .expect("other hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            other.area.x,
            other.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
    app.handle_user_question_paste("custom");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_indices, vec![1]);
    assert_eq!(answer.notes.as_deref(), Some("custom"));
    assert_eq!(answer.answer["indices"], json!([2]));
    assert_eq!(answer.answer["answers"], json!(["Green"]));
    assert_eq!(answer.answer["notes"], "custom");
    assert_eq!(answer.answer["acpRequest"], token);
}

#[test]
fn acp_single_select_keeps_number_and_enter_behavior_and_real_action_labels() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpQuestion {
            other_index: None,
            multi: false,
        },
        "Choose an action",
        &["Skip", "Cancel form", "Submit"],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Skip") && text.contains("Cancel form") && text.contains("Submit"));
    assert!(!text.contains("[ ]"), "{text}");
    assert!(!text.contains("Space toggles"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let deadline = app
        .pending_user_question_submission_deadline()
        .expect("held selection");
    app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
        .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Cancel form");
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(answer.selected_indices.is_empty());
}

#[test]
fn acp_multiselect_escape_hides_dialog_without_responding_and_preserves_request() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(2),
            multi: true,
        },
        "Select colors",
        &["Red", "Green", "Other"],
    );
    let _ = render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    assert!(answers.try_recv().is_err());
    assert_eq!(
        app.active_tasks
            .values()
            .find_map(|active| active.pending_live_question.as_ref())
            .and_then(|question| crate::acp::question_request_token(&question.question)),
        Some(token.as_str())
    );
    let dialog = app
        .active_tasks
        .values()
        .find_map(|active| active.pending_live_question.as_ref())
        .map(|question| question.question.clone())
        .expect("pending question preserved");
    assert!(dialog.contains("Select colors"));
}

#[test]
fn acp_multiselect_rendering_and_checks_do_not_touch_disk() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (_task_key, _token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(2),
            multi: true,
        },
        "Select colors",
        &["Red", "Green", "Other"],
    );
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Space toggles · Enter confirms"), "{text}");
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("[x] Red") && text.contains("[x] Green"),
        "{text}"
    );
    assert!(answers.try_recv().is_err());
}

#[test]
fn acp_restored_draft_selection_initializes_tui_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut question = "Select colors".to_owned();
    let _ = crate::acp::tag_question_request(&mut question);
    seed_live_harness_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        tx,
        HarnessUserQuestion {
            explain: None,
            question,
            kind: HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: Some(2),
                multi: true,
            },
            options: ["Red", "Green", "Other"]
                .map(|label| UserQuestionOption {
                    label: label.into(),
                    ..Default::default()
                })
                .to_vec(),
            restored_indices: vec![0, 1],
        },
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("[x] Red") && text.contains("[x] Green"),
        "{text}"
    );
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .checked_options
            .contains(&0)
    );
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .checked_options
            .contains(&1)
    );
    let _ = (app_tx, log_tx);
}

#[test]
fn acp_restored_single_choice_selects_previous_option() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut question = "Choose one".to_owned();
    let _ = crate::acp::tag_question_request(&mut question);
    seed_live_harness_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        tx,
        HarnessUserQuestion {
            explain: None,
            question,
            kind: HarnessQuestionKind::AcpOpenCodeQuestion {
                other_index: None,
                multi: false,
            },
            options: ["First", "Second"]
                .map(|label| UserQuestionOption {
                    label: label.into(),
                    ..Default::default()
                })
                .to_vec(),
            restored_indices: vec![1],
        },
    );
    let text = render_to_text(&mut app, 100, 30);
    let state = app.user_question_state.as_ref().unwrap();
    assert_eq!(state.selected_option, 1);
    assert!(state.checked_options.is_empty());
    assert!(text.contains("> 2. Second"), "{text}");
    let _ = (app_tx, log_tx);
}

#[test]
fn acp_short_multiselect_keeps_options_above_footer_hint() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let _ = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(5),
            multi: true,
        },
        "Select one",
        &["One", "Two", "Three", "Four", "Five", "Other"],
    );
    let _ = render_to_text(&mut app, 80, 8);
    for _ in 0..4 {
        app.handle_key(
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let text = render_to_text(&mut app, 80, 8);
    let hint_rows = text
        .lines()
        .filter(|line| line.contains("Space toggles · Enter confirms"))
        .count();
    assert_eq!(hint_rows, 1, "{text}");
    let hint_row = text
        .lines()
        .position(|line| line.contains("Space toggles · Enter confirms"))
        .unwrap();
    for hit in &app.layout.user_question_option_hits {
        let top = hit.area.y as usize;
        let bottom = top + hit.area.height as usize;
        assert!(
            !(top..bottom).contains(&hint_row),
            "option row overlaps hint: {:?} at {hint_row}\n{text}",
            hit.area
        );
    }
    assert!(text.contains("Five"), "{text}");
}

#[test]
fn persisted_acp_multiselect_answer_uses_additive_indices_shape() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "persisted ACP multi question",
        "ask",
        "Choose options.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let task_id = run.metadata.id;
    let store = ArtifactStore::find_from(&root, task_id).unwrap();
    let step = Step::ask_user::<serde_json::Value>("ask", "Choose options.", Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step])
        .final_step("ask")
        .build()
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(graph);
    store.replace_metadata(&metadata).unwrap();
    let mut question = "Choose ACP options?".to_owned();
    let token = crate::acp::tag_question_request(&mut question);
    store
        .write_question(
            "ask",
            &json!({
                "task_id": metadata.id,
                "step_id": "ask",
                "question": question,
                "presentation": UserQuestionPresentation::Question,
                "question_kind": json!(HarnessQuestionKind::AcpOpenCodeQuestion {
                    other_index: Some(2),
                    multi: true,
                }),
                "options": [
                    {"label": "A", "description": "", "recommended": false},
                    {"label": "B", "description": "", "recommended": false},
                    {"label": "Other", "description": "", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    write_json(
        crate::harness_adapters::AcpRecovery::path(&store, "ask"),
        &json!({
            "step": "ask",
            "session": "session",
            "workspace": root.as_str(),
            "question": question,
            "consumed": false,
            "completed": false
        }),
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    let _ = render_to_text(&mut app, 100, 30);
    for code in [
        KeyCode::Char(' '),
        KeyCode::Down,
        KeyCode::Char(' '),
        KeyCode::Enter,
    ] {
        app.handle_user_question_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    }
    let answers = store.step_user_answers("ask").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].answer,
        json!([
            "forgra/acp-selection",
            {
                "index": 1,
                "answer": "A",
                "description": "",
                "indices": [1, 2],
                "answers": ["A", "B"],
                "acpRequest": token
            }
        ])
    );
}

#[test]
fn legacy_acp_form_submit_opens_notes_and_accepts_json() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "legacy ACP form",
        "ask",
        "Supply the form as JSON.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let task_id = run.metadata.id;
    let store = ArtifactStore::find_from(&root, task_id).unwrap();
    let step =
        Step::ask_user::<serde_json::Value>("ask", "Supply the form as JSON.", Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step])
        .final_step("ask")
        .build()
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(graph);
    store.replace_metadata(&metadata).unwrap();
    let question = "Supply the form as JSON.".to_owned();
    store
        .write_question(
            "ask",
            &json!({
                "task_id": metadata.id,
                "step_id": "ask",
                "question": question,
                "presentation": UserQuestionPresentation::Question,
                "question_kind": json!(HarnessQuestionKind::AcpForm),
                "options": [
                    {"label": "Submit form", "description": "Enter a JSON object in the notes", "recommended": false},
                    {"label": "Decline", "description": "Decline the form", "recommended": false},
                    {"label": "Cancel", "description": "Dismiss the request", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    write_json(
        crate::harness_adapters::AcpRecovery::path(&store, "ask"),
        &json!({
            "step": "ask",
            "session": "session",
            "workspace": root.as_str(),
            "question": question,
            "form": {
                "type": "object",
                "properties": {"note": {"type": "string"}},
                "required": ["note"]
            },
            "consumed": false,
            "completed": false
        }),
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    let _ = render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
    assert!(store.step_user_answers("ask").unwrap().is_empty());
    app.handle_user_question_paste(r#"{"note":"hello"}"#);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answers = store.step_user_answers("ask").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0].answer,
        json!({"action": "accept", "content": {"note": "hello"}})
    );
}

#[test]
fn acp_permission_dialog_shows_title_and_expands_json_for_both_providers() {
    for (heading, child) in [
        ("OpenCode child build requests permission", true),
        ("Antigravity requests permission", false),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let raw = serde_json::to_string_pretty(&json!({
            "title": "Run the focused tests",
            "kind": "execute",
            "rawInput": {"command": "cargo test --lib"},
        }))
        .unwrap();
        let prompt = format!("{heading}\n{raw}");
        let (_task_key, token, mut answers) = show_live_acp_question(
            &mut app,
            HarnessQuestionKind::AcpPermission,
            &prompt,
            &["Allow once", "Deny"],
        );
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains(heading), "{text}");
        assert!(text.contains("Run the focused tests"), "{text}");
        assert!(!text.contains("rawInput"), "{text}");
        assert!(text.contains("[ D Details ]"), "{text}");
        assert!(!text.contains(&token), "{text}");
        if child {
            assert!(text.contains("child build"), "{text}");
        }
        assert!(app.layout.details_toggle_hit.is_some());
        assert_eq!(
            app.layout
                .user_question_option_hits
                .iter()
                .map(|hit| hit.option_index)
                .collect::<Vec<_>>(),
            [0, 1]
        );

        app.handle_key(
            KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains("Run the focused tests"), "{text}");
        assert!(text.contains("Details"), "{text}");
        assert!(text.contains("rawInput"), "{text}");
        assert!(text.contains("cargo test --lib"), "{text}");
        assert!(text.contains("[ D Hide ]"), "{text}");
        assert!(
            text.contains("1. Allow once") && text.contains("2. Deny"),
            "{text}"
        );
        assert!(!text.contains(&token), "{text}");
        assert_eq!(render_to_text(&mut app, 100, 30), text);
        assert!(answers.try_recv().is_err());

        app.handle_key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let text = render_to_text(&mut app, 100, 30);
        assert!(!text.contains("rawInput"), "{text}");
        assert!(text.contains("[ D Details ]"), "{text}");
        assert!(answers.try_recv().is_err());
    }
}

#[test]
fn acp_permission_without_usable_title_keeps_json_body_and_hides_toggle() {
    for body in [
        "{\"kind\":\"execute\"}",
        "{\"title\":\"   \"}",
        "{\"title\":42}",
        "[]",
        "not json",
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let prompt = format!("Antigravity requests permission\n{body}");
        show_live_acp_question(
            &mut app,
            HarnessQuestionKind::AcpPermission,
            &prompt,
            &["Allow once", "Deny"],
        );
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains(body), "{text}");
        assert!(!text.contains("[ D Details ]"), "{text}");
        assert!(app.layout.details_toggle_hit.is_none());
        app.handle_key(
            KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains(body), "{text}");
        assert!(!text.contains("[ D Hide ]"), "{text}");
        assert!(app.layout.details_toggle_hit.is_none());
    }
}

#[test]
fn acp_permission_details_toggle_mouse_and_pending_lock() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let raw = serde_json::to_string_pretty(&json!({
        "title": "Inspect command",
        "rawInput": {"command": "cargo test"},
    }))
    .unwrap();
    let prompt = format!("OpenCode requests permission\n{raw}");
    let (_task_key, _token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpPermission,
        &prompt,
        &["Allow once", "Deny"],
    );
    render_to_text(&mut app, 100, 30);
    let toggle = app.layout.details_toggle_hit.as_ref().unwrap().area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), toggle.x, toggle.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.user_question_state.as_ref().unwrap().details_expanded);
    assert_eq!(app.user_question_state.as_ref().unwrap().selected_option, 0);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .notes
            .text
            .is_empty()
    );
    assert!(app.pending_user_question_submission.is_none());
    assert!(answers.try_recv().is_err());
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("rawInput") && text.contains("[ D Hide ]"),
        "{text}"
    );

    let toggle = app.layout.details_toggle_hit.as_ref().unwrap().area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), toggle.x, toggle.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 100, 30);
    assert!(!app.user_question_state.as_ref().unwrap().details_expanded);
    assert!(answers.try_recv().is_err());

    let question = app.pending_user_question_dialog().unwrap();
    app.pending_user_question_submission = Some(PendingUserQuestionSubmission {
        question_id: None,
        key: question.key.clone(),
        acp_request_token: question.acp_request_token().map(str::to_owned),
        selected_option: 0,
        deadline: Instant::now() + Duration::from_secs(5),
    });
    render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!app.user_question_state.as_ref().unwrap().details_expanded);
    let toggle = app.layout.details_toggle_hit.as_ref().unwrap().area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), toggle.x, toggle.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!app.user_question_state.as_ref().unwrap().details_expanded);
    assert_eq!(app.user_question_state.as_ref().unwrap().selected_option, 0);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .notes
            .text
            .is_empty()
    );
    assert!(answers.try_recv().is_err());
}

#[test]
fn acp_permission_details_toggle_preserves_selected_answer_and_token() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let raw = serde_json::to_string_pretty(&json!({
        "title": "Write file",
        "rawInput": {"path": "src/lib.rs"},
    }))
    .unwrap();
    let prompt = format!("Antigravity requests permission\n{raw}");
    let (_task_key, token, mut answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpPermission,
        &prompt,
        &["Allow once", "Deny"],
    );
    render_to_text(&mut app, 100, 30);
    for code in [KeyCode::Char('d'), KeyCode::Down, KeyCode::Char('d')] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    }
    assert_eq!(app.user_question_state.as_ref().unwrap().selected_option, 1);
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("rawInput"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answers.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Deny");
    assert_eq!(answer.answer["acpRequest"], token);
}

#[test]
fn acp_permission_expanded_details_scrolls_and_resets_collapse_and_resize() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let raw = serde_json::to_string_pretty(&json!({
        "title": "Run long tool",
        "kind": "execute",
        "rawInput": {
            "lines": (0..40).map(|index| format!("input-{index:02}")).collect::<Vec<_>>(),
        },
    }))
    .unwrap();
    let prompt = format!("OpenCode requests permission\n{raw}");
    show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpPermission,
        &prompt,
        &["Allow once", "Deny"],
    );
    render_to_text(&mut app, 90, 16);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 90, 16);
    assert!(text.contains("PgUp/PgDn"), "{text}");
    assert!(text.contains("Details"), "{text}");
    assert!(
        text.contains("Allow once") && text.contains("Deny"),
        "{text}"
    );
    assert!(!text.contains("input-39"), "{text}");
    let hit = app.layout.approval_body_hit.as_ref().unwrap().clone();
    assert!(hit.max_scroll > 0);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, hit.body_area.x, hit.body_area.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 90, 16);
    assert!(approval_body_scroll(&app) > 0);

    let mut reached_end = false;
    for _ in 0..10 {
        app.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let text = render_to_text(&mut app, 90, 16);
        if text.contains("input-39") {
            reached_end = true;
            assert!(text.contains("Allow once"), "{text}");
            break;
        }
    }
    assert!(reached_end);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 90, 16);
    assert!(!text.contains("input-39"), "{text}");
    assert!(text.contains("[ D Details ]"), "{text}");
    assert_eq!(approval_body_scroll(&app), 0);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 60, 12);
    assert!(text.contains("PgUp/PgDn"), "{text}");
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Allow once"), "{text}");
    if let Some(hit) = app.layout.approval_body_hit.as_ref() {
        assert!(approval_body_scroll(&app) <= hit.max_scroll);
    }
}

#[test]
fn acp_permission_details_reset_only_when_request_replaced_or_dismissed() {
    use crate::tui::tests::click_dashboard_resume;
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let raw = serde_json::to_string_pretty(&json!({
        "title": "First permission",
        "rawInput": {"command": "first"},
    }))
    .unwrap();
    let prompt = format!("OpenCode requests permission\n{raw}");
    let (task_key, _token, _answers) = show_live_acp_question(
        &mut app,
        HarnessQuestionKind::AcpPermission,
        &prompt,
        &["Allow once", "Deny"],
    );
    render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(render_to_text(&mut app, 100, 30).contains("first"));
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    click_dashboard_resume(
        &mut app,
        TaskCardSelection::Active(task_key),
        &app_tx,
        &log_tx,
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("[ D Hide ]") && text.contains("first"),
        "{text}"
    );

    let new_raw = serde_json::to_string_pretty(&json!({
        "title": "Second permission",
        "rawInput": {"command": "second"},
    }))
    .unwrap();
    let mut replacement = format!("OpenCode requests permission\n{new_raw}");
    crate::acp::tag_question_request(&mut replacement);
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap()
        .question = replacement;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Second permission"), "{text}");
    assert!(
        !text.contains("second") && !text.contains("first"),
        "{text}"
    );
    assert!(
        text.contains("[ D Details ]") && !text.contains("[ D Hide ]"),
        "{text}"
    );
    assert!(!app.user_question_state.as_ref().unwrap().details_expanded);
}

#[test]
fn reopened_persisted_acp_permission_expands_title_details_without_migration() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan",
        "ask",
        "Old permission",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let path = pending_question_path(&run, "ask");
    let mut saved: serde_json::Value = read_json(&path).unwrap();
    let raw = serde_json::to_string_pretty(&json!({
        "title": "Saved permission",
        "kind": "execute",
        "rawInput": {"command": "ls -la"},
    }))
    .unwrap();
    saved["question_kind"] = json!(HarnessQuestionKind::AcpPermission);
    saved["question"] = json!(format!("Antigravity requests permission\n{raw}"));
    saved["options"] = json!([
        {"label": "Allow once", "recommended": false},
        {"label": "Deny", "recommended": false},
    ]);
    write_json(&path, &saved).unwrap();
    let original = std::fs::read(&path).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Antigravity requests permission"), "{text}");
    assert!(text.contains("Saved permission"), "{text}");
    assert!(text.contains("[ D Details ]"), "{text}");
    assert!(!text.contains("rawInput"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("rawInput") && text.contains("ls -la"),
        "{text}"
    );
    assert!(text.contains("[ D Hide ]"), "{text}");
    assert_eq!(std::fs::read(path).unwrap(), original);
}
