use super::*;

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

fn text_only_option(label: &str, description: &str, recommended: bool) -> Vec<UserQuestionOption> {
    vec![UserQuestionOption {
        label: label.to_owned(),
        description: description.to_owned(),
        recommended,
    }]
}

fn text_only_dialog(
    kind: Option<HarnessQuestionKind>,
    options: Vec<UserQuestionOption>,
) -> UserQuestionDialog {
    UserQuestionDialog {
        failed_git: false,
        failed_plan: false,
        finish_without_patch: false,
        explain: None,
        key: UserQuestionKey::question(uuid::Uuid::nil(), "ask"),
        question_path: None,
        task_id: uuid::Uuid::nil(),
        step_id: "ask".to_owned(),
        question: "Choose?".to_owned(),
        presentation: UserQuestionPresentation::Question,
        options,
        checkpoint_body: None,
        live_task_key: None,
        question_kind: kind,
        restored_indices: Vec::new(),
    }
}

#[test]
fn text_only_question_predicate_recognizes_supported_questions_and_preserves_choices() {
    let codex_answer = crate::harness_adapters::codex_user_question_options(&json!({}));
    let codex_none =
        crate::harness_adapters::codex_user_question_options(&json!({"isOther": true}));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        codex_answer,
    )));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        codex_none,
    )));

    for kind in [
        HarnessQuestionKind::AcpQuestion {
            other_index: Some(0),
            multi: false,
        },
        HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(0),
            multi: false,
        },
        HarnessQuestionKind::AcpFormQuestion {
            other_index: Some(0),
            multi: false,
        },
    ] {
        assert!(is_text_only_question(&text_only_dialog(
            Some(kind),
            text_only_option("Other", "Write a custom answer", false),
        )));
    }
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Submit form", "Enter a JSON object in the notes", false),
    )));
    assert!(is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Enter value", "Use the answer notes", false),
    )));

    let genuine_codex = crate::harness_adapters::codex_user_question_options(&json!({
        "options": [{"label": "Answer", "description": "Choose this"}]
    }));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        genuine_codex,
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerUserInput),
        text_only_option("Answer", "Choose this", true),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::CodexUpdate),
        text_only_option("None of the above", "Choose another option", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::Clarification),
        text_only_option("Answer", "", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: None,
            multi: false,
        }),
        text_only_option("Answer", "Choose this", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Decline", "Decline the form", false),
    )));
    assert!(!is_text_only_question(&text_only_dialog(
        Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(0),
            multi: false,
        }),
        vec![
            UserQuestionOption {
                label: "Other".into(),
                description: "Write a custom answer".into(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Choice".into(),
                description: String::new(),
                recommended: false,
            },
        ],
    )));
}

fn explain_render_question() -> UserQuestionDialog {
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: Some(1),
            multi: false,
        }),
        vec![
            UserQuestionOption {
                label: "Alpha".to_owned(),
                description: "First choice".to_owned(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Other".to_owned(),
                description: "Write a custom answer".to_owned(),
                recommended: false,
            },
        ],
    );
    question.question = "Choose wisely?".to_owned();
    question
}

fn render_explain_panel(
    panel: &mut crate::tui::explain::Panel,
    question: &UserQuestionDialog,
    width: u16,
    height: u16,
) -> (Buffer, UserQuestionDialogHits) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut reading = DialogReading::default();
    let mut hits = None;
    terminal
        .draw(|frame| {
            hits = Some(render_user_question_dialog(
                frame,
                frame.area(),
                question,
                UserQuestionDialogRenderOptions {
                    images: None,
                    panel: Some(panel),
                    feedback: None,
                    state: None,
                    reading: &mut reading,
                    selection: None,
                    has_active_tasks: false,
                    palette: ThemePalette::default(),
                    icon_mode: IconMode::Unicode,
                    anchor: None,
                    focused_approval_button: None,
                },
            ));
        })
        .unwrap();
    (terminal.backend().buffer().clone(), hits.unwrap())
}

fn numbered_rows(count: usize) -> String {
    (0..count)
        .map(|index| format!("Row {index:02}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn short_explanation_stays_inline_long_explanation_opens_reader() {
    let question = explain_render_question();
    let mut short =
        crate::tui::explain::Panel::with_text_for_test("Short one\nShort two\nShort three");
    let (buffer, hits) = render_explain_panel(&mut short, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(!short.is_reader());
    assert!(text.contains("Choose wisely?"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Short two"), "{text}");
    assert!(!hits.option_hits.is_empty());

    let mut long = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(long.is_reader());
    assert!(text.contains("Row 00"), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
    assert!(text.contains("PgUp/PgDn"), "{text}");
    assert!(text.contains("1\u{2013}21 of 40"), "{text}");
    assert!(hits.option_hits.is_empty());
    assert!(hits.approval_body.is_none());
    assert_eq!(long.body.height as usize, long.viewport + 1);
    assert!(long.body.height >= 20, "reader body {:?}", long.body);

    long.scroll(5);
    let (buffer, _) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("6\u{2013}26 of 40"), "{text}");

    long.scroll_end();
    let (buffer, _) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Row 39"), "{text}");
    assert!(text.contains("20\u{2013}40 of 40"), "{text}");
    let last = row_containing(&buffer, "Row 39").unwrap();
    let footer = row_containing(&buffer, "PgUp/PgDn").unwrap();
    assert!(last < footer, "last {last} footer {footer}\n{text}");
}

#[test]
fn reader_without_overflow_has_no_footer_and_keeps_final_unicode_line() {
    let question = explain_render_question();
    let mut fitting =
        crate::tui::explain::Panel::with_text_for_test(&numbered_rows(15).replace("Row", "Entry"));
    let (buffer, _) = render_explain_panel(&mut fitting, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(fitting.is_reader(), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert!(text.contains("Entry 14"), "{text}");

    let mut lines = vec![
        "Start".to_owned(),
        String::new(),
        "x".repeat(300),
        String::new(),
    ];
    lines.extend((0..30).map(|index| format!("Filler {index:02}")));
    lines.push(String::new());
    lines.push("最終行マーカー".to_owned());
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&lines.join("\n"));
    let _ = render_explain_panel(&mut panel, &question, 60, 20);
    assert!(panel.is_reader());
    panel.scroll_end();
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.replace(' ', "").contains("最終行マーカー"), "{text}");
    let last = row_containing(&buffer, "最").unwrap();
    let footer = row_containing(&buffer, "PgUp/PgDn").unwrap();
    assert!(last < footer, "\n{text}");
}

#[test]
fn reader_is_sticky_promotes_on_narrow_and_resumes_passage() {
    let question = explain_render_question();

    let mut sticky = crate::tui::explain::Panel::with_text_for_test("Only line");
    sticky.sticky_reader = true;
    let (buffer, _) = render_explain_panel(&mut sticky, &question, 120, 30);
    assert!(sticky.is_reader());
    assert!(!buffer_to_text(&buffer).contains("Alpha"));

    let wrapping_lines = (0..8)
        .map(|index| format!("Line {index:02} {}", "x".repeat(70)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut responsive = crate::tui::explain::Panel::with_text_for_test(&wrapping_lines);
    let (buffer, _) = render_explain_panel(&mut responsive, &question, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(!responsive.is_reader(), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    let (buffer, _) = render_explain_panel(&mut responsive, &question, 50, 40);
    let text = buffer_to_text(&buffer);
    assert!(responsive.is_reader(), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
    let (buffer, _) = render_explain_panel(&mut responsive, &question, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(responsive.is_reader(), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
    responsive.close();
    responsive.open = true;
    let (buffer, _) = render_explain_panel(&mut responsive, &question, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(!responsive.is_reader(), "{text}");
    assert!(text.contains("Alpha"), "{text}");

    let paragraph = (0..200)
        .map(|index| format!("w{index:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut promoted = crate::tui::explain::Panel::with_text_for_test(&paragraph);
    promoted.anchor = (0, 250);
    let (buffer, _) = render_explain_panel(&mut promoted, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(promoted.is_reader(), "{text}");
    assert!(text.contains("w050"), "{text}");
    assert!(!text.contains("w000"), "{text}");

    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let _ = render_explain_panel(&mut panel, &question, 100, 24);
    panel.scroll(10);
    assert_eq!(panel.anchor, (10, 0));
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 24);
    let text = buffer_to_text(&buffer);
    assert!(panel.is_reader());
    assert!(text.contains("Row 10"), "{text}");
    assert!(text.contains("\u{2013}"), "{text}");

    panel.close();
    panel.open = true;
    let (buffer, _) = render_explain_panel(&mut panel, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(panel.is_reader());
    assert!(text.contains("Row 10"), "{text}");

    panel.reset_reading();
    assert_eq!(panel.offset, 0);
    assert_eq!(panel.anchor, (0, 0));
    let (buffer, _) = render_explain_panel(&mut panel, &question, 100, 24);
    assert!(buffer_to_text(&buffer).contains("Row 00"));
}

#[test]
fn reader_keys_wheel_and_clicks_leave_question_unchanged() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Choose wisely?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let path = pending_question_path(&run, "confirm");
    let mut saved: serde_json::Value = read_json(&path).unwrap();
    saved["question_kind"] = json!(HarnessQuestionKind::AcpQuestion {
        other_index: Some(1),
        multi: false,
    });
    saved["options"] = json!([
        {"label": "Alpha", "description": "First choice", "recommended": true},
        {"label": "Other", "description": "Write a custom answer"},
    ]);
    let mut identity = crate::user_questions::ExplainIdentity::new(false);
    identity.origin = Some((root.clone(), Default::default()));
    saved["explain"] = json!(identity);
    write_json(&path, &saved).unwrap();

    let mut app = test_app(root);
    app.refresh_tasks();
    app.explanations.insert(
        identity.id,
        crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40)),
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Row 00"), "{text}");
    assert!(!text.contains("Alpha"), "{text}");
    assert!(app.pending_user_question_dialog().is_some());

    let dialog = app.pending_user_question_dialog().unwrap();
    let state = app.ensure_user_question_state(&dialog);
    state.notes.insert_str_at_cursor("draft");
    state.editing_notes = true;
    let selected_before = app.user_question_state.as_ref().unwrap().selected_option;
    let (app_tx, log_tx) = test_channels();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };

    key(&mut app, KeyCode::Down);
    let panel = app.explanations.get(&identity.id).unwrap();
    assert_eq!(panel.offset, 1);
    assert!(panel.is_reader());
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before
    );

    key(&mut app, KeyCode::PageDown);
    let panel = app.explanations.get(&identity.id).unwrap();
    assert!(panel.offset > 1, "offset {}", panel.offset);
    key(&mut app, KeyCode::Home);
    assert_eq!(app.explanations.get(&identity.id).unwrap().offset, 0);
    key(&mut app, KeyCode::End);
    assert_eq!(
        app.explanations.get(&identity.id).unwrap().offset,
        app.explanations.get(&identity.id).unwrap().max
    );
    key(&mut app, KeyCode::Home);

    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('2'));
    app.handle_user_question_paste("more");
    assert!(app.pending_user_question_dialog().is_some());
    assert!(app.explanations.get(&identity.id).unwrap().open);
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before
    );
    assert_eq!(
        app.user_question_state.as_ref().unwrap().notes.text,
        "draft"
    );

    let _ = render_to_text(&mut app, 100, 24);
    let body = app.explanations.get(&identity.id).unwrap().body;
    let before = app.explanations.get(&identity.id).unwrap().offset;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x + 2, body.y + 2));
    assert!(app.explanations.get(&identity.id).unwrap().offset > before);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.x + 2,
        body.y + 2,
    ));
    assert!(app.pending_user_question_dialog().is_some());
    assert!(app.explanations.get(&identity.id).unwrap().open);

    key(&mut app, KeyCode::Esc);
    assert!(!app.explanations.get(&identity.id).unwrap().open);
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Alpha"), "{text}");
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before
    );
    assert_eq!(
        app.user_question_state.as_ref().unwrap().notes.text,
        "draft"
    );
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
    key(&mut app, KeyCode::Esc);
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn inline_panel_keeps_option_navigation_and_reader_hide_button_closes() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Choose wisely?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let path = pending_question_path(&run, "confirm");
    let mut saved: serde_json::Value = read_json(&path).unwrap();
    saved["question_kind"] = json!(HarnessQuestionKind::AcpQuestion {
        other_index: Some(1),
        multi: false,
    });
    saved["options"] = json!([
        {"label": "Alpha", "description": "First choice", "recommended": true},
        {"label": "Other", "description": "Write a custom answer"},
    ]);
    let mut identity = crate::user_questions::ExplainIdentity::new(false);
    identity.origin = Some((root.clone(), Default::default()));
    saved["explain"] = json!(identity);
    write_json(&path, &saved).unwrap();

    let mut app = test_app(root);
    app.refresh_tasks();
    app.explanations.insert(
        identity.id,
        crate::tui::explain::Panel::with_text_for_test("Short one\nShort two"),
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Short one"), "{text}");
    assert!(!app.explanations.get(&identity.id).unwrap().is_reader());

    let dialog = app.pending_user_question_dialog().unwrap();
    let state = app.ensure_user_question_state(&dialog);
    state.notes.insert_str_at_cursor("keep");
    let selected_before = state.selected_option;
    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let selected_after = app.user_question_state.as_ref().unwrap().selected_option;
    assert_eq!(selected_after, selected_before + 1);

    app.explanations.insert(
        identity.id,
        crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40)),
    );
    let _ = render_to_text(&mut app, 100, 24);
    assert!(app.explanations.get(&identity.id).unwrap().is_reader());
    let button = app.explanations.get(&identity.id).unwrap().button;
    assert!(button.width > 0);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        button.x,
        button.y,
    ));
    assert!(!app.explanations.get(&identity.id).unwrap().open);
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Alpha"), "{text}");
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_after
    );
    assert_eq!(app.user_question_state.as_ref().unwrap().notes.text, "keep");
}
