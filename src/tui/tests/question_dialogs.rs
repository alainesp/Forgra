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
        ui_preview_summary: None,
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
    render_explain_panel_anchored(panel, question, width, height, None)
}

fn render_explain_panel_anchored(
    panel: &mut crate::tui::explain::Panel,
    question: &UserQuestionDialog,
    width: u16,
    height: u16,
    card_area: Option<Rect>,
) -> (Buffer, UserQuestionDialogHits) {
    render_explain_panel_with_state(panel, question, None, width, height, card_area)
}

fn render_explain_panel_with_state(
    panel: &mut crate::tui::explain::Panel,
    question: &UserQuestionDialog,
    state: Option<&mut UserQuestionUiState>,
    width: u16,
    height: u16,
    card_area: Option<Rect>,
) -> (Buffer, UserQuestionDialogHits) {
    let anchor = card_area.map(|card_area| DialogAnchor {
        task_card: true,
        card_area,
        connector_style: ratatui::style::Style::default(),
        ownership_arrow: true,
        subtask_indicator: None,
    });
    render_explain_panel_with_anchor(panel, question, state, width, height, anchor)
}

fn render_explain_panel_with_anchor(
    panel: &mut crate::tui::explain::Panel,
    question: &UserQuestionDialog,
    state: Option<&mut UserQuestionUiState>,
    width: u16,
    height: u16,
    anchor: Option<DialogAnchor>,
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
                    state_dir: None,
                    plan_visual: None,
                    panel: Some(panel),
                    feedback: None,
                    state,
                    reading: &mut reading,
                    selection: None,
                    has_active_tasks: false,
                    palette: ThemePalette::default(),
                    icon_mode: IconMode::Unicode,
                    anchor,
                    focused_approval_button: None,
                },
            ));
        })
        .unwrap();
    (terminal.backend().buffer().clone(), hits.unwrap())
}

fn popup_rect_from_buffer(buffer: &Buffer) -> Rect {
    let mut top = None;
    let mut bottom = None;
    let mut left = None;
    let mut right = 0u16;
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            if ["\u{250c}", "\u{256d}", "\u{2554}"].contains(&symbol) {
                top.get_or_insert(y);
                left.get_or_insert(x);
            }
            if ["\u{2510}", "\u{256e}", "\u{2557}"].contains(&symbol) {
                right = right.max(x);
            }
            if ["\u{2514}", "\u{2570}", "\u{255a}"].contains(&symbol) {
                bottom.get_or_insert(y);
            }
        }
    }
    Rect::new(
        left.expect("popup left border"),
        top.expect("popup top border"),
        right - left.unwrap() + 1,
        bottom.expect("popup bottom border") - top.unwrap() + 1,
    )
}

fn numbered_rows(count: usize) -> String {
    (0..count)
        .map(|index| format!("Row {index:02}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn explain_test_app(
    root: Utf8PathBuf,
    question_text: &str,
    panel: crate::tui::explain::Panel,
) -> (TuiApp, uuid::Uuid) {
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        question_text,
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
    app.explanations.insert(identity.id, panel);
    (app, identity.id)
}

#[test]
fn short_explanation_grows_dialog_inline_and_long_one_splits_viewports() {
    let question = explain_render_question();
    let mut short =
        crate::tui::explain::Panel::with_text_for_test("Short one\nShort two\nShort three");
    let (buffer, hits) = render_explain_panel(&mut short, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 12), "{text}");
    assert!(text.contains("Choose wisely?"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Short two"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert_eq!(hits.option_hits.len(), 2);
    let explanation = hits.explanation.as_ref().expect("explanation hit");
    assert!(!explanation.overflows);
    assert_eq!(explanation.viewport_height, 3);
    assert_eq!(explanation.total_rows, 3);
    assert!(!hits.question_region.as_ref().unwrap().overflows);
    let other = row_containing(&buffer, "Other").unwrap();
    let first = row_containing(&buffer, "Short one").unwrap();
    assert_eq!(first, other + 2, "one blank separation row\n{text}");
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        explanation.area.y + explanation.area.height,
        bottom_blank,
        "{text}"
    );
    let last_explanation = row_containing(&buffer, "Short three").unwrap();
    assert_eq!(
        last_explanation + 1,
        bottom_blank,
        "one blank row above the bottom border\n{text}"
    );

    let mut long = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    // Nearly full screen height (one row above and below), content-preferred
    // width retained on the hidden-row tie against wider candidates.
    assert_eq!((popup.width, popup.height), (41, 22), "{text}");
    assert_eq!((popup.y, popup.y + popup.height), (1, 23), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Row 00"), "{text}");
    assert!(text.contains("Row 11"), "{text}");
    assert!(!text.contains("Row 12"), "{text}");
    assert!(!text.contains("Row 39"), "{text}");
    assert!(text.contains("1\u{2013}12 of 40"), "{text}");
    assert_eq!(hits.option_hits.len(), 2);
    let explanation = hits.explanation.as_ref().expect("explanation hit");
    assert!(explanation.overflows);
    assert_eq!(explanation.viewport_height, 12);
    assert_eq!(explanation.total_rows, 40);
    assert_eq!(explanation.area.height, 13);
    assert_eq!(long.body.height as usize, long.viewport);
    assert_eq!(long.viewport, 12);
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        explanation.area.y + explanation.area.height,
        bottom_blank,
        "{text}"
    );

    long.scroll(5);
    let (buffer, _) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Row 05"), "{text}");
    assert!(text.contains("6\u{2013}17 of 40"), "{text}");

    long.scroll(1000);
    let (buffer, _) = render_explain_panel(&mut long, &question, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Row 39"), "{text}");
    assert!(text.contains("29\u{2013}40 of 40"), "{text}");
    let last = row_containing(&buffer, "Row 39").unwrap();
    let footer = row_containing(&buffer, "PgUp/PgDn").unwrap();
    assert!(last < footer, "last {last} footer {footer}\n{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        footer + 1,
        bottom_blank,
        "blank row sits below the range footer\n{text}"
    );
}

#[test]
fn fitting_explanation_has_no_range_row_and_keeps_final_unicode_line() {
    let question = explain_render_question();
    let mut fitting =
        crate::tui::explain::Panel::with_text_for_test(&numbered_rows(15).replace("Row", "Entry"));
    let (buffer, hits) = render_explain_panel(&mut fitting, &question, 100, 26);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert!(text.contains("Entry 14"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(!hits.explanation.as_ref().unwrap().overflows);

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
    panel.scroll(1000);
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.replace(' ', "").contains("最終行マーカー"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    let last = row_containing(&buffer, "最").unwrap();
    let footer = row_containing(&buffer, "PgUp/PgDn").unwrap();
    assert!(last < footer, "\n{text}");
}

#[test]
fn ordinary_dialog_is_content_sized_at_floor_cap_and_narrow_terminals() {
    let question = explain_render_question();
    let mut closed = crate::tui::explain::Panel::default();
    let (buffer, hits) = render_explain_panel(&mut closed, &question, 200, 60);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    // No eight-row minimum and no widest-dialog width: one prompt row, two
    // separator rows, two option rows, a bottom blank row, and borders; the
    // Other option's natural width sets 41 columns, just above the
    // 40-column floor.
    assert_eq!((popup.width, popup.height), (41, 8), "{text}");
    assert!(hits.explanation.is_none());
    assert!(text.contains("Explain"), "{text}");

    let mut wide_question = explain_render_question();
    wide_question.options[0].label = "x".repeat(60);
    let (buffer, _) = render_explain_panel(&mut closed, &wide_question, 200, 60);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (87, 8), "{text}");
    assert!(text.contains(&"x".repeat(47)), "{text}");

    let (buffer, _) = render_explain_panel(&mut closed, &question, 30, 20);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (30, 11), "{text}");
    assert!(text.contains("Choose wisely?"), "{text}");
}

#[test]
fn width_grows_before_scrolling_and_least_hidden_wins_without_a_fit() {
    let question = explain_render_question();
    let paragraph = (0..30)
        .map(|index| if index == 29 { "zzzzz" } else { "aaaaa" })
        .collect::<Vec<_>>()
        .join(" ");
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&paragraph);
    // At the 40-column preferred width the paragraph needs six rows and
    // overflows an 11-row terminal; at 66 columns it needs three and fits.
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 120, 11);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (66, 9), "{text}");
    assert!(text.contains("zzzzz"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert!(!hits.explanation.as_ref().unwrap().overflows);

    // No candidate fits an 8-row terminal: the minimum layout (the two
    // separators, the prompt row, and the selected choice) fills the
    // dialog, so secondary explanation rows hide before any separator is
    // dropped. 96 columns is the narrowest width reaching that minimum.
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&paragraph);
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 120, 8);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (96, 6), "{text}");
    assert!(!text.contains("zzzzz"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert_eq!(hits.explanation.as_ref().unwrap().viewport_height, 0);
}

#[test]
fn reading_passage_survives_resize_clamp_close_and_reopen() {
    let question = explain_render_question();
    let paragraph = (0..200)
        .map(|index| format!("w{index:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&paragraph);
    panel.anchor = crate::tui::explain::PanelAnchor::Text(0, 250);
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");
    assert!(!text.contains("w000"), "{text}");
    assert!(text.contains("Alpha"), "{text}");

    // Growing the terminal shows everything; the temporary clamp to the
    // top must not erase the saved passage.
    let (buffer, _) = render_explain_panel(&mut panel, &question, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w000"), "{text}");
    assert!(text.contains("w050"), "{text}");

    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");
    assert!(!text.contains("w000"), "{text}");

    panel.close();
    panel.open = true;
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");

    panel.reset_reading();
    assert_eq!(panel.offset, 0);
    assert_eq!(panel.anchor, crate::tui::explain::PanelAnchor::default());
    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    assert!(buffer_to_text(&buffer).contains("w000"));
}

#[test]
fn dialog_detaches_from_task_card_when_scrolling_is_required_and_restores() {
    let question = explain_render_question();
    let card = Rect::new(2, 2, 20, 5);
    let mut short = crate::tui::explain::Panel::with_text_for_test("One\nTwo\nThree");
    let (buffer, _) = render_explain_panel_anchored(&mut short, &question, 100, 24, Some(card));
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup, Rect::new(0, 9, 41, 12), "{text}");

    let mut long = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, _) = render_explain_panel_anchored(&mut long, &question, 100, 24, Some(card));
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup, Rect::new(29, 1, 41, 22), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Row 00"), "{text}");

    let (buffer, _) = render_explain_panel_anchored(&mut short, &question, 100, 24, Some(card));
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup, Rect::new(0, 9, 41, 12));
}

#[test]
fn inline_explanation_keys_wheel_clicks_and_editing_stay_with_question() {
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
    assert!(text.contains("Alpha"), "{text}");
    assert!(app.pending_user_question_dialog().is_some());
    let explanation_hit = app.layout.explanation_hit.clone().expect("explanation hit");
    assert!(explanation_hit.overflows);
    assert_eq!(explanation_hit.viewport_height, 12);
    assert!(!app.layout.question_region_hit.as_ref().unwrap().overflows);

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

    // Up/Down keep moving the selected answer; the explanation does not move.
    key(&mut app, KeyCode::Down);
    assert_eq!(app.explanations.get(&identity.id).unwrap().offset, 0);
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before + 1
    );

    // PageDown scrolls the overflowing explanation by its text viewport.
    key(&mut app, KeyCode::PageDown);
    assert_eq!(app.explanations.get(&identity.id).unwrap().offset, 12);
    // Home/End no longer scroll or swallow: the explanation stays put.
    key(&mut app, KeyCode::Home);
    assert_eq!(app.explanations.get(&identity.id).unwrap().offset, 12);
    key(&mut app, KeyCode::End);
    assert_eq!(app.explanations.get(&identity.id).unwrap().offset, 12);

    // Digit 2 activates Other and re-enters the editor; typing and paste
    // then behave as before despite the long explanation being visible.
    key(&mut app, KeyCode::Char('2'));
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
    key(&mut app, KeyCode::Char('x'));
    app.handle_user_question_paste("more");
    assert!(app.pending_user_question_dialog().is_some());
    assert!(app.explanations.get(&identity.id).unwrap().open);
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before + 1
    );
    assert_eq!(
        app.user_question_state.as_ref().unwrap().notes.text,
        "draftxmore"
    );

    let _ = render_to_text(&mut app, 100, 24);
    let body = app.explanations.get(&identity.id).unwrap().body;
    let before = app.explanations.get(&identity.id).unwrap().offset;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, body.x + 2, body.y + 2));
    assert_eq!(
        app.explanations.get(&identity.id).unwrap().offset,
        before + 1
    );
    let hit = app.layout.explanation_hit.clone().expect("explanation hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        hit.area.x + 2,
        hit.area.y + hit.area.height - 1,
    ));
    assert_eq!(
        app.explanations.get(&identity.id).unwrap().offset,
        before + 2
    );
    let region = app
        .layout
        .question_region_hit
        .clone()
        .expect("question region hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        region.area.x + 2,
        region.area.y + 1,
    ));
    assert_eq!(
        app.explanations.get(&identity.id).unwrap().offset,
        before + 2
    );
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll,
        0
    );

    // Clicking the explanation never selects an answer.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.x + 2,
        body.y + 2,
    ));
    assert!(app.pending_user_question_dialog().is_some());
    assert!(app.explanations.get(&identity.id).unwrap().open);
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before + 1
    );
    // Clicking the Other choice in the question region still works.
    let other_hit = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("Other option hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        other_hit.area.x + 1,
        other_hit.area.y,
    ));
    assert!(app.pending_user_question_dialog().is_some());
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before + 1
    );

    // Esc hides the open explanation first, preserving the draft; a second
    // Esc applies the question's normal dismissal.
    key(&mut app, KeyCode::Esc);
    assert!(!app.explanations.get(&identity.id).unwrap().open);
    assert!(app.pending_user_question_dialog().is_some());
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Alpha"), "{text}");
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        selected_before + 1
    );
    assert_eq!(
        app.user_question_state.as_ref().unwrap().notes.text,
        "draftxmore"
    );
    assert!(app.user_question_state.as_ref().unwrap().editing_notes);
    key(&mut app, KeyCode::Esc);
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn extreme_terminals_preserve_prompt_and_selected_option() {
    let question = explain_render_question();
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 50, 8);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 6), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Choose wisely?"), "{text}");
    // The minimum layout fits exactly: both separators, the prompt row,
    // and the selected choice. Explanation rows hide before spacing drops.
    assert!(!text.contains("Row 00"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(
        choose,
        popup.y + 2,
        "one blank row below the border title\n{text}"
    );
    assert_eq!(alpha, choose + 2, "one blank row above the choices\n{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 0);
    assert_eq!(explanation.area.height, 0);
    assert_eq!(hits.question_region.as_ref().unwrap().area.height, 4);

    // One row shorter drops the title separator first; the answer
    // separator and the selected choice remain.
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 50, 7);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 5), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("Row 00"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(choose, popup.y + 1, "title separator dropped first\n{text}");
    assert_eq!(alpha, choose + 2, "answer separator remains\n{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 0);
    assert_eq!(explanation.area.height, 0);
}

#[test]
fn inline_panel_keeps_option_navigation_and_hide_button_closes() {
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
    assert!(!app.layout.explanation_hit.as_ref().unwrap().overflows);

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
    assert!(app.layout.explanation_hit.as_ref().unwrap().overflows);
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

#[test]
fn loading_explanation_reserves_no_body_and_result_grows_dialog() {
    let question = explain_render_question();
    let mut loading = crate::tui::explain::Panel::default();
    loading.open = true;
    assert!(loading.loading());
    let (buffer, hits) = render_explain_panel(&mut loading, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    // Only the question-sized dialog: no explanation body is reserved
    // while generating, just the status beside Cancel on the border.
    assert_eq!((popup.width, popup.height), (41, 8), "{text}");
    assert!(text.contains("Cancel"), "{text}");
    assert!(hits.explanation.is_none());
    assert_eq!(loading.body.height, 0);

    let mut done =
        crate::tui::explain::Panel::with_text_for_test("Short one\nShort two\nShort three");
    let (buffer, hits) = render_explain_panel(&mut done, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 12), "{text}");
    assert!(text.contains("Short three"), "{text}");
    assert!(hits.explanation.is_some());

    // Hiding shrinks back to the question-only size.
    done.close();
    let (buffer, _) = render_explain_panel(&mut done, &question, 100, 30);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 8));

    let mut error =
        crate::tui::explain::Panel::with_error_for_test("Error one\nError two\nError three");
    let (buffer, hits) = render_explain_panel(&mut error, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 12), "{text}");
    assert!(text.contains("Error three"), "{text}");
    assert!(text.contains("Retry"), "{text}");
    assert!(hits.explanation.is_some());

    // Retrying clears the result and returns to the question-sized dialog.
    let mut retry = crate::tui::explain::Panel::default();
    retry.open = true;
    assert!(retry.loading());
    let (buffer, hits) = render_explain_panel(&mut retry, &question, 100, 30);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 8));
    assert!(hits.explanation.is_none());
}

#[test]
fn overflowing_explanation_reserves_its_window_and_returns_unused_rows() {
    let question = explain_render_question();
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 100, 12);
    let text = buffer_to_text(&buffer);
    assert_eq!(popup_rect_from_buffer(&buffer).height, 10, "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("1\u{2013}3 of 40"), "{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 3);
    assert_eq!(explanation.area.height, 4);

    // Extra rows go back to the explanation after the question fits.
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 100, 14);
    let text = buffer_to_text(&buffer);
    assert_eq!(popup_rect_from_buffer(&buffer).height, 12, "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("1\u{2013}3 of 40"), "{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 3);
    assert_eq!(explanation.area.height, 4);
}

#[test]
fn content_sized_width_accounts_for_title_header_and_editor_controls() {
    let question = explain_render_question();
    let mut closed = crate::tui::explain::Panel::default();
    let mut titled = question.clone();
    titled.question_kind = Some(HarnessQuestionKind::AcpOpenCodeQuestion {
        other_index: Some(1),
        multi: false,
    });
    let title = "T".repeat(60);
    titled.question = format!("{title}\nBody");
    let (buffer, _) = render_explain_panel(&mut closed, &titled, 100, 30);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        popup_rect_from_buffer(&buffer),
        Rect::new(11, 11, 77, 8),
        "{text}"
    );
    assert!(text.contains(&title), "{text}");
    assert!(text.contains("Explain"), "{text}");

    let mut state =
        UserQuestionUiState::new(question.key.clone(), UserQuestionDraftState::new(), None);
    state.draft.editing_notes = true;
    let (buffer, _) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        popup_rect_from_buffer(&buffer),
        Rect::new(25, 9, 50, 12),
        "{text}"
    );
    assert!(
        text.contains("Type an answer and press Enter to submit."),
        "{text}"
    );
    assert!(text.contains("Your answer  Up/Down select"), "{text}");

    let mut details = question;
    details.question_kind = None;
    let mut state =
        UserQuestionUiState::new(details.key.clone(), UserQuestionDraftState::new(), None);
    state.draft.editing_notes = true;
    let (buffer, _) =
        render_explain_panel_with_state(&mut closed, &details, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        popup_rect_from_buffer(&buffer),
        Rect::new(20, 9, 59, 12),
        "{text}"
    );
    assert!(
        text.contains("Add details or press Enter to submit without them."),
        "{text}"
    );
    assert!(
        text.contains("Details (optional)  Up/Down select"),
        "{text}"
    );
}

#[test]
fn question_and_explanation_scroll_in_separate_viewports() {
    let (_temp, root) = temp_root();
    let long_question = (0..30)
        .map(|index| format!("Prompt {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (mut app, identity) = explain_test_app(
        root,
        &long_question,
        crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40)),
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Alpha"), "{text}");
    assert!(text.contains("Prompt 00"), "{text}");
    assert!(text.contains("Row 00"), "{text}");
    let explanation = app.layout.explanation_hit.clone().expect("explanation hit");
    let region = app
        .layout
        .question_region_hit
        .clone()
        .expect("question region hit");
    assert!(explanation.overflows);
    assert!(region.overflows);
    assert!(app.layout.approval_body_hit.is_some());

    let (app_tx, log_tx) = test_channels();
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.explanations.get(&identity).unwrap().offset,
        explanation.viewport_height
    );
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll,
        0
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        region.area.x + 1,
        region.area.y + 1,
    ));
    let question_scroll = app
        .user_question_state
        .as_ref()
        .unwrap()
        .approval_body_scroll;
    assert!(question_scroll > 0);
    assert_eq!(
        app.explanations.get(&identity).unwrap().offset,
        explanation.viewport_height
    );

    // With a fitting explanation, PageDown scrolls the overflowing question.
    app.explanations.insert(
        identity,
        crate::tui::explain::Panel::with_text_for_test("Short explanation"),
    );
    let _ = render_to_text(&mut app, 100, 24);
    let explanation = app.layout.explanation_hit.clone().expect("explanation hit");
    assert!(!explanation.overflows);
    assert!(app.layout.question_region_hit.as_ref().unwrap().overflows);
    let before = app
        .user_question_state
        .as_ref()
        .unwrap()
        .approval_body_scroll;
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll
            > before
    );
    assert_eq!(app.explanations.get(&identity).unwrap().offset, 0);
}

#[test]
fn extreme_terminals_preserve_the_active_editor() {
    let mut text_only = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: Some(0),
            multi: false,
        }),
        text_only_option("Other", "Write a custom answer", false),
    );
    text_only.question = "Type answer?".to_owned();
    let mut state =
        UserQuestionUiState::new(text_only.key.clone(), UserQuestionDraftState::new(), None);
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(20));
    let (buffer, hits) =
        render_explain_panel_with_state(&mut panel, &text_only, Some(&mut state), 40, 5, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(popup_rect_from_buffer(&buffer).height, 4, "{text}");
    assert!(text.contains("Type answer?"), "{text}");
    assert!(text.contains("Type an answer"), "{text}");
    assert!(!text.contains("Row 00"), "{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 0);
    assert!(!explanation.overflows);

    let (buffer, hits) =
        render_explain_panel_with_state(&mut panel, &text_only, Some(&mut state), 40, 7, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(popup_rect_from_buffer(&buffer).height, 5, "{text}");
    assert!(text.contains("Type answer?"), "{text}");
    assert!(text.contains("Type an answer"), "{text}");
    // Only the answer separator fits beside the prompt and editor rows;
    // explanation rows hide before any remaining spacing drops.
    assert!(!text.contains("Row 00"), "{text}");
    assert!(!text.contains("PgUp/PgDn"), "{text}");
    assert!(!text.contains("Other"), "{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 0);
    assert_eq!(explanation.area.height, 0);
    assert_eq!(hits.question_region.as_ref().unwrap().area.height, 3);

    let editing = explain_render_question();
    let mut state =
        UserQuestionUiState::new(editing.key.clone(), UserQuestionDraftState::new(), None);
    state.draft.editing_notes = true;
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(20));
    let (buffer, _) =
        render_explain_panel_with_state(&mut panel, &editing, Some(&mut state), 50, 6, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(popup_rect_from_buffer(&buffer).height, 5, "{text}");
    assert!(text.contains("Your answer"), "{text}");
    assert!(
        text.contains("Type an answer and press Enter to submit."),
        "{text}"
    );
    assert!(!text.contains("Alpha"), "{text}");
}

#[test]
fn reading_passage_survives_rewrap_and_wheel_clamp() {
    let question = explain_render_question();
    let paragraph = (0..200)
        .map(|index| format!("w{index:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&paragraph);
    panel.anchor = crate::tui::explain::PanelAnchor::Text(0, 250);
    let (buffer, _) = render_explain_panel(&mut panel, &question, 30, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");
    assert!(!text.contains("w000"), "{text}");

    let (buffer, _) = render_explain_panel(&mut panel, &question, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");

    // Everything fits at this size. A clamped wheel event must not replace
    // the saved passage with the top of the explanation.
    let (buffer, _) = render_explain_panel(&mut panel, &question, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w000"), "{text}");
    assert!(text.contains("w199"), "{text}");
    let anchor = panel.anchor;
    panel.scroll(1);
    assert_eq!(panel.anchor, anchor);

    let (buffer, _) = render_explain_panel(&mut panel, &question, 30, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("w050"), "{text}");
    assert!(!text.contains("w000"), "{text}");
}

#[test]
fn explanation_wrapping_preserves_graphemes_on_narrow_terminals() {
    let text = "a\u{301}b\u{301}c\u{301}d\u{301}e\u{301}";
    let rows = crate::tui::explain::wrap_panel_text(text, 1);
    assert_eq!(
        rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(),
        ["a\u{301}", "b\u{301}", "c\u{301}", "d\u{301}", "e\u{301}"]
    );

    let question = explain_render_question();
    let mut panel = crate::tui::explain::Panel::with_text_for_test(text);
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 10, 20);
    let rendered = buffer_to_text(&buffer);
    assert!(
        rendered.contains("a\u{301}b\u{301}c\u{301}d\u{301}"),
        "{rendered}"
    );
    assert!(rendered.contains("e\u{301}"), "{rendered}");
    assert!(hits.explanation.is_some());
}

fn interior_row_is_blank(buffer: &Buffer, y: u16) -> bool {
    (0..buffer.area.width).all(|x| {
        let symbol = buffer[(x, y)].symbol();
        symbol == " " || symbol == "│"
    })
}

fn titled_spacing_question() -> UserQuestionDialog {
    let mut question = explain_render_question();
    question.question_kind = Some(HarnessQuestionKind::AcpOpenCodeQuestion {
        other_index: Some(1),
        multi: false,
    });
    question.question = "My Title\nFirst line\nSecond line".to_owned();
    question
}

#[test]
fn ordinary_question_has_blank_rows_around_question_and_grows() {
    let question = titled_spacing_question();
    let mut closed = crate::tui::explain::Panel::default();
    let (buffer, hits) = render_explain_panel(&mut closed, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    // Border title, blank, two question rows, blank, two choices, blank,
    // border.
    assert_eq!((popup.width, popup.height), (41, 9), "{text}");
    let title_row = popup.y;
    assert!(interior_row_is_blank(&buffer, title_row + 1), "{text}");
    let first = row_containing(&buffer, "First line").unwrap();
    let second = row_containing(&buffer, "Second line").unwrap();
    assert_eq!(first, title_row + 2, "{text}");
    assert_eq!(second, first + 1, "{text}");
    assert!(interior_row_is_blank(&buffer, second + 1), "{text}");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(alpha, second + 2, "{text}");
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    // Choice hit areas start at the rendered choices and skip all blanks.
    assert_eq!(hits.option_hits.len(), 2);
    assert_eq!(hits.option_hits[0].area.y, alpha);
    let last_option_bottom = hits
        .option_hits
        .iter()
        .map(|hit| hit.area.y + hit.area.height)
        .max()
        .unwrap();
    assert_eq!(
        last_option_bottom, bottom_blank,
        "the row below the last option is the bottom blank\n{text}"
    );
    assert!(
        hits.option_hits
            .iter()
            .all(|hit| hit.area.y != title_row + 1
                && hit.area.y != second + 1
                && hit.area.y != bottom_blank)
    );
}

#[test]
fn spacing_applies_to_text_only_form_waiting_and_editor() {
    let mut closed = crate::tui::explain::Panel::default();

    // Text-only free-form answer with its editor box.
    let mut text_only = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: Some(0),
            multi: false,
        }),
        text_only_option("Other", "Write a custom answer", false),
    );
    text_only.question = "Type answer?".to_owned();
    let mut state =
        UserQuestionUiState::new(text_only.key.clone(), UserQuestionDraftState::new(), None);
    state.notes.caret_epoch = std::time::Instant::now();
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &text_only, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let prompt = row_containing(&buffer, "Type answer?").unwrap();
    assert_eq!(prompt, popup.y + 2, "blank below the border title\n{text}");
    let option = row_containing(&buffer, "Other").unwrap();
    assert_eq!(option, prompt + 2, "blank above the answer area\n{text}");
    let box_row = row_containing(&buffer, "Type an answer").unwrap();
    assert_eq!(
        box_row,
        option + 2,
        "editor marker row follows the option row\n{text}"
    );
    let cursor = hits.cursor_target.expect("visible text cursor");
    assert_eq!(cursor.y, box_row, "{text}");

    // A form question.
    let mut form = text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Submit form", "Enter a JSON object in the notes", false),
    );
    form.question = "Form Title\nFill this form?".to_owned();
    let (buffer, _) = render_explain_panel(&mut closed, &form, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let prompt = row_containing(&buffer, "Fill this form?").unwrap();
    assert_eq!(prompt, popup.y + 2, "{text}");
    assert!(interior_row_is_blank(&buffer, prompt + 1), "{text}");
    assert!(text.contains("Submit form"), "{text}");

    // The waiting placeholder is the answer block.
    let mut waiting = text_only_dialog(None, Vec::new());
    waiting.question = "Working on it?".to_owned();
    let (buffer, _) = render_explain_panel(&mut closed, &waiting, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let prompt = row_containing(&buffer, "Working on it?").unwrap();
    assert_eq!(prompt, popup.y + 2, "{text}");
    let waiting_row = row_containing(&buffer, "Waiting for user input.").unwrap();
    assert_eq!(waiting_row, prompt + 2, "{text}");
}

#[test]
fn empty_body_and_boundary_blank_lines_collapse_to_one_separator() {
    let mut closed = crate::tui::explain::Panel::default();

    // No question body: exactly one blank row between title and answers.
    let mut empty = titled_spacing_question();
    empty.question = "Only Title".to_owned();
    let (buffer, _) = render_explain_panel(&mut closed, &empty, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 6), "{text}");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(
        alpha,
        popup.y + 2,
        "single blank below the border title\n{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    let other = row_containing(&buffer, "Other").unwrap();
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        other + 1,
        bottom_blank,
        "single blank above the bottom border\n{text}"
    );

    // Leading/trailing authored blanks collapse into the separators;
    // the internal blank line stays.
    let mut bounded = text_only_dialog(
        None,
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
    bounded.question = "\n\nFirst part\n\nSecond part\n\n".to_owned();
    let (buffer, _) = render_explain_panel(&mut closed, &bounded, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let first = row_containing(&buffer, "First part").unwrap();
    let second = row_containing(&buffer, "Second part").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(first, popup.y + 2, "{text}");
    assert_eq!(second, first + 2, "internal blank preserved\n{text}");
    assert!(interior_row_is_blank(&buffer, first + 1), "{text}");
    assert_eq!(alpha, second + 2, "one blank above the choices\n{text}");
}

#[test]
fn wrapped_title_separator_scrolls_with_question() {
    let mut question = titled_spacing_question();
    let title = "T".repeat(60);
    let body_lines = (0..6)
        .map(|index| format!("Body {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    question.question = format!("{title}\n{body_lines}");
    let mut closed = crate::tui::explain::Panel::default();
    let mut state =
        UserQuestionUiState::new(question.key.clone(), UserQuestionDraftState::new(), None);
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 50, 12, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    // The long title moved into the body (border shows the fallback),
    // followed by its blank separator and then the question rows.
    assert!(text.contains("Question"), "{text}");
    let first_body = row_containing(&buffer, "Body 0").unwrap();
    assert_eq!(
        first_body,
        popup.y + 4,
        "two title rows and the blank\n{text}"
    );
    assert!(interior_row_is_blank(&buffer, first_body - 1), "{text}");
    let body_hit = hits.approval_body.expect("scrollable wrapped title");
    assert_eq!(body_hit.text_area.y, popup.y + 1, "{text}");

    // Scrolling to the second title row puts the separator at the top of
    // the viewport, still immediately before the question text.
    state.question_position = (0, 44);
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 50, 12, None);
    let text = buffer_to_text(&buffer);
    let body_hit = hits.approval_body.expect("scrollable wrapped title");
    let scrolled_first = row_containing(&buffer, "Body 0").unwrap();
    assert_eq!(scrolled_first, body_hit.text_area.y + 1, "{text}");
    assert!(
        interior_row_is_blank(&buffer, body_hit.text_area.y),
        "separator scrolled with the title\n{text}"
    );
}

#[test]
fn border_title_separator_is_fixed_while_question_scrolls() {
    let mut question = text_only_dialog(
        None,
        vec![
            UserQuestionOption {
                label: "Alpha".to_owned(),
                description: "First choice".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Other".to_owned(),
                description: "Write a custom answer".to_owned(),
                recommended: false,
            },
        ],
    );
    question.question = (0..20)
        .map(|index| format!("Prompt {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut closed = crate::tui::explain::Panel::default();
    let mut state =
        UserQuestionUiState::new(question.key.clone(), UserQuestionDraftState::new(), None);
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 100, 12, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    let first = row_containing(&buffer, "Prompt 00").unwrap();
    assert_eq!(first, popup.y + 2, "{text}");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(
        alpha,
        first + 4,
        "three visible prompt rows then the blank\n{text}"
    );
    assert!(interior_row_is_blank(&buffer, alpha - 1), "{text}");
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let other = row_containing(&buffer, "Other").unwrap();
    assert_eq!(
        other + 1,
        bottom_blank,
        "blank row between the last choice and bottom border\n{text}"
    );
    assert!(
        buffer_row_text(&buffer, popup.y + popup.height - 1, popup.x, popup.width)
            .contains("PgUp/PgDn"),
        "{text}"
    );
    let body_hit = hits.approval_body.expect("overflowing question");
    assert_eq!(
        body_hit.text_area.y,
        popup.y + 2,
        "viewport excludes the fixed blank\n{text}"
    );
    assert_eq!(body_hit.text_area.height, 3, "{text}");

    state.question_position = (5, 0);
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 100, 12, None);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Prompt 00"), "{text}");
    assert!(text.contains("Prompt 04"), "{text}");
    assert!(
        interior_row_is_blank(&buffer, popup.y + 1),
        "fixed blank does not scroll\n{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, popup.y + popup.height - 2),
        "{text}"
    );
    let body_hit = hits.approval_body.expect("overflowing question");
    assert_eq!(body_hit.text_area.y, popup.y + 2, "{text}");
    assert!(text.contains("5\u{2013}7 of 20"), "{text}");
}

#[test]
fn constrained_heights_drop_title_separator_then_answer_separator() {
    let question = explain_render_question();
    let mut closed = crate::tui::explain::Panel::default();

    // All three separators fit beside one prompt row and the selected choice.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 50, 9);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 7), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(choose, popup.y + 2, "{text}");
    assert_eq!(alpha, choose + 2, "{text}");
    assert!(
        interior_row_is_blank(&buffer, popup.y + popup.height - 2),
        "{text}"
    );
    assert!(!text.contains("Other"), "{text}");

    // One row less: the bottom separator drops first; title and answer
    // separators remain, and the choice sits directly above the border.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 50, 8);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 6), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(choose, popup.y + 2, "{text}");
    assert_eq!(alpha, choose + 2, "{text}");
    assert_eq!(
        alpha,
        popup.y + popup.height - 2,
        "no bottom separator\n{text}"
    );
    assert!(!text.contains("Other"), "{text}");

    // One row less: the title separator drops second; the answer separator
    // and the choice remain.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 50, 7);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 5), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(choose, popup.y + 1, "{text}");
    assert_eq!(alpha, choose + 2, "answer separator remains\n{text}");

    // One row less again: the answer separator drops last; the choice remains.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 50, 6);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (41, 4), "{text}");
    let choose = row_containing(&buffer, "Choose wisely?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(choose, popup.y + 1, "{text}");
    assert_eq!(alpha, choose + 1, "no separator above the choice\n{text}");
    assert!((popup.y + 1..popup.y + popup.height - 1).all(|y| !interior_row_is_blank(&buffer, y)));
}

#[test]
fn hidden_waiting_placeholder_has_no_separator_or_placeholder_row() {
    let mut waiting = text_only_dialog(None, Vec::new());
    waiting.question = "Working on it?".to_owned();
    let mut closed = crate::tui::explain::Panel::default();

    // The single title-to-answer separator collapses at the minimum
    // layout, leaving the prompt and the placeholder adjacent.
    let (buffer, _) = render_explain_panel(&mut closed, &waiting, 50, 5);
    let text = buffer_to_text(&buffer);
    let prompt = row_containing(&buffer, "Working on it?").unwrap();
    let placeholder = row_containing(&buffer, "Waiting for user input.").unwrap();
    assert_eq!(placeholder, prompt + 1, "{text}");

    // Below even that minimum the placeholder hides entirely.
    let (buffer, _) = render_explain_panel(&mut closed, &waiting, 50, 3);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Working on it?"), "{text}");
    assert!(!text.contains("Waiting for user input."), "{text}");
}

fn render_permission_dialog(
    question: &UserQuestionDialog,
    state: Option<&mut UserQuestionUiState>,
    width: u16,
    height: u16,
    card_area: Option<Rect>,
) -> (Buffer, UserQuestionDialogHits) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut reading = DialogReading::default();
    let mut hits = None;
    let anchor = card_area.map(|card_area| DialogAnchor {
        task_card: true,
        card_area,
        connector_style: ratatui::style::Style::default(),
        ownership_arrow: true,
        subtask_indicator: None,
    });
    terminal
        .draw(|frame| {
            hits = Some(render_user_question_dialog(
                frame,
                frame.area(),
                question,
                UserQuestionDialogRenderOptions {
                    images: None,
                    state_dir: None,
                    plan_visual: None,
                    panel: None,
                    feedback: None,
                    state,
                    reading: &mut reading,
                    selection: None,
                    has_active_tasks: false,
                    palette: ThemePalette::default(),
                    icon_mode: IconMode::Unicode,
                    anchor,
                    focused_approval_button: None,
                },
            ));
        })
        .unwrap();
    (terminal.backend().buffer().clone(), hits.unwrap())
}

fn permission_dialog(kind: HarnessQuestionKind) -> UserQuestionDialog {
    let (question, options) = match kind {
        HarnessQuestionKind::AcpPermission => (
            "OpenCode requests permission\n{\"title\":\"git status\"}".to_owned(),
            vec![
                UserQuestionOption {
                    label: "Allow".to_owned(),
                    description: "Run once".to_owned(),
                    recommended: false,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "Reject".to_owned(),
                    recommended: false,
                },
            ],
        ),
        HarnessQuestionKind::CodexAppServerApproval => (
            "Approve Codex command?\nRun command in workspace".to_owned(),
            vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "Run it".to_owned(),
                    recommended: false,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "Reject".to_owned(),
                    recommended: false,
                },
            ],
        ),
        HarnessQuestionKind::MusePermission => (
            "Muse permission for exec\nsubject\nAnswer with museRequest and a one-based index."
                .to_owned(),
            vec![
                UserQuestionOption {
                    label: "approved".to_owned(),
                    description: "Once".to_owned(),
                    recommended: false,
                },
                UserQuestionOption {
                    label: "denied".to_owned(),
                    description: "Once".to_owned(),
                    recommended: false,
                },
            ],
        ),
        other => panic!("expected a permission kind, got {other:?}"),
    };
    let mut dialog = text_only_dialog(Some(kind), options);
    dialog.question = question;
    dialog
}

#[test]
fn permission_dialogs_share_spaced_content_sized_layout() {
    for (kind, border_title, body_text, first_choice, second_choice) in [
        (
            HarnessQuestionKind::AcpPermission,
            "OpenCode requests permission",
            "{\"title\":\"git status\"}",
            "Allow",
            "Deny",
        ),
        (
            HarnessQuestionKind::CodexAppServerApproval,
            "Approve Codex command?",
            "Run command in workspace",
            "Approve",
            "Deny",
        ),
        (
            HarnessQuestionKind::MusePermission,
            "Muse permission for exec",
            "subject",
            "approved: Once",
            "denied: Once",
        ),
    ] {
        let question = permission_dialog(kind);
        assert!(ordinary_question_spacing_eligible(&question), "{kind:?}");
        assert!(permission_question_dialog(&question), "{kind:?}");
        let (buffer, hits) = render_permission_dialog(&question, None, 100, 30, None);
        let text = buffer_to_text(&buffer);
        let popup = popup_rect_from_buffer(&buffer);
        assert_eq!((popup.width, popup.height), (40, 8), "{kind:?}\n{text}");
        let top = buffer_row_text(&buffer, popup.y, popup.x, popup.width);
        assert!(top.contains(border_title), "{kind:?} top={top:?}\n{text}");
        assert!(
            interior_row_is_blank(&buffer, popup.y + 1),
            "{kind:?}\n{text}"
        );
        let body_row = buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2);
        assert!(
            body_row.contains(body_text),
            "{kind:?} body={body_row:?}\n{text}"
        );
        assert!(
            interior_row_is_blank(&buffer, popup.y + 3),
            "{kind:?}\n{text}"
        );
        assert_eq!(hits.option_hits.len(), 2, "{kind:?}\n{text}");
        for (index, expected) in [(0, first_choice), (1, second_choice)] {
            let hit = &hits.option_hits[index];
            assert_eq!(
                hit.area,
                Rect::new(popup.x + 3, popup.y + 4 + index as u16, popup.width - 6, 1),
                "{kind:?} option {index}\n{text}"
            );
            let row = buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width);
            assert!(
                row.contains(expected),
                "{kind:?} option {index} row={row:?}\n{text}"
            );
        }
        assert!(
            interior_row_is_blank(&buffer, popup.y + 6),
            "{kind:?}\n{text}"
        );
        assert!(
            !interior_row_is_blank(&buffer, popup.y + 7),
            "{kind:?} bottom border\n{text}"
        );
        for hit in &hits.option_hits {
            assert!(
                ![popup.y + 1, popup.y + 3, popup.y + 6].contains(&hit.area.y),
                "{kind:?} option hit overlaps a blank separator\n{text}"
            );
        }
    }

    // Ordinary Q&A shares the three-separator layout (including the bottom
    // blank row) while remaining distinct from permission dialogs.
    let mut ordinary = text_only_dialog(
        Some(HarnessQuestionKind::AcpOpenCodeQuestion {
            other_index: Some(1),
            multi: false,
        }),
        vec![
            UserQuestionOption {
                label: "Alpha".to_owned(),
                description: "First choice".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Beta".to_owned(),
                description: "Second choice".to_owned(),
                recommended: false,
            },
        ],
    );
    ordinary.question = "Ordinary Title\nOrdinary body".to_owned();
    assert!(ordinary_question_spacing_eligible(&ordinary));
    assert!(!permission_question_dialog(&ordinary));
    let (buffer, hits) = render_permission_dialog(&ordinary, None, 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 8, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2)
            .contains("Ordinary body"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert_eq!(hits.option_hits.len(), 2);
    assert_eq!(hits.option_hits[0].area.y, popup.y + 4, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 5, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 6), "{text}");
    assert_eq!(popup.y + 6, popup.y + popup.height - 2, "{text}");
    assert!(
        !interior_row_is_blank(&buffer, popup.y + popup.height - 1),
        "{text}"
    );

    // Approval presentations never use the ordinary renderer.
    let ordinary = explain_render_question();
    for presentation in [
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        UserQuestionPresentation::Failure {
            step: "implement".to_owned(),
        },
        UserQuestionPresentation::ConflictScopeApproval {
            step: "git".to_owned(),
        },
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
    ] {
        let mut approval = ordinary.clone();
        approval.presentation = presentation.clone();
        assert!(!ordinary_question_spacing_eligible(&approval));
        assert!(!permission_question_dialog(&approval));
        let mut permission_approval = permission_dialog(HarnessQuestionKind::AcpPermission);
        permission_approval.presentation = presentation;
        assert!(!ordinary_question_spacing_eligible(&permission_approval));
        assert!(!permission_question_dialog(&permission_approval));
    }
}

#[test]
fn acp_permission_details_toggle_and_scroll_keep_spacing() {
    let title = "cargo test --workspace --all-targets -q";
    let json_body = format!(
        "{{\n  \"title\": \"{title}\",\n  \"command\": \"{}\"\n}}",
        "x".repeat(160)
    );
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpPermission),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    question.question = format!("OpenCode requests permission\n{json_body}");
    let mut state = UserQuestionUiState::new(
        question.key.clone(),
        UserQuestionDraftState::new(),
        Some(title.to_owned()),
    );

    let (buffer, hits) = render_permission_dialog(&question, Some(&mut state), 100, 20, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (45, 8), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y, popup.x, popup.width).contains("[ D Details ]"),
        "{text}"
    );
    let toggle = hits.details_toggle.as_ref().expect("details toggle");
    assert_eq!(toggle.area.y, popup.y);
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2).contains(title),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 4, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 5, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 6), "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 7), "{text}");

    state.details_expanded = true;
    let (buffer, hits) = render_permission_dialog(&question, Some(&mut state), 100, 20, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert!(
        buffer_row_text(&buffer, popup.y, popup.x, popup.width).contains("[ D Hide ]"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    let command_row = row_containing(&buffer, title).expect("command title");
    assert_eq!(command_row, popup.y + 2, "{text}");
    let details_row = row_containing(&buffer, "Details").expect("details heading");
    assert_eq!(details_row, command_row + 2, "internal blank row\n{text}");
    assert!(
        interior_row_is_blank(&buffer, command_row + 1),
        "internal blank row\n{text}"
    );
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    let allow = hits.option_hits[0].area.y;
    let deny = hits.option_hits[1].area.y;
    assert_eq!(deny, allow + 1, "{text}");
    assert!(
        interior_row_is_blank(&buffer, allow - 1),
        "middle blank\n{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, deny + 1),
        "bottom blank\n{text}"
    );
    assert_eq!(deny + 2, popup.y + popup.height - 1, "{text}");

    let (_, hits) = render_permission_dialog(&question, Some(&mut state), 100, 12, None);
    let body = hits.approval_body.expect("scrollable expanded details");
    assert!(body.max_scroll > 0, "{body:?}");
    state.question_position = (7, 0);
    let (buffer, hits) = render_permission_dialog(&question, Some(&mut state), 100, 12, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (100, 10), "{text}");
    assert!(
        interior_row_is_blank(&buffer, popup.y + 1),
        "fixed top blank\n{text}"
    );
    let body = hits.approval_body.expect("scrolled body");
    assert!(body.scroll > 0, "{text}");
    assert_eq!(body.text_area.y, popup.y + 2, "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 6, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 7, "{text}");
    assert!(
        buffer_row_text(
            &buffer,
            hits.option_hits[0].area.y,
            hits.option_hits[0].area.x,
            hits.option_hits[0].area.width,
        )
        .contains("Allow"),
        "{text}"
    );
    assert!(
        buffer_row_text(
            &buffer,
            hits.option_hits[1].area.y,
            hits.option_hits[1].area.x,
            hits.option_hits[1].area.width,
        )
        .contains("Deny"),
        "{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, popup.y + 5),
        "middle blank\n{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, popup.y + 8),
        "bottom blank\n{text}"
    );
    assert_eq!(
        row_containing(&buffer, "PgUp/PgDn"),
        Some(popup.y + popup.height - 1),
        "{text}"
    );
}

#[test]
fn muse_permission_unifies_sizing_formatting_and_anchoring() {
    let token = "123e4567-e89b-12d3-a456-426614174000";
    let mut short = text_only_dialog(
        Some(HarnessQuestionKind::MusePermission),
        vec![
            UserQuestionOption {
                label: "approved — allow once".to_owned(),
                description: "Once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "denied — deny once".to_owned(),
                description: "Once".to_owned(),
                recommended: false,
            },
        ],
    );
    short.question = format!(
        "Muse permission for exec\nRun the workspace checks\nArguments: {{\"cmd\":\"echo ok\"}}\nAnswer with museRequest and a one-based index.\nRequest {token}"
    );
    let (buffer, hits) = render_permission_dialog(&short, None, 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup, Rect::new(30, 10, 40, 9), "{text}");
    assert!(!text.contains("Answer with museRequest"), "{text}");
    assert!(!text.contains(token), "{text}");
    assert!(!text.contains("Request "), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert_eq!(
        row_containing(&buffer, "Run the workspace checks"),
        Some(popup.y + 2),
        "{text}"
    );
    assert_eq!(
        row_containing(&buffer, "Arguments: {\"cmd\":\"echo ok\"}"),
        Some(popup.y + 3),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 4), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 5, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 6, "{text}");
    assert!(
        buffer_row_text(
            &buffer,
            hits.option_hits[0].area.y,
            hits.option_hits[0].area.x,
            hits.option_hits[0].area.width,
        )
        .contains("approved — allow once: Once"),
        "{text}"
    );
    assert!(
        buffer_row_text(
            &buffer,
            hits.option_hits[1].area.y,
            hits.option_hits[1].area.x,
            hits.option_hits[1].area.width,
        )
        .contains("denied — deny once: Once"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 7), "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 8), "{text}");

    let card_area = Rect::new(10, 12, 10, 3);
    let (buffer, _) = render_permission_dialog(&short, None, 100, 30, Some(card_area));
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(
        popup,
        Rect::new(22, 9, 40, 9),
        "{}",
        buffer_to_text(&buffer)
    );

    let mut long = short.clone();
    long.question = format!(
        "Muse permission for exec\nsubject\nArguments: {}\nAnswer with museRequest and a one-based index.",
        "a".repeat(2400)
    );
    let (buffer, hits) = render_permission_dialog(&long, None, 200, 16, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (120, 14), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    let body = hits.approval_body.expect("scrolling long Muse arguments");
    assert!(body.max_scroll > 0, "{body:?}");
    assert_eq!(body.text_area.y, popup.y + 2, "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 10, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 11, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 9), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 12), "{text}");
    assert_eq!(
        row_containing(&buffer, "PgUp/PgDn"),
        Some(popup.y + popup.height - 1),
        "{text}"
    );
}

#[test]
fn permission_dialogs_drop_bottom_then_title_then_answer_separators() {
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpPermission),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    question.question = format!(
        "OpenCode requests permission\n{}",
        (0..8)
            .map(|index| format!("Body line {index}"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    // 1 body row + 2 options + 3 blank rows = 6 interior rows (popup height 8).
    let (buffer, hits) = render_permission_dialog(&question, None, 100, 10, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (40, 8), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2).contains("Body line 0"),
        "{text}"
    );
    assert!(!text.contains("Body line 1"), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 4, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 5, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 6), "{text}");
    assert!(hits.approval_body.is_some(), "{text}");

    // One row tighter: the bottom blank row drops first.
    let (buffer, hits) = render_permission_dialog(&question, None, 100, 9, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (40, 7), "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2).contains("Body line 0"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 4, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 5, "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 6), "{text}");

    // Next the title blank row drops while the answer separator stays.
    let (buffer, hits) = render_permission_dialog(&question, None, 100, 8, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (40, 6), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 1, popup.x + 1, popup.width - 2).contains("Body line 0"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 2), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 3, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 4, "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 5), "{text}");

    // Next the body-to-options blank row drops; both choices stay visible.
    let (buffer, hits) = render_permission_dialog(&question, None, 100, 7, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (40, 5), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 1, popup.x + 1, popup.width - 2).contains("Body line 0"),
        "{text}"
    );
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 2, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 3, "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 4), "{text}");

    // Only one row tighter does the second choice truncate.
    let (buffer, hits) = render_permission_dialog(&question, None, 100, 6, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (40, 4), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 1, popup.x + 1, popup.width - 2).contains("Body line 0"),
        "{text}"
    );
    assert_eq!(hits.option_hits.len(), 1, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 2, "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y + 2, popup.x + 1, popup.width - 2).contains("Allow"),
        "{text}"
    );
    assert!(!text.contains("Deny"), "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 3), "{text}");
}

#[test]
fn permission_wrapped_title_empty_body_and_boundary_blanks() {
    let mut wrapped = text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerApproval),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    wrapped.question = format!(
        "{}\n{}",
        "T".repeat(60),
        (0..8)
            .map(|index| format!("Body {index}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let mut state =
        UserQuestionUiState::new(wrapped.key.clone(), UserQuestionDraftState::new(), None);
    let (buffer, hits) = render_permission_dialog(&wrapped, Some(&mut state), 50, 12, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (50, 10), "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y, popup.x, popup.width).contains("Permission"),
        "{text}"
    );
    assert_eq!(
        row_containing(&buffer, &"T".repeat(20)),
        Some(popup.y + 1),
        "wrapped title starts below the top border\n{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, popup.y + 3),
        "scrollable separator below wrapped title\n{text}"
    );
    assert_eq!(
        row_containing(&buffer, "Body 0"),
        Some(popup.y + 4),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 5), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 6, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 7, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 8), "{text}");
    assert_eq!(
        row_containing(&buffer, "PgUp/PgDn"),
        Some(popup.y + popup.height - 1),
        "{text}"
    );
    let body = hits.approval_body.expect("wrapped title scrolls");
    assert_eq!(body.text_area.y, popup.y + 1, "{text}");
    assert_eq!(body.text_area.height, 4, "{text}");

    state.question_position = (8, 0);
    let (buffer, hits) = render_permission_dialog(&wrapped, Some(&mut state), 50, 12, None);
    let text = buffer_to_text(&buffer);
    assert_eq!(
        row_containing(&buffer, "Body 6"),
        Some(popup.y + 3),
        "scrollable separator scrolled with the title\n{text}"
    );
    assert!(!interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert!(
        interior_row_is_blank(&buffer, popup.y + 5),
        "middle blank stays fixed\n{text}"
    );
    assert!(
        interior_row_is_blank(&buffer, popup.y + 8),
        "bottom blank stays fixed\n{text}"
    );
    assert_eq!(hits.option_hits.len(), 2, "{text}");

    // Empty permission body: one blank above the choices and one below.
    let mut empty = text_only_dialog(
        Some(HarnessQuestionKind::AcpPermission),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    empty.question = "OpenCode requests permission\n{}".to_owned();
    let mut empty_state = UserQuestionUiState::new(
        empty.key.clone(),
        UserQuestionDraftState::new(),
        Some(String::new()),
    );
    let (buffer, hits) = render_permission_dialog(&empty, Some(&mut empty_state), 100, 20, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 6, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert_eq!(hits.option_hits.len(), 2, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 2, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 3, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 4), "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 5), "{text}");

    // Bottom blank collapses first for an empty body.
    let (buffer, hits) = render_permission_dialog(&empty, Some(&mut empty_state), 100, 7, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 5, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 2, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 3, "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 4), "{text}");

    // Then the top/middle blank drops as well.
    let (buffer, hits) = render_permission_dialog(&empty, Some(&mut empty_state), 100, 6, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 4, "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 1, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 2, "{text}");
    assert!(!interior_row_is_blank(&buffer, popup.y + 3), "{text}");

    // Leading and trailing blank body lines collapse into the separators.
    let mut bounded = text_only_dialog(
        Some(HarnessQuestionKind::CodexAppServerApproval),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    bounded.question = "\n\nCommand line\n\n".to_owned();
    let (buffer, hits) = render_permission_dialog(&bounded, None, 100, 20, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 8, "{text}");
    assert!(
        buffer_row_text(&buffer, popup.y, popup.x, popup.width).contains("Permission"),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 1), "{text}");
    assert_eq!(
        row_containing(&buffer, "Command line"),
        Some(popup.y + 2),
        "{text}"
    );
    assert!(interior_row_is_blank(&buffer, popup.y + 3), "{text}");
    assert_eq!(hits.option_hits[0].area.y, popup.y + 4, "{text}");
    assert_eq!(hits.option_hits[1].area.y, popup.y + 5, "{text}");
    assert!(interior_row_is_blank(&buffer, popup.y + 6), "{text}");
}

#[test]
fn permission_dialog_repaints_without_io() {
    let title = "cargo test --workspace --all-targets -q";
    let json_body = format!(
        "{{\n  \"title\": \"{title}\",\n  \"command\": \"{}\"\n}}",
        "x".repeat(160)
    );
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpPermission),
        vec![
            UserQuestionOption {
                label: "Allow".to_owned(),
                description: "Run once".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Deny".to_owned(),
                description: "Reject".to_owned(),
                recommended: false,
            },
        ],
    );
    question.question = format!("OpenCode requests permission\n{json_body}");
    let mut state = UserQuestionUiState::new(
        question.key.clone(),
        UserQuestionDraftState::new(),
        Some(title.to_owned()),
    );
    let _guard = crate::tui::guarded_fs::forbid_io();
    let backend = TestBackend::new(100, 12);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut reading = DialogReading::default();
    let mut draw = |state: &mut UserQuestionUiState| -> UserQuestionDialogHits {
        let mut hits = None;
        terminal
            .draw(|frame| {
                hits = Some(render_user_question_dialog(
                    frame,
                    frame.area(),
                    &question,
                    UserQuestionDialogRenderOptions {
                        images: None,
                        state_dir: None,
                        plan_visual: None,
                        panel: None,
                        feedback: None,
                        state: Some(state),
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
        hits.unwrap()
    };

    let collapsed_cold = draw(&mut state);
    let collapsed_warm = draw(&mut state);
    assert_eq!(collapsed_cold.option_hits.len(), 2);
    assert_eq!(
        collapsed_cold.option_hits[0].area,
        collapsed_warm.option_hits[0].area
    );

    state.details_expanded = true;
    let expanded_cold = draw(&mut state);
    let expanded_warm = draw(&mut state);
    assert_eq!(expanded_cold.option_hits.len(), 2);
    assert_eq!(
        expanded_cold.option_hits[1].area,
        expanded_warm.option_hits[1].area
    );
    assert!(expanded_cold.approval_body.is_some());

    let last_start = state.question_row_starts.last().copied();
    if let Some(start) = last_start {
        state.question_position = start;
    }
    let scrolled_cold = draw(&mut state);
    let scrolled_warm = draw(&mut state);
    assert_eq!(scrolled_cold.option_hits.len(), 2);
    assert_eq!(
        scrolled_cold.option_hits[0].area,
        scrolled_warm.option_hits[0].area
    );
    let body = scrolled_warm
        .approval_body
        .expect("expanded details scroll while repainting");
    assert!(body.scroll > 0);
}

fn choice_option(label: &str, description: &str) -> UserQuestionOption {
    UserQuestionOption {
        label: label.to_owned(),
        description: description.to_owned(),
        recommended: false,
    }
}

fn multi_select_hint_question() -> UserQuestionDialog {
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: Some(2),
            multi: true,
        }),
        vec![
            choice_option("Alpha", "First"),
            choice_option("Beta", "Second"),
            choice_option("Other", "Custom"),
        ],
    );
    question.question = "Choose options?".to_owned();
    question
}

#[test]
fn ordinary_answer_shapes_keep_blank_row_above_bottom_border() {
    let mut closed = crate::tui::explain::Panel::default();

    // Standard single-select choices: the row below the last choice is blank
    // and excluded from option hits.
    let question = explain_render_question();
    let (buffer, hits) = render_explain_panel(&mut closed, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let last_option_bottom = hits
        .option_hits
        .iter()
        .map(|hit| hit.area.y + hit.area.height)
        .max()
        .unwrap();
    assert_eq!(last_option_bottom, bottom_blank, "{text}");
    assert!(
        hits.option_hits
            .iter()
            .all(|hit| { !(hit.area.y..hit.area.y + hit.area.height).contains(&bottom_blank) }),
        "{text}"
    );

    // A wrapped multi-line last option still ends above the blank row.
    let mut wrapped = explain_render_question();
    wrapped.options[1].description = "x".repeat(120);
    let mut state =
        UserQuestionUiState::new(wrapped.key.clone(), UserQuestionDraftState::new(), None);
    state.selected_option = 1;
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &wrapped, Some(&mut state), 50, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let last_hit = hits
        .option_hits
        .iter()
        .max_by_key(|hit| hit.area.y + hit.area.height)
        .expect("option hits");
    assert!(last_hit.area.height > 1, "wrapped option rows\n{text}");
    assert_eq!(
        last_hit.area.y + last_hit.area.height,
        bottom_blank,
        "{text}"
    );

    // Text-only free-form answer box.
    let mut text_only = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: Some(0),
            multi: false,
        }),
        text_only_option("Other", "Write a custom answer", false),
    );
    text_only.question = "Type answer?".to_owned();
    let mut state =
        UserQuestionUiState::new(text_only.key.clone(), UserQuestionDraftState::new(), None);
    state.notes.caret_epoch = std::time::Instant::now();
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &text_only, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert_eq!(popup.height, 10, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let cursor = hits.cursor_target.expect("visible text cursor");
    assert_eq!(
        cursor.y + 2,
        bottom_blank,
        "one blank row below the three-row editor box\n{text}"
    );

    // Non-text-only Other editor.
    let editing = explain_render_question();
    let mut state =
        UserQuestionUiState::new(editing.key.clone(), UserQuestionDraftState::new(), None);
    state.editing_notes = true;
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &editing, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert_eq!(popup.height, 12, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let label = row_containing(&buffer, "Your answer  Up/Down select").unwrap();
    assert!(label + 3 < bottom_blank, "{text}");
    let cursor = hits.cursor_target.expect("editor cursor");
    assert!(cursor.y < bottom_blank, "{text}");

    // Details (optional) editor.
    let mut details = explain_render_question();
    details.question_kind = None;
    let mut state =
        UserQuestionUiState::new(details.key.clone(), UserQuestionDraftState::new(), None);
    state.editing_notes = true;
    let (buffer, _) =
        render_explain_panel_with_state(&mut closed, &details, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert_eq!(popup.height, 12, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let label = row_containing(&buffer, "Details (optional)  Up/Down select").unwrap();
    assert!(label + 3 < bottom_blank, "{text}");

    // ACP form question with its free-form answer box.
    let mut form = text_only_dialog(
        Some(HarnessQuestionKind::AcpForm),
        text_only_option("Submit form", "Enter a JSON object in the notes", false),
    );
    form.question = "Form Title\nFill this form?".to_owned();
    let mut state = UserQuestionUiState::new(form.key.clone(), UserQuestionDraftState::new(), None);
    state.notes.caret_epoch = std::time::Instant::now();
    let (buffer, hits) =
        render_explain_panel_with_state(&mut closed, &form, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert_eq!(popup.height, 10, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    let submit = row_containing(&buffer, "Submit form").unwrap();
    assert!(submit < bottom_blank, "{text}");
    let cursor = hits.cursor_target.expect("form editor cursor");
    assert_eq!(
        cursor.y + 2,
        bottom_blank,
        "one blank row below the form answer box\n{text}"
    );

    // Waiting placeholder as the answer block.
    let mut waiting = text_only_dialog(None, Vec::new());
    waiting.question = "Working on it?".to_owned();
    let (buffer, _) = render_explain_panel(&mut closed, &waiting, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert_eq!(popup.height, 7, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        row_containing(&buffer, "Waiting for user input."),
        Some(bottom_blank - 1),
        "{text}"
    );

    // Hidden waiting placeholder on an ultra-tiny height leaves no dangling
    // bottom blank row: the room is too small to reserve one.
    let (buffer, _) = render_explain_panel(&mut closed, &waiting, 50, 3);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 3, "{text}");
    assert!(text.contains("Working on it?"), "{text}");
    assert!(!text.contains("Waiting for user input."), "{text}");
    assert_eq!(row_containing(&buffer, "Working on it?"), Some(popup.y + 1));
    assert!(!interior_row_is_blank(&buffer, popup.y + 1), "{text}");

    // Anchored dialog with the bottom-border subtask indicator keeps the
    // blank row between the answer block and the border carrying the label.
    let anchor = DialogAnchor {
        task_card: true,
        card_area: Rect::new(2, 2, 20, 5),
        connector_style: ratatui::style::Style::default(),
        ownership_arrow: true,
        subtask_indicator: Some(DialogSubtaskIndicator { index: 1, total: 3 }),
    };
    let (buffer, hits) =
        render_explain_panel_with_anchor(&mut closed, &question, None, 100, 24, Some(anchor));
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(
        row_containing(&buffer, "Subtask 1/3"),
        Some(popup.y + popup.height - 1),
        "{text}"
    );
    let last_option_bottom = hits
        .option_hits
        .iter()
        .map(|hit| hit.area.y + hit.area.height)
        .max()
        .unwrap();
    assert_eq!(last_option_bottom, bottom_blank, "{text}");
}

#[test]
fn ordinary_bottom_blank_row_ignores_option_clicks() {
    let (_temp, root) = temp_root();
    let (mut app, _identity) = explain_test_app(
        root,
        "Choose wisely?",
        crate::tui::explain::Panel::default(),
    );
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let region = app
        .layout
        .question_region_hit
        .clone()
        .expect("question region hit");
    let bottom_blank = region.area.bottom();
    assert!(
        (region.area.x..region.area.x + region.area.width)
            .all(|x| matches!(buffer[(x, bottom_blank)].symbol(), " " | "│")),
        "blank row above the bottom border\n{text}"
    );
    let hits = app.layout.user_question_option_hits.clone();
    assert!(!hits.is_empty(), "{text}");
    assert!(
        hits.iter()
            .all(|hit| !(hit.area.y..hit.area.y + hit.area.height).contains(&bottom_blank)),
        "{text}"
    );
    let column = region.area.x + region.area.width / 2;
    assert!(
        app.user_question_option_hit_at(column, bottom_blank)
            .is_none(),
        "blank row is excluded from option hit areas\n{text}"
    );
    let dialog = app
        .pending_user_question_dialog()
        .expect("pending question dialog");
    let before = app.ensure_user_question_state(&dialog).selected_option;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        column,
        bottom_blank,
    ));
    assert_eq!(
        app.user_question_state.as_ref().unwrap().selected_option,
        before
    );
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn multi_select_hint_framing_and_collapse_order() {
    let mut closed = crate::tui::explain::Panel::default();
    let question = multi_select_hint_question();

    // Natural layout: blank rows frame the hint on both sides.
    let (buffer, hits) = render_explain_panel(&mut closed, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 11, "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, hint - 1), "{text}");
    assert!(interior_row_is_blank(&buffer, hint + 1), "{text}");
    assert_eq!(hint + 1, bottom_blank, "{text}");
    let last_option_bottom = hits
        .option_hits
        .iter()
        .map(|hit| hit.area.y + hit.area.height)
        .max()
        .unwrap();
    assert_eq!(last_option_bottom, hint - 1, "{text}");

    // With the Other editor open, the hint separator still sits between the
    // editor block and the hint, with the bottom separator below the hint.
    let mut state =
        UserQuestionUiState::new(question.key.clone(), UserQuestionDraftState::new(), None);
    state.selected_option = 2;
    state.editing_notes = true;
    state.notes.caret_epoch = std::time::Instant::now();
    let (buffer, _) =
        render_explain_panel_with_state(&mut closed, &question, Some(&mut state), 100, 30, None);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 15, "{text}");
    assert!(text.contains("Your answer  Up/Down select"), "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, hint - 1), "{text}");
    assert!(interior_row_is_blank(&buffer, hint + 1), "{text}");
    assert_eq!(hint + 1, bottom_blank, "{text}");

    // Height 12 still fits all three separators and the hint while clipping a
    // non-selected option inside the scrolling viewport.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 12);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 10, "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    assert!(interior_row_is_blank(&buffer, hint - 1), "{text}");
    assert_eq!(hint + 1, popup.y + popup.height - 2, "{text}");
    assert!(
        interior_row_is_blank(&buffer, popup.y + popup.height - 2),
        "{text}"
    );
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    assert_eq!(prompt, popup.y + 2, "{text}");

    // Height 10: the bottom separator drops first; hint separator + hint
    // and the title/answer separators remain.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 10);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 8, "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    assert_eq!(
        hint,
        popup.y + popup.height - 2,
        "no bottom separator\n{text}"
    );
    assert!(interior_row_is_blank(&buffer, hint - 1), "{text}");
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(prompt, popup.y + 2, "title separator remains\n{text}");
    assert_eq!(alpha, prompt + 2, "answer separator remains\n{text}");
    assert_eq!(
        alpha + 1,
        hint - 1,
        "hint separator remains between answer and hint\n{text}"
    );
    assert!(!text.contains("Beta"), "{text}");
    assert!(!text.contains("Other"), "{text}");

    // Height 9: the hint separator drops second; the hint stays visible.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 9);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 7, "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    assert_eq!(hint, popup.y + popup.height - 2, "{text}");
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(prompt, popup.y + 2, "{text}");
    assert_eq!(alpha, prompt + 2, "{text}");
    assert_eq!(alpha + 1, hint, "no blank hint separator\n{text}");

    // Height 8: the hint drops third; title separator and answer separator
    // remain.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 8);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 6, "{text}");
    assert!(!text.contains("Space toggles"), "{text}");
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(prompt, popup.y + 2, "title separator remains\n{text}");
    assert_eq!(alpha, prompt + 2, "answer separator remains\n{text}");
    assert_eq!(
        alpha,
        popup.y + popup.height - 2,
        "option fills the final interior row\n{text}"
    );

    // Height 7: the title separator drops fourth; answer separator remains.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 7);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 5, "{text}");
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(prompt, popup.y + 1, "no title separator\n{text}");
    assert!(interior_row_is_blank(&buffer, prompt + 1), "{text}");
    assert_eq!(alpha, prompt + 2, "answer separator remains\n{text}");
    assert_eq!(alpha, popup.y + popup.height - 2, "{text}");

    // Height 6: the answer separator drops last; prompt and choice remain.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 100, 6);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 4, "{text}");
    let prompt = row_containing(&buffer, "Choose options?").unwrap();
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(prompt, popup.y + 1, "{text}");
    assert_eq!(alpha, prompt + 1, "no answer separator\n{text}");
    assert!((popup.y + 1..popup.y + popup.height - 1).all(|y| !interior_row_is_blank(&buffer, y)));
}

#[test]
fn multi_select_hint_and_explain_panel_have_single_blanks() {
    let question = multi_select_hint_question();
    let mut panel = crate::tui::explain::Panel::with_text_for_test("Explain one\nExplain two");
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 100, 30);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 14, "{text}");
    let hint = row_containing(&buffer, "Space toggles").unwrap();
    let first_expl = row_containing(&buffer, "Explain one").unwrap();
    let last_expl = row_containing(&buffer, "Explain two").unwrap();
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, hint - 1), "{text}");
    let last_option_bottom = hits
        .option_hits
        .iter()
        .map(|hit| hit.area.y + hit.area.height)
        .max()
        .unwrap();
    assert_eq!(last_option_bottom, hint - 1, "{text}");
    assert!(interior_row_is_blank(&buffer, hint + 1), "{text}");
    assert_eq!(
        first_expl,
        hint + 2,
        "exactly one separation row between hint and explanation\n{text}"
    );
    let explanation = hits.explanation.as_ref().expect("explanation hit");
    assert_eq!(explanation.area.y, first_expl, "{text}");
    assert_eq!(
        explanation.area.y + explanation.area.height,
        bottom_blank,
        "{text}"
    );
    assert_eq!(last_expl + 1, bottom_blank, "{text}");
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
}

#[test]
fn multi_select_widens_to_keep_hint_without_hint_separator() {
    let mut question = text_only_dialog(
        Some(HarnessQuestionKind::AcpQuestion {
            other_index: None,
            multi: true,
        }),
        vec![choice_option("Alpha", ""), choice_option("Beta", "")],
    );
    question.question = "Pick?".to_owned();
    let long_explanation = "x".repeat(120);
    let mut closed = crate::tui::explain::Panel::with_text_for_test(&long_explanation);

    // At the 40-column preferred width the explanation wraps to four rows,
    // leaving too little room for the hint at the constrained height.
    let mut narrow = crate::tui::explain::Panel::with_text_for_test(&long_explanation);
    let (buffer, _) = render_explain_panel(&mut narrow, &question, 40, 13);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.width, 40, "{text}");
    assert!(!text.contains("Space toggles"), "{text}");

    // Allowing a wider candidate width lets the explanation wrap to three
    // rows; the hint is kept without its preceding separator rather than
    // hiding the hint entirely.
    let (buffer, _) = render_explain_panel(&mut closed, &question, 60, 13);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!((popup.width, popup.height), (46, 11), "{text}");
    let hint = row_containing(&buffer, "Space toggles").expect("hint kept");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    assert_eq!(alpha + 1, hint, "hint kept without hint separator\n{text}");
    let first_expl = row_containing(&buffer, "xxx").unwrap();
    assert!(interior_row_is_blank(&buffer, hint + 1), "{text}");
    assert_eq!(first_expl, hint + 2, "{text}");
    assert_eq!(
        popup.y + popup.height - 2,
        row_containing(&buffer, "xxx").unwrap() + 2,
        "{text}"
    );
}

#[test]
fn inline_explain_bottom_blank_row_and_cramped_degradation() {
    let question = explain_render_question();

    // Height 14 has inner_rows == all_q + separation + reserve: the bottom
    // separator, separation row, and 3-row Explain reserve all fit.
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 100, 14);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 12, "{text}");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    let first = row_containing(&buffer, "Row 00").unwrap();
    let bottom_blank = popup.y + popup.height - 2;
    assert!(interior_row_is_blank(&buffer, bottom_blank), "{text}");
    assert_eq!(first, alpha + 2, "separation row remains\n{text}");
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 3, "{text}");
    assert_eq!(
        explanation.area.y + explanation.area.height,
        bottom_blank,
        "bottom blank is excluded from the explanation area\n{text}"
    );
    assert!(text.contains("PgUp/PgDn"), "{text}");

    // Height 13: inner_rows == title_and_answer_q + separation + reserve,
    // one row short of the all-separator split. The bottom separator drops
    // first while the separation row and 3-row reserve stay intact.
    let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
    let (buffer, hits) = render_explain_panel(&mut panel, &question, 100, 13);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    assert_eq!(popup.height, 11, "{text}");
    let alpha = row_containing(&buffer, "Alpha").unwrap();
    let first = row_containing(&buffer, "Row 00").unwrap();
    assert!(interior_row_is_blank(&buffer, alpha + 1), "{text}");
    assert_eq!(
        first,
        alpha + 2,
        "separation row survives the bottom-separator drop\n{text}"
    );
    let explanation = hits.explanation.as_ref().unwrap();
    assert_eq!(explanation.viewport_height, 3, "{text}");
    assert_eq!(explanation.area.height, 4, "{text}");
    let range = row_containing(&buffer, "PgUp/PgDn").unwrap();
    assert_eq!(range, popup.y + popup.height - 2, "no bottom blank\n{text}");
    assert_eq!(
        explanation.area.y + explanation.area.height,
        popup.y + popup.height - 1,
        "{text}"
    );

    // Below that threshold the extreme branch drops the separation row and
    // keeps the bottom separator at zero at every step.
    for height in (8..=12).rev() {
        let mut panel = crate::tui::explain::Panel::with_text_for_test(&numbered_rows(40));
        let (buffer, _) = render_explain_panel(&mut panel, &question, 100, height);
        let text = buffer_to_text(&buffer);
        let popup = popup_rect_from_buffer(&buffer);
        let last_interior = popup.y + popup.height - 2;
        assert!(
            !interior_row_is_blank(&buffer, last_interior),
            "bottom separator stays collapsed at height {height}\n{text}"
        );
    }
}

fn explain_png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn store_test_explain_diagram(
    root: &Utf8Path,
    visual_id: uuid::Uuid,
    width: u32,
    height: u32,
    caption: &str,
) -> crate::explain_visual_store::ExplainDiagramSlot {
    let prepared = crate::explain_visual_store::prepare_workspace(root, visual_id, "{}").unwrap();
    fs::write(
        prepared.images_dir.join("diagram.png"),
        explain_png_bytes(width, height, [40, 140, 220, 255]),
    )
    .unwrap();
    let slot = crate::explain_visual_store::ingest_diagram(
        root,
        visual_id,
        &prepared.images_dir,
        Some(("images/diagram.png", caption)),
    );
    let record = crate::explain_visual_store::ExplainVisualRecord {
        version: 1,
        id: visual_id,
        created_at: OffsetDateTime::now_utc(),
        cache_key: "test-key".into(),
        context_digest: "ctx".into(),
        prompt_hash: "prompt".into(),
        role_fingerprint: "role".into(),
        text: "Overview".into(),
        cost: "$0.01".into(),
        diagram: slot.clone(),
    };
    crate::explain_visual_store::save_record(root, &record).unwrap();
    prepared.cleanup();
    slot
}

async fn pump_explain_model_images(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    width: u16,
    height: u16,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        render_to_buffer(app, width, height);
        let msg = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("timed out waiting for ModelImage")
            .expect("channel closed");
        let is_image = matches!(msg, TuiMessage::ModelImage(_));
        app.handle_tui_message_with_sender(msg, app_tx);
        if is_image {
            return;
        }
    }
}

#[tokio::test]
async fn explain_diagram_renders_image_first_scrolls_opens_viewer_and_repaints_disk_free() {
    use crate::tui::markdown::navigation::Request as ViewerRequest;

    let (_temp, root) = temp_root();
    let visual_id = uuid::Uuid::new_v4();
    let diagram = store_test_explain_diagram(&root, visual_id, 320, 160, "Decision matrix");
    let asset_path = match &diagram {
        crate::explain_visual_store::ExplainDiagramSlot::Available(asset) => {
            crate::explain_visual_store::record_images_dir(&root, visual_id).join(&asset.filename)
        }
        other => panic!("expected available diagram, got {other:?}"),
    };

    let body = format!("Overview: choose carefully.\n\n{}", numbered_rows(20));
    let panel =
        crate::tui::explain::Panel::with_diagram_for_test(visual_id, &body, diagram.clone());
    let (mut app, id) = explain_test_app(root.clone(), "Choose wisely?", panel);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(app_tx.clone());
    app.images.mode = ModelImages::Blocks;

    // Warm the preview cache off the UI thread.
    pump_explain_model_images(&mut app, &app_tx, &mut app_rx, 100, 30).await;

    // Disk-free repainting regression: cold/warm renders, scrolling, resizing,
    // and typing notes must perform zero UI-thread disk I/O.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Hide"), "minimal header with Hide\n{text}");
        assert!(!text.contains("Re-run"), "no Re-run button\n{text}");
        assert!(text.contains("Decision matr"), "{text}");
        assert!(text.contains("Click or O to open"), "{text}");
        let expl = app
            .layout
            .explanation_hit
            .as_ref()
            .expect("explanation hit");
        let caption_row = row_containing(&buffer, "Decision matr").unwrap();
        let overview_row = row_containing(&buffer, "Overview: choose carefully.").unwrap();
        assert!(
            expl.text_area.y < caption_row && caption_row < overview_row,
            "diagram (y={}) must appear above caption ({caption_row}) and text ({overview_row})\n{text}",
            expl.text_area.y
        );
        // Verify half-block image cells painted at row 0 of the explanation viewport.
        let mut painted_blocks = 0usize;
        for y in expl.text_area.y..caption_row {
            for x in expl.text_area.x..expl.text_area.right() {
                if buffer[(x, y)].symbol() == "▀" {
                    painted_blocks += 1;
                }
            }
        }
        assert!(
            painted_blocks > 0,
            "expected half-block diagram cells\n{text}"
        );
        // Verify diagram height respects <= 75% of explanation viewport.
        let diagram_height = usize::from(caption_row - expl.text_area.y);
        assert!(
            diagram_height <= (expl.viewport_height * 3 / 4).max(1),
            "diagram height {diagram_height} exceeded 75% of viewport {}",
            expl.viewport_height
        );

        // Unified scrolling with PageDown and mouse wheel moves smoothly from
        // diagram into text and preserves anchored reading position across resize/hide/reopen.
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let scrolled = render_to_buffer(&mut app, 100, 30);
        let scrolled_text = buffer_to_text(&scrolled);
        assert!(
            scrolled_text.contains("Row 10") || scrolled_text.contains("Row 08"),
            "{scrolled_text}"
        );
        let saved_anchor = app.explanations[&id].anchor;
        assert!(matches!(
            saved_anchor,
            crate::tui::explain::PanelAnchor::Text(..)
        ));

        // Resize, hide, and reopen preserve the anchored passage with zero disk I/O.
        let _ = render_to_buffer(&mut app, 120, 34);
        app.explanations.get_mut(&id).unwrap().close();
        app.explanations.get_mut(&id).unwrap().open = true;
        let reopened = render_to_buffer(&mut app, 100, 30);
        assert_eq!(app.explanations[&id].anchor, saved_anchor);
        assert!(
            buffer_to_text(&reopened).contains("Row "),
            "{}",
            buffer_to_text(&reopened)
        );

        // Scroll back to top via mouse wheel over explanation region.
        let hit_area = app.layout.explanation_hit.as_ref().unwrap().area;
        for _ in 0..20 {
            app.handle_mouse_event_with_channels(
                mouse(MouseEventKind::ScrollUp, hit_area.x + 1, hit_area.y + 1),
                &app_tx,
                &log_tx,
            )
            .unwrap();
        }
        let top_buf = render_to_buffer(&mut app, 100, 30);
        assert_eq!(app.explanations[&id].offset, 0);
        assert!(buffer_to_text(&top_buf).contains("Decision matr"));
    }

    // Clicking the diagram opens the validated PNG in OS viewer without selecting any option.
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    let buffer = render_to_buffer(&mut app, 100, 30);
    let expl_area = app.layout.explanation_hit.as_ref().unwrap().text_area;
    let selected_before = app.user_question_state.as_ref().map(|s| s.selected_option);
    let click_x = expl_area.x + 1;
    let click_y = expl_area.y;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), click_x, click_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), click_x, click_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path.clone()),
        "{}",
        buffer_to_text(&buffer)
    );
    assert_eq!(
        app.user_question_state.as_ref().map(|s| s.selected_option),
        selected_before
    );

    // Clicking the caption/open-hint row in graphical mode also opens the validated PNG.
    let caption_row = row_containing(&buffer, "Decision matr").unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            click_x,
            caption_row,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), click_x, caption_row),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path.clone()),
        "clicking caption row must open diagram\n{}",
        buffer_to_text(&buffer)
    );
    assert_eq!(
        app.user_question_state.as_ref().map(|s| s.selected_option),
        selected_before
    );

    // Pressing `O` when not editing opens the PNG in OS viewer.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path.clone())
    );

    // While editing notes, plain `o` inserts text and `Alt+O` opens the PNG in OS viewer.
    app.user_question_state.as_mut().unwrap().editing_notes = true;
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.user_question_state.as_ref().unwrap().notes.text, "o");
    assert!(viewer_rx.try_recv().is_err());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::ALT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path.clone())
    );

    // Labels mode shows clickable `[image: Decision matrix]` above text without image blocks.
    app.user_question_state.as_mut().unwrap().editing_notes = false;
    app.images.mode = ModelImages::Labels;
    let labels_buf = render_to_buffer(&mut app, 100, 30);
    let labels_text = buffer_to_text(&labels_buf);
    assert!(
        labels_text.contains("[image: Decision matrix]"),
        "{labels_text}"
    );
    let label_row = row_containing(&labels_buf, "[image: Decision matrix]").unwrap();
    let text_row = row_containing(&labels_buf, "Overview: choose carefully.").unwrap();
    assert!(label_row < text_row, "{labels_text}");
    // Clicking the label row in Labels mode also opens the viewer.
    let label_x = app.layout.explanation_hit.as_ref().unwrap().text_area.x + 1;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), label_x, label_row),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), label_x, label_row),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path)
    );

    // Unavailable diagram degrades cleanly with `[diagram unavailable: …]` above text.
    let degraded = crate::tui::explain::Panel::with_diagram_for_test(
        uuid::Uuid::new_v4(),
        "Overview fallback text.",
        crate::explain_visual_store::ExplainDiagramSlot::Unavailable {
            original_relative_path: String::new(),
            caption: String::new(),
            reason: "No diagram was generated".into(),
        },
    );
    app.explanations.insert(id, degraded);
    app.images.mode = ModelImages::Auto;
    let fallback_buf = render_to_buffer(&mut app, 100, 30);
    let fallback_text = buffer_to_text(&fallback_buf);
    assert!(
        fallback_text.contains("[diagram unavailable: No diagram")
            && fallback_text.contains("was generated]"),
        "{fallback_text}"
    );
    assert!(
        row_containing(&fallback_buf, "[diagram unavailable:").unwrap()
            < row_containing(&fallback_buf, "Overview fallback text.").unwrap(),
        "{fallback_text}"
    );
}

#[test]
fn overflowing_image_backed_explain_receives_half_height_budget_preserving_question_controls() {
    let (_temp, root) = temp_root();
    let visual_id = uuid::Uuid::new_v4();
    let diagram = store_test_explain_diagram(&root, visual_id, 640, 480, "Architecture");
    let long_question = (0..25)
        .map(|i| format!("Question line {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let panel = crate::tui::explain::Panel::with_diagram_for_test(
        visual_id,
        &format!("Overview\n\n{}", numbered_rows(25)),
        diagram,
    );
    let (mut app, _) = explain_test_app(root, &long_question, panel);
    app.images.mode = ModelImages::Blocks;
    let buffer = render_to_buffer(&mut app, 100, 32);
    let text = buffer_to_text(&buffer);
    let popup = popup_rect_from_buffer(&buffer);
    let inner_rows = usize::from(popup.height.saturating_sub(2));
    let expl = app
        .layout
        .explanation_hit
        .as_ref()
        .expect("explanation hit");
    // Prompt floor and active choice stay rendered while image-backed explanation
    // receives roughly half of the dialog height (instead of being starved to 3 rows).
    assert!(text.contains("Question line 00"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(
        expl.viewport_height >= inner_rows / 2 - 1,
        "expected ~50% height budget (inner_rows={inner_rows}, got viewport={})\n{text}",
        expl.viewport_height
    );
    assert!(text.contains("O open"), "{text}");
}

#[tokio::test]
async fn explain_diagram_decode_failure_is_stable_across_resizes_and_disk_free() {
    let (_temp, root) = temp_root();
    let visual_id = uuid::Uuid::new_v4();
    let diagram = store_test_explain_diagram(&root, visual_id, 640, 480, "Decision graph");
    let asset_path = match &diagram {
        crate::explain_visual_store::ExplainDiagramSlot::Available(asset) => {
            crate::explain_visual_store::record_images_dir(&root, visual_id).join(&asset.filename)
        }
        other => panic!("expected available diagram, got {other:?}"),
    };
    // Remove the persisted PNG after loading into Panel so the preview worker
    // records a decode/read failure.
    fs::remove_file(&asset_path).unwrap();

    let panel = crate::tui::explain::Panel::with_diagram_for_test(
        visual_id,
        "Overview line.\n\nAlpha — First option.",
        diagram,
    );
    let (mut app, _) = explain_test_app(root, "Choose an option?", panel);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(app_tx.clone());
    app.images.mode = ModelImages::Blocks;

    pump_explain_model_images(&mut app, &app_tx, &mut app_rx, 100, 30).await;

    // Subsequent renders and resizes stay disk-free, degrade to `[image unavailable: ...]`,
    // and never enqueue redundant background decodes for other heights.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for (width, height) in [(100, 30), (90, 24), (110, 34), (80, 20)] {
            let buffer = render_to_buffer(&mut app, width, height);
            let text = buffer_to_text(&buffer);
            assert!(
                text.contains("[image unavailable:"),
                "{width}x{height} should show unavailable label without re-loading\n{text}"
            );
            assert!(
                !text.contains("Loading diagram"),
                "{width}x{height} must not oscillate back to Loading diagram\n{text}"
            );
            assert!(text.contains("Overview line."), "{text}");
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        app_rx.try_recv().is_err(),
        "failed decode must not enqueue repeated background previews on resize"
    );
}

#[test]
fn explain_diagram_three_quarter_boundary_and_long_labels_match_hit_width() {
    use crate::tui::markdown::navigation::Request as ViewerRequest;

    let (_temp, root) = temp_root();
    let visual_id = uuid::Uuid::new_v4();
    let long_caption = "A".repeat(150);
    let diagram = store_test_explain_diagram(&root, visual_id, 640, 480, &long_caption);
    let asset_path = match &diagram {
        crate::explain_visual_store::ExplainDiagramSlot::Available(asset) => {
            crate::explain_visual_store::record_images_dir(&root, visual_id).join(&asset.filename)
        }
        other => panic!("expected available diagram, got {other:?}"),
    };

    // Sweep heights across the 3/4 FitMode::VisualSummary boundary with a short
    // 2-row explanation: whenever the explanation overflows, the range row must
    // be rendered (never silently clipping the last row without PgUp/PgDn).
    let panel = crate::tui::explain::Panel::with_diagram_for_test(
        visual_id,
        "Overview line.\nSecond line.",
        diagram,
    );
    let (mut app, _) = explain_test_app(root, "Pick one?", panel);
    app.images.mode = ModelImages::Blocks;
    for height in 14..=32u16 {
        let buffer = render_to_buffer(&mut app, 96, height);
        let text = buffer_to_text(&buffer);
        let expl = app
            .layout
            .explanation_hit
            .as_ref()
            .expect("explanation hit");
        if expl.overflows && expl.viewport_height > 0 {
            assert!(
                text.contains("PgUp/PgDn"),
                "height={height} overflows ({} > {}) without range row\n{text}",
                expl.total_rows,
                expl.viewport_height
            );
        }
    }

    // Long caption (>120 chars) in Labels mode on a wide terminal: the rendered
    // label width must match the registered click hit width all the way to its
    // rightmost character.
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.mode = ModelImages::Labels;
    app.images.test_viewer = Some(viewer_tx);
    let buffer = render_to_buffer(&mut app, 160, 30);
    let label_row = row_containing(&buffer, "[image: ").unwrap();
    let expl_area = app.layout.explanation_hit.as_ref().unwrap().text_area;
    let rendered_line: String = (expl_area.x..expl_area.right())
        .map(|x| buffer[(x, label_row)].symbol())
        .collect::<String>();
    let trimmed = rendered_line.trim_end();
    assert!(trimmed.starts_with("[image: "), "{trimmed}");
    let rightmost_x = expl_area.x + unicode_width::UnicodeWidthStr::width(trimmed) as u16 - 1;
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            rightmost_x,
            label_row,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            rightmost_x,
            label_row,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        ViewerRequest::Registered(asset_path),
        "rightmost rendered column of long Labels caption must be clickable: {trimmed}"
    );
}

#[tokio::test]
async fn explain_end_to_end_cache_hit_transcript_usage_and_read_only_owner() {
    use crate::harness_adapters::{
        HarnessAdapter, HarnessAdapterMap, HarnessOutput, HarnessRequest, HarnessResponse,
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestExplainAdapter {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl HarnessAdapter for TestExplainAdapter {
        async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            fs::write(
                request.cwd.join("images").join("diagram.png"),
                explain_png_bytes(40, 24, [60, 180, 120, 255]),
            )?;
            Ok(HarnessResponse {
                output: Some(HarnessOutput::Json(json!({
                    "overview": "Alpha is recommended for safety.",
                    "options": [
                        {"label": "Alpha", "explanation": "Safe default path."},
                        {"label": "Other", "explanation": "Supply a custom choice."}
                    ],
                    "diagram": {
                        "path": "images/diagram.png",
                        "caption": "Safety comparison"
                    }
                }))),
                stdout: String::new(),
                stderr: String::new(),
                final_prompt: None,
                user_question: None,
                usage: crate::artifacts::StepUsageMetrics {
                    tokens_read: 500,
                    tokens_written: 250,
                    ..Default::default()
                },
                request_usage: Vec::new(),
                actual_invocation: None,
            })
        }
    }

    let (_temp, root) = crate::test_support::temp_git_repo();
    let repo = crate::git::GitRepo::require(&root).unwrap();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Choose safely?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let worktree = repo.create_worktree(run.metadata.id, "confirm").unwrap();
    store
        .mutate_current_metadata(|meta| {
            meta.step_mut("confirm")?.worktree = Some(worktree.clone());
            meta.record_step_execution_start("confirm", 1, OffsetDateTime::UNIX_EPOCH);
            Ok(true)
        })
        .unwrap();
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
    identity.origin = Some((worktree.clone(), Default::default()));
    saved["explain"] = json!(identity);
    write_json(&path, &saved).unwrap();

    // Non-owning read-only TUI on cache miss closes panel and shows notice without spawning model.
    let calls = Arc::new(AtomicUsize::new(0));
    let mut adapters = HarnessAdapterMap::new();
    for &kind in HarnessKind::REAL_HARNESSES {
        adapters.insert(
            kind,
            Arc::new(TestExplainAdapter {
                calls: Arc::clone(&calls),
            }),
        );
    }
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut ro_app = test_app(root.clone());
    ro_app.workspace_owner = None;
    ro_app.runtime_tx = Some(app_tx.clone());
    ro_app.explain_adapters = Some(adapters.clone());
    ro_app.refresh_tasks();
    let question = ro_app.pending_user_question_dialog().unwrap();
    ro_app.explain_action(&question, &app_tx);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(deadline, app_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let done = matches!(msg, TuiMessage::Explanation(..));
        ro_app.handle_tui_message_with_sender(msg, &app_tx);
        if done {
            break;
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!ro_app.explanations[&identity.id].open);
    assert!(
        ro_app
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("read-only"))
    );
    assert!(!crate::artifacts::explain_visuals_root(&root).exists());

    // Owning TUI fresh run generates PNG, records usage & Explain 01 transcript, cleans workspace.
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut owner_app = test_app(root.clone());
    owner_app.runtime_tx = Some(app_tx.clone());
    owner_app.explain_adapters = Some(adapters.clone());
    owner_app.refresh_tasks();
    let question = owner_app.pending_user_question_dialog().unwrap();
    owner_app.explain_action(&question, &app_tx);
    // While loading, dialog stays question-sized with Cancel + elapsed status on border.
    let loading_buf = render_to_buffer(&mut owner_app, 100, 30);
    let loading_text = buffer_to_text(&loading_buf);
    assert!(loading_text.contains("Cancel"), "{loading_text}");
    assert!(owner_app.layout.explanation_hit.is_none());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(deadline, app_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let done = matches!(msg, TuiMessage::Explanation(..));
        owner_app.handle_tui_message_with_sender(msg, &app_tx);
        if done {
            break;
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let fresh_visual_id = {
        let panel = &owner_app.explanations[&identity.id];
        assert!(panel.open && panel.has_available_diagram());
        panel.visual_id().unwrap()
    };
    owner_app.drain_explanations().await.unwrap();
    assert!(
        !crate::artifacts::explain_visual_dir(&root, fresh_visual_id)
            .join("workspace")
            .exists()
    );
    let meta_after_fresh = store.read_metadata().unwrap();
    assert_eq!(meta_after_fresh.step_executions[0].transcripts.len(), 1);
    assert_eq!(
        meta_after_fresh
            .step("confirm")
            .unwrap()
            .explanation_usage
            .len(),
        1
    );
    let transcript_path = store
        .root()
        .join(&meta_after_fresh.step_executions[0].execution_dir)
        .join(
            meta_after_fresh.step_executions[0].transcripts[0]
                .request
                .filename(),
        );
    let transcript_text = fs::read_to_string(transcript_path).unwrap();
    assert!(
        transcript_text.contains("[Diagram: Safety comparison]"),
        "{transcript_text}"
    );

    // Simulated restart (fresh non-owning read-only TUI) hits disk cache with $0 new usage and no Explain 02!
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut cached_ro = test_app(root.clone());
    cached_ro.workspace_owner = None;
    cached_ro.runtime_tx = Some(app_tx.clone());
    cached_ro.explain_adapters = Some(adapters);
    cached_ro.refresh_tasks();
    let question = cached_ro.pending_user_question_dialog().unwrap();
    cached_ro.explain_action(&question, &app_tx);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(deadline, app_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let done = matches!(msg, TuiMessage::Explanation(..));
        cached_ro.handle_tui_message_with_sender(msg, &app_tx);
        if done {
            break;
        }
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "disk cache hit must not invoke adapter"
    );
    assert!(cached_ro.explanations[&identity.id].open);
    assert!(cached_ro.explanations[&identity.id].has_available_diagram());
    cached_ro.drain_explanations().await.unwrap();
    let meta_after_cache = store.read_metadata().unwrap();
    assert_eq!(
        meta_after_cache.step_executions[0].transcripts.len(),
        1,
        "disk cache hit must not create Explain 02"
    );
    assert_eq!(
        meta_after_cache
            .step("confirm")
            .unwrap()
            .explanation_usage
            .len(),
        1,
        "disk cache hit must record $0 new usage"
    );
}
