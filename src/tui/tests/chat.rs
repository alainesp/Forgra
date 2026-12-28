use super::*;

#[test]
fn acp_form_notes_entry_and_permission_dialog_render_body_without_request_trailer() {
    let (_temp, root) = temp_root();
    let log_dir = root.join("logs");
    fs::create_dir_all(&log_dir).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    tab.cwd = root.clone();
    tab.state_dir = root;
    tab.markdown_log_path = log_dir.join("acp.md");
    tab.jsonl_log_path = log_dir.join("acp.jsonl");
    tab.output_buffer =
        shared_codex_session_output_buffer(0, tab.markdown_log_path.clone(), app_tx.clone());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));

    let (perm_tx, mut perm_rx) = mpsc::unbounded_channel();
    let mut perm_question =
        "Antigravity requests permission\n{\n  \"kind\": \"execute\",\n  \"rawInput\": {\n    \"command\": \"cargo test --lib\"\n  }\n}"
            .to_owned();
    perm_question.push_str(&"\n    location".repeat(20));
    perm_question.push_str("\nlast location");
    let perm_token = crate::acp::tag_question_request(&mut perm_question);
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: perm_question,
            options: vec![UserQuestionOption {
                label: "Allow once".to_owned(),
                description: "allow".to_owned(),
                recommended: false,
            }],
            kind: HarnessQuestionKind::AcpPermission,
            answer_sender: perm_tx,
        },
    );
    let rendered = render_to_text(&mut app, 110, 30);
    assert!(
        rendered.contains("Antigravity requests permission"),
        "{rendered}"
    );
    assert!(rendered.contains("cargo test --lib"), "{rendered}");
    assert!(!rendered.contains(&perm_token), "{rendered}");
    assert!(rendered.contains("last location"));
    assert!(!rendered.contains("PgUp/PgDn"));

    let rendered = render_to_text(&mut app, 110, 29);
    assert!(!rendered.contains("last location"));
    assert!(rendered.contains("PgUp/PgDn"));
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(render_to_text(&mut app, 110, 29).contains("last location"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let perm_answer = perm_rx.try_recv().unwrap();
    assert_eq!(perm_answer.answer["acpRequest"], perm_token);
    assert_eq!(
        app.status_message.as_deref(),
        Some("sent Antigravity session response")
    );

    let (form_tx, mut form_rx) = mpsc::unbounded_channel();
    let mut form_question =
        "Configure\nProject name (name, string, required)\nEnter a name".to_owned();
    let form_token = crate::acp::tag_question_request(&mut form_question);
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: form_question,
            options: vec![UserQuestionOption {
                label: "Other".to_owned(),
                description: "Write a custom answer".to_owned(),
                recommended: false,
            }],
            kind: HarnessQuestionKind::AcpFormQuestion {
                other_index: Some(0),
                multi: false,
            },
            answer_sender: form_tx,
        },
    );
    // The preceding permission was the last painted dialog. A keypress arriving before
    // the new form is drawn must not submit any of its options.
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(form_rx.try_recv().is_err());
    let _ = render_to_text(&mut app, 110, 30);
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.editing_notes),
        "the sole recorded ACP Other row opens notes input"
    );
    assert!(form_rx.try_recv().is_err());

    for ch in "forgra".chars() {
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
    let form_answer = form_rx.try_recv().unwrap();
    assert_eq!(form_answer.notes.as_deref(), Some("forgra"));
    assert_eq!(form_answer.answer["acpRequest"], form_token);
}

#[test]
fn acp_slash_completion_includes_fresh_prioritizes_builtins_and_reopen_surfaces_missing_session() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    tab.status = CodexSessionStatus::Idle;
    tab.acp_settings = Some(crate::acp::Session {
        provider: Some(HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s-1".into(),
        cwd: root.clone(),
        config: serde_json::Value::Null,
        commands: json!([
            {"name": "compact", "description": "Compact context"},
            {"name": "customize", "description": "Provider command"},
            {"name": "exit", "description": "Provider exit"}
        ]),
        images: Some(true),
        copilot: None,
        writable_agent: None,
    });
    let _tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("/fr".into());
    app.refresh_slash_completion(false);
    let matches = app.composer_slash_command_matches();
    assert!(matches.iter().any(|m| m.name == "/fresh"), "{matches:?}");

    app.composer.set_prompt("/".into());
    let all_matches = app.composer_slash_command_matches();
    let compact_idx = all_matches
        .iter()
        .position(|m| m.name == "/compact")
        .expect("ACP command in matches");
    app.composer.slash_completion = Some(SlashCommandCompletion {
        selected: compact_idx,
    });
    app.refresh_slash_completion(true);
    assert_eq!(app.composer.slash_completion.unwrap().selected, compact_idx);

    app.composer.set_prompt("/cus".into());
    app.refresh_slash_completion(false);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt.trim(), "/customize");

    // Built-in /exit must still quit Forgra instead of being hijacked by an ACP command of the same name.
    app.composer.set_prompt("/exit".into());
    let should_quit = app.submit_slash_command(&app_tx, &log_tx).unwrap();
    assert!(should_quit);

    // Reopening a persisted ACP session whose acp.json is missing appends a visible failure entry.
    let dir = forgra_root(&root).join(crate::tui::codex_session::CODEX_SESSION_LOG_DIR);
    fs::create_dir_all(&dir).unwrap();
    let transcript = dir.join("missing-acp.md");
    fs::write(&transcript, "").unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Missing ACP state".into(),
        root.clone(),
        Some(transcript),
        vec![dir.join("missing-acp.jsonl")],
        vec![],
        99,
    );
    record.acp = Some(true);
    save_interactive_session(&root, &record).unwrap();
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    let mut stale = record.clone();
    stale.log_paths[0] = root.join("outside.jsonl");
    assert!(app.reopen_acp_session(&stale).is_err());
    app.reopen_acp_session(&record).unwrap();
    let reopened = app.active_pane_tab_id().unwrap();
    let tab = codex_session_tab_ref(&app, reopened);
    assert!(
        tab.transcript
            .iter()
            .any(|chunk| chunk.contains("Use /fresh for a linked chat"))
            || tab
                .semantic_transcript
                .iter()
                .any(|event| event.body().contains("Use /fresh for a linked chat")),
        "missing acp.json error should be visible in reopened tab"
    );
}

#[test]
fn non_codex_interactive_focus_skips_codex_speed_control() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer.focus = ComposerFocus::Effort;

    app.handle_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    app.handle_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.focus, ComposerFocus::Effort);
}

#[test]
fn interactive_harness_metadata_round_trips() {
    for (harness, kind, command) in [
        (InteractiveHarness::Codex, HarnessKind::Codex, "codex"),
        (
            InteractiveHarness::Antigravity,
            HarnessKind::Antigravity,
            "agy",
        ),
    ] {
        let id = kind.harness_id();
        assert_eq!(InteractiveHarness::from_id(id), Some(harness));
        assert_eq!(harness.id(), id);
        assert_eq!(harness.label(), kind.display_name());
        assert_eq!(harness.harness_kind(), kind);
        assert_eq!(harness.command(), command);
    }
    assert_eq!(
        InteractiveHarness::from_id("agy"),
        Some(InteractiveHarness::Antigravity)
    );
    assert_eq!(
        InteractiveHarness::from_id("claude"),
        Some(InteractiveHarness::Claude)
    );
    assert_eq!(InteractiveHarness::from_id("missing"), None);

    for (preset, id, label) in [
        (InteractivePreset::Default, "default", "Default"),
        (InteractivePreset::Plan, "plan", "Plan"),
        (InteractivePreset::Review, "review", "Review"),
    ] {
        assert_eq!(InteractivePreset::from_id(id), Some(preset));
        assert_eq!(preset.id(), id);
        assert_eq!(preset.label(), label);
    }
    assert_eq!(InteractivePreset::from_id("missing"), None);
}

#[test]
fn chat_fold_mouse_expansion_reveals_last_visible_row() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("padding line", 24)),
        chat_fold_tool_event("read", "read_file", "detail one\ndetail two"),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 90, 22);
    let area = chat_fold_body_area(&app, id);
    assert!(area.height >= 3, "{area:?}");
    let before_scroll = codex_session_tab_ref(&app, id).scroll;
    let group_hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TranscriptFold(FoldId::Group(1)))
    });
    assert_eq!(group_hit.area.y, area.bottom().saturating_sub(1));

    click_chat_fold(&mut app, id, FoldId::Group(1));
    let buffer = render_to_buffer(&mut app, 90, 22);
    let range = chat_fold_range(&app, id, FoldId::Group(1));
    let scroll = codex_session_tab_ref(&app, id).scroll;
    assert_eq!(scroll, before_scroll + 1);
    assert_eq!(range.end, scroll + usize::from(area.height));
    let text = buffer_to_text(&buffer);
    assert!(text.contains("read_file"), "{text}");
    assert!(text.contains("padding line"), "{text}");
}

#[test]
fn chat_fold_keyboard_expansion_scrolls_just_enough_for_partial_overflow() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut events = vec![TranscriptEvent::agent(chat_fold_agent_lines(
        "padding line",
        40,
    ))];
    events.extend(
        (1..=4).map(|index| chat_fold_tool_event(&format!("read-{index}"), "read_file", "")),
    );
    events.push(TranscriptEvent::agent(chat_fold_agent_lines(
        "after group",
        6,
    )));
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = events;
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 100, 34);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    assert!(height >= 6, "{area:?}");
    let group_row = chat_fold_range(&app, id, FoldId::Group(1)).start;
    let before = group_row.saturating_sub(height.saturating_sub(4));
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.follow_tail = false;
    tab.scroll = before;
    render_to_buffer(&mut app, 100, 34);

    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 100, 34);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    let range = chat_fold_range(&app, id, FoldId::Group(1));
    assert!(
        range.len() >= 5 && range.len() <= height,
        "{range:?} {height}"
    );
    let scroll = codex_session_tab_ref(&app, id).scroll;
    assert_eq!(scroll, range.end - height);
    assert!(scroll > before);
    assert!(range.start >= scroll && range.end <= scroll + height);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("read_file"), "{text}");
    assert!(text.contains("4 reads"), "{text}");
}

#[test]
fn chat_fold_mouse_and_keyboard_expansions_preserve_scroll_when_visible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent("intro line"),
        chat_fold_tool_event("read", "read_file", "detail\n"),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 100, 28);
    assert_eq!(codex_session_tab_ref(&app, id).scroll, 0);

    click_chat_fold(&mut app, id, FoldId::Group(1));
    let buffer = render_to_buffer(&mut app, 100, 28);
    let height = usize::from(chat_fold_body_area(&app, id).height);
    let group = chat_fold_range(&app, id, FoldId::Group(1));
    assert_eq!(codex_session_tab_ref(&app, id).scroll, 0);
    assert!(group.end <= height);
    assert!(buffer_to_text(&buffer).contains("read_file"));

    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 100, 28);
    let height = usize::from(chat_fold_body_area(&app, id).height);
    let call = chat_fold_range(&app, id, FoldId::Call(1));
    assert_eq!(codex_session_tab_ref(&app, id).scroll, 0);
    assert!(call.end <= height);
    assert!(buffer_to_text(&buffer).contains("detail"));
}

#[test]
fn chat_fold_nested_expansions_reveal_selected_extent_and_prior_details() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("before", 12)),
        chat_fold_tool_event(
            "first",
            "first_tool",
            "nested detail alpha\nnested detail beta\n",
        ),
        chat_fold_tool_event("second", "second_tool", &"second detail\n".repeat(30)),
        TranscriptEvent::agent("after\n"),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 100, 28);

    app.toggle_transcript_fold(id, FoldId::Group(1));
    render_to_buffer(&mut app, 100, 28);
    app.toggle_transcript_fold(id, FoldId::Call(1));
    let buffer = render_to_buffer(&mut app, 100, 28);
    assert!(buffer_to_text(&buffer).contains("nested detail alpha"));

    app.toggle_transcript_fold(id, FoldId::Group(1));
    let buffer = render_to_buffer(&mut app, 100, 28);
    assert!(!buffer_to_text(&buffer).contains("nested detail alpha"));
    let group_row = chat_fold_range(&app, id, FoldId::Group(1)).start;
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.follow_tail = false;
    tab.scroll = group_row.saturating_sub(3);
    render_to_buffer(&mut app, 100, 28);

    app.toggle_transcript_fold(id, FoldId::Group(1));
    let buffer = render_to_buffer(&mut app, 100, 28);
    let group_range = chat_fold_range(&app, id, FoldId::Group(1));
    assert!(group_range.len() >= 6, "{group_range:?}");
    assert!(buffer_to_text(&buffer).contains("nested detail alpha"));

    app.toggle_transcript_fold(id, FoldId::Call(2));
    let buffer = render_to_buffer(&mut app, 100, 28);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    let call_range = chat_fold_range(&app, id, FoldId::Call(2));
    assert!(call_range.len() > height, "{call_range:?} {height}");
    assert_eq!(codex_session_tab_ref(&app, id).scroll, call_range.start);
    assert!(call_range.start > group_range.start);
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("second_tool"), "{top}");
}

#[test]
fn chat_fold_reveal_while_reading_earlier_messages_and_collapse_preserves_position() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("earlier line", 30)),
        chat_fold_tool_event("read", "read_file", &"detail line\n".repeat(6)),
        TranscriptEvent::agent(chat_fold_agent_lines("later line", 20)),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 100, 26);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    assert!(height >= 9, "{area:?}");
    let group_row = chat_fold_range(&app, id, FoldId::Group(1)).start;
    let desired = group_row.saturating_sub(height / 2);
    let current = codex_session_tab_ref(&app, id).scroll;
    app.scroll_codex_session_by_id(id, -(current.saturating_sub(desired) as isize));
    render_to_buffer(&mut app, 100, 26);
    let reading_scroll = codex_session_tab_ref(&app, id).scroll;
    assert_eq!(reading_scroll, desired);

    click_chat_fold(&mut app, id, FoldId::Group(1));
    render_to_buffer(&mut app, 100, 26);
    assert_eq!(codex_session_tab_ref(&app, id).scroll, reading_scroll);

    click_chat_fold(&mut app, id, FoldId::Call(1));
    let buffer = render_to_buffer(&mut app, 100, 26);
    let range = chat_fold_range(&app, id, FoldId::Call(1));
    assert!(range.len() <= height, "{range:?} {height}");
    assert_eq!(codex_session_tab_ref(&app, id).scroll, range.end - height);
    assert!(codex_session_tab_ref(&app, id).scroll > reading_scroll);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("detail line"), "{text}");
    assert!(text.contains("earlier line"), "{text}");
    assert!(!text.contains("later line"), "{text}");

    let before_collapse = codex_session_tab_ref(&app, id).scroll;
    click_chat_fold(&mut app, id, FoldId::Call(1));
    let buffer = render_to_buffer(&mut app, 100, 26);
    assert_eq!(codex_session_tab_ref(&app, id).scroll, before_collapse);
    assert!(!buffer_to_text(&buffer).contains("detail line"));
}

#[test]
fn reopened_chat_reveals_details_when_delayed_history_arrives() {
    let (_temp, root) = temp_root();
    let (mut app, id, request, expanded) = reopened_chat_delay_setup(root, "Reopened chat");
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 90, 24);
    app.toggle_transcript_fold(id, FoldId::Call(1));
    render_to_buffer(&mut app, 90, 24);
    let pending = codex_session_tab_ref(&app, id)
        .pending_fold_reveal
        .as_ref()
        .expect("pending delayed reveal");
    assert!(!pending.needs_apply);
    assert_eq!(pending.history_request, Some(request));
    let initial_scroll = codex_session_tab_ref(&app, id).scroll;
    let initial_range = chat_fold_range(&app, id, FoldId::Call(1));
    let height = usize::from(chat_fold_body_area(&app, id).height);
    assert!(initial_range.start >= initial_scroll);
    assert!(initial_range.end <= initial_scroll + height);

    app.publish_chat_history(
        request,
        id,
        Ok((1, SemanticTranscriptSource::from_replay(expanded))),
    );
    let buffer = render_to_buffer(&mut app, 90, 24);
    let height = usize::from(chat_fold_body_area(&app, id).height);
    let range = chat_fold_range(&app, id, FoldId::Call(1));
    assert!(range.len() > height, "{range:?} {height}");
    assert_eq!(codex_session_tab_ref(&app, id).scroll, range.start);
    assert!(
        codex_session_tab_ref(&app, id)
            .pending_fold_reveal
            .is_none()
    );
    let area = chat_fold_body_area(&app, id);
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("read_file"), "{top}");
}

#[test]
fn reopened_chat_cancels_delayed_reveal_after_manual_scroll() {
    let (_temp, root) = temp_root();
    let (mut app, id, request, expanded) = reopened_chat_delay_setup(root, "Reopened chat");
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 90, 24);
    app.toggle_transcript_fold(id, FoldId::Call(1));
    render_to_buffer(&mut app, 90, 24);
    assert!(
        codex_session_tab_ref(&app, id)
            .pending_fold_reveal
            .is_some()
    );

    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    let paused_scroll = codex_session_tab_ref(&app, id).scroll;
    assert!(
        codex_session_tab_ref(&app, id)
            .pending_fold_reveal
            .is_none()
    );
    app.publish_chat_history(
        request,
        id,
        Ok((1, SemanticTranscriptSource::from_replay(expanded))),
    );
    let buffer = render_to_buffer(&mut app, 90, 24);
    assert_eq!(codex_session_tab_ref(&app, id).scroll, paused_scroll);
    let range = chat_fold_range(&app, id, FoldId::Call(1));
    assert_ne!(paused_scroll, range.start);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("loaded detail line"), "{text}");
    assert!(
        text.contains("saved line") || text.contains("read_file"),
        "{text}"
    );
}

#[test]
fn chat_fold_pending_reveal_remaps_across_persisted_history_translation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let padding = TranscriptEvent::agent(chat_fold_agent_lines("saved line", 20));
    let tool = chat_fold_tool_event("read", "read_file", "");
    let request = uuid::Uuid::new_v4();
    let mut session = codex_session_stub("Chat");
    session.history = Some((0, SemanticTranscriptSource::from_replay(Vec::new())));
    session.semantic_transcript = vec![padding.clone(), tool];
    session.semantic_transcript_version = 1;
    session.pending_history = Some((1, session.semantic_transcript_version));
    session.history_request = Some((request, session.semantic_transcript_version));
    let id = push_chat_fold_session(&mut app, session);
    let mut folds = TranscriptFoldState::default();
    folds.toggle(FoldId::Group(1));
    app.transcript_fold_states.insert(id, folds);
    render_to_buffer(&mut app, 90, 24);
    app.toggle_transcript_fold(id, FoldId::Call(1));
    render_to_buffer(&mut app, 90, 24);
    let pending = codex_session_tab_ref(&app, id)
        .pending_fold_reveal
        .as_ref()
        .expect("pending live reveal");
    assert_eq!(pending.fold, FoldId::Call(1));
    assert!(!pending.needs_apply);
    assert_eq!(pending.history_request, Some(request));

    let mut saved = SemanticTranscriptSource::from_replay(vec![
        padding,
        chat_fold_tool_event("read", "read_file", &"loaded detail line\n".repeat(30)),
    ]);
    saved.event_offsets = vec![50, 100];
    app.publish_chat_history(request, id, Ok((1, saved)));
    let pending = codex_session_tab_ref(&app, id)
        .pending_fold_reveal
        .as_ref()
        .expect("remapped pending reveal");
    assert_eq!(pending.fold, FoldId::Call(100));
    let buffer = render_to_buffer(&mut app, 90, 24);
    let height = usize::from(chat_fold_body_area(&app, id).height);
    let range = chat_fold_range(&app, id, FoldId::Call(100));
    assert!(range.len() > height, "{range:?} {height}");
    assert_eq!(codex_session_tab_ref(&app, id).scroll, range.start);
    assert!(
        codex_session_tab_ref(&app, id)
            .pending_fold_reveal
            .is_none()
    );
    let area = chat_fold_body_area(&app, id);
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("read_file"), "{top}");
}

#[test]
fn chat_fold_pending_reveal_remaps_across_live_overflow_retention() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let commands = (0..30)
        .map(|index| {
            chat_fold_command_event(&format!("cmd-{index}"), &format!("command-{index}"), "")
        })
        .collect::<Vec<_>>();
    let request = uuid::Uuid::new_v4();
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = commands.clone();
    session.semantic_transcript_version = 1;
    session.pending_history = Some((1, session.semantic_transcript_version));
    session.history_request = Some((request, session.semantic_transcript_version));
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 90, 20);
    app.toggle_transcript_fold(id, FoldId::Group(0));
    render_to_buffer(&mut app, 90, 20);
    let pending = codex_session_tab_ref(&app, id)
        .pending_fold_reveal
        .as_ref()
        .expect("pending live reveal");
    assert_eq!(pending.fold, FoldId::Group(0));
    assert_eq!(pending.history_request, Some(request));
    assert!(app.transcript_fold_states[&id].is_expanded(FoldId::Group(0)));

    let overflow = SemanticOverflowStats {
        dropped_events: 5,
        dropped_bytes: 5,
    };
    let mut retained = vec![semantic_overflow_marker_event(overflow, "transcript.md")];
    retained.extend(commands.into_iter().skip(5));
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.semantic_transcript = retained;
    tab.semantic_overflow = overflow;
    tab.semantic_transcript_version = tab.semantic_transcript_version.wrapping_add(1);
    tab.pending_fold_reveal.as_mut().unwrap().needs_apply = true;
    render_to_buffer(&mut app, 90, 20);
    assert!(app.transcript_fold_states[&id].is_expanded(FoldId::Group(5)));
    let pending = codex_session_tab_ref(&app, id)
        .pending_fold_reveal
        .as_ref()
        .expect("remapped pending reveal");
    assert_eq!(pending.fold, FoldId::Group(5));
    assert!(!pending.needs_apply);
}

#[test]
fn chat_fold_reveal_preserves_streaming_position_and_resumes_on_end_or_new_output() {
    for resume_end in [true, false] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        clear_startup_tab(&mut app);
        app.set_side_panel_visible(false);
        let mut session = codex_session_stub("Chat");
        session.semantic_transcript = vec![
            TranscriptEvent::agent(chat_fold_agent_lines("padding line", 20)),
            chat_fold_tool_event("read", "read_file", &"expanded body line\n".repeat(24)),
        ];
        session.semantic_transcript_version = 1;
        let id = push_chat_fold_session(&mut app, session);
        render_to_buffer(&mut app, 90, 24);
        app.toggle_transcript_fold(id, FoldId::Group(1));
        render_to_buffer(&mut app, 90, 24);
        app.toggle_transcript_fold(id, FoldId::Call(1));
        render_to_buffer(&mut app, 90, 24);
        let range = chat_fold_range(&app, id, FoldId::Call(1));
        let height = usize::from(chat_fold_body_area(&app, id).height);
        assert!(range.len() > height);
        let reading_scroll = codex_session_tab_ref(&app, id).scroll;
        assert_eq!(reading_scroll, range.start);

        let session = app.codex_session_tab_mut_by_id(id).unwrap();
        session
            .semantic_transcript
            .push(TranscriptEvent::agent("\nnew live tail line"));
        session.semantic_transcript_version = session.semantic_transcript_version.wrapping_add(1);
        let buffer = render_to_buffer(&mut app, 90, 24);
        let text = buffer_to_text(&buffer);
        assert_eq!(codex_session_tab_ref(&app, id).scroll, reading_scroll);
        assert!(text.contains("New output"), "{text}");
        assert!(!text.contains("new live tail line"), "{text}");

        if resume_end {
            app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        } else {
            let (label, target, _) = app.layout.new_output_hits[0];
            assert_eq!(target, id);
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                label.x,
                label.y,
            ));
            app.finish_codex_session_transcript_selection_drag();
        }
        let tail = render_to_buffer(&mut app, 90, 24);
        let text = buffer_to_text(&tail);
        assert!(codex_session_tab_ref(&app, id).follow_tail);
        assert!(text.contains("new live tail line"), "{text}");
        assert!(!text.contains("New output"), "{text}");
    }
}

#[test]
fn chat_fold_reveal_respects_split_panes_and_updates_mouse_targets() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut left = codex_session_stub("Left chat");
    left.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("left padding", 40)),
        chat_fold_tool_event("left", "left_tool", "left detail\n"),
    ];
    left.semantic_transcript_version = 1;
    let left_id = app.push_tab(MainTabKind::CodexSession(Box::new(left)));
    app.activate_tab_by_id(left_id);
    let mut right = codex_session_stub("Right chat");
    right.harness = InteractiveHarness::OpenCode;
    right.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("right padding", 20)),
        chat_fold_tool_event("right", "right_tool", &"right detail\n".repeat(30)),
    ];
    right.semantic_transcript_version = 1;
    let right_id = push_chat_fold_session(&mut app, right);
    render_to_text(&mut app, 180, 38);
    app.split_active_pane_right();
    render_to_text(&mut app, 180, 38);
    let tab = app.codex_session_tab_mut_by_id(left_id).unwrap();
    tab.follow_tail = false;
    tab.scroll = 2;
    render_to_buffer(&mut app, 180, 38);
    assert_eq!(codex_session_tab_ref(&app, left_id).scroll, 2);

    click_chat_fold(&mut app, right_id, FoldId::Group(1));
    render_to_buffer(&mut app, 180, 38);
    click_chat_fold(&mut app, right_id, FoldId::Call(1));
    render_to_buffer(&mut app, 180, 38);
    let right_area = chat_fold_body_area(&app, right_id);
    let call = chat_fold_range(&app, right_id, FoldId::Call(1));
    assert_eq!(codex_session_tab_ref(&app, right_id).scroll, call.start);
    assert_eq!(codex_session_tab_ref(&app, left_id).scroll, 2);
    let call_hit = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| {
            hit.tab_id == right_id
                && matches!(
                    hit.kind,
                    MainContentHitKind::TranscriptFold(FoldId::Call(1))
                )
        })
        .cloned()
        .expect("scrolled call header hit");
    assert_eq!(call_hit.area.y, right_area.y);
    assert_eq!(call_hit.area.x, right_area.x);

    click_chat_fold(&mut app, right_id, FoldId::Call(1));
    render_to_buffer(&mut app, 180, 38);
    assert!(!app.transcript_fold_states[&right_id].is_expanded(FoldId::Call(1)));
    assert_eq!(codex_session_tab_ref(&app, left_id).scroll, 2);
    let height = usize::from(chat_fold_body_area(&app, right_id).height);
    let max_scroll = codex_session_tab_ref(&app, right_id)
        .render_cache
        .as_ref()
        .unwrap()
        .body
        .max_scroll(height as u16);
    assert!(codex_session_tab_ref(&app, right_id).scroll <= max_scroll);
}

#[test]
fn chat_fold_reveal_applies_across_interactive_harnesses() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        clear_startup_tab(&mut app);
        app.set_side_panel_visible(false);
        let mut session = codex_session_stub("Chat");
        session.harness = harness;
        session.semantic_transcript = vec![
            TranscriptEvent::agent(chat_fold_agent_lines("before", 20)),
            chat_fold_tool_event("read", "read_file", &"harness detail\n".repeat(24)),
        ];
        session.semantic_transcript_version = 1;
        let id = push_chat_fold_session(&mut app, session);
        render_to_buffer(&mut app, 90, 24);
        app.toggle_transcript_fold(id, FoldId::Group(1));
        render_to_buffer(&mut app, 90, 24);
        app.toggle_transcript_fold(id, FoldId::Call(1));
        let buffer = render_to_buffer(&mut app, 90, 24);
        let height = usize::from(chat_fold_body_area(&app, id).height);
        let range = chat_fold_range(&app, id, FoldId::Call(1));
        assert!(range.len() > height, "{harness:?} {range:?} {height}");
        assert_eq!(
            codex_session_tab_ref(&app, id).scroll,
            range.start,
            "{harness:?}"
        );
        assert!(buffer_to_text(&buffer).contains("harness detail"));
    }
}

#[test]
fn chat_fold_reveal_cold_and_warm_rendering_stays_disk_free() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("before", 20)),
        chat_fold_tool_event("read", "read_file", &"disk free detail\n".repeat(24)),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 90, 24);
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let cold = render_to_buffer(&mut app, 90, 24);
    let cold_scroll = codex_session_tab_ref(&app, id).scroll;
    let rebuilds = codex_session_tab_ref(&app, id)
        .render_cache
        .as_ref()
        .unwrap()
        .rebuild_count;
    let warm = render_to_buffer(&mut app, 90, 24);
    assert_eq!(buffer_to_text(&cold), buffer_to_text(&warm));
    assert_eq!(codex_session_tab_ref(&app, id).scroll, cold_scroll);
    assert_eq!(
        codex_session_tab_ref(&app, id)
            .render_cache
            .as_ref()
            .unwrap()
            .rebuild_count,
        rebuilds
    );
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let cold = render_to_buffer(&mut app, 90, 24);
    let cold_scroll = codex_session_tab_ref(&app, id).scroll;
    let rebuilds = codex_session_tab_ref(&app, id)
        .render_cache
        .as_ref()
        .unwrap()
        .rebuild_count;
    let warm = render_to_buffer(&mut app, 90, 24);
    assert_eq!(buffer_to_text(&cold), buffer_to_text(&warm));
    assert_eq!(codex_session_tab_ref(&app, id).scroll, cold_scroll);
    assert_eq!(
        codex_session_tab_ref(&app, id)
            .render_cache
            .as_ref()
            .unwrap()
            .rebuild_count,
        rebuilds
    );
    let text = buffer_to_text(&cold);
    assert!(
        text.contains("read_file") && text.contains("disk free detail"),
        "{text}"
    );
}

#[test]
fn codex_limit_percent_tone_uses_elapsed_window_pace() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(40.0, 100, Some(now + 50 * 60), false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(26.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(31.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Error
    );
    assert_eq!(
        limit_percent_tone(9.0, 100, Some(now + 95 * 60), false, now),
        FooterTone::Muted
    );
}

#[test]
fn codex_limit_percent_tone_uses_static_fallback_without_resets_at() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(69.0, 300, None, false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(70.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(89.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(90.0, 300, None, false, now),
        FooterTone::Error
    );
}

#[test]
fn codex_limit_percent_tone_forces_red_when_rate_limit_reached() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(0.0, 300, Some(now + 300 * 60), true, now),
        FooterTone::Error
    );
}

#[test]
fn codex_rate_limit_parser_prefers_canonical_aggregate_bucket() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": {
                        "windowDurationMins": 300,
                        "usedPercent": 4,
                        "resetsAt": 1_700_001_800_i64
                    },
                    "secondary": {
                        "windowDurationMins": 10080,
                        "usedPercent": 35,
                        "resetsAt": 1_700_604_800_i64
                    }
                }
            },
            "rateLimits": {
                "primary": {
                    "windowDurationMins": 300,
                    "usedPercent": 99,
                    "resetsAt": 2_700_001_800_i64
                },
                "secondary": {
                    "windowDurationMins": 10080,
                    "usedPercent": 99,
                    "resetsAt": 2_700_604_800_i64
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    let five_hour = limits.codex_five_hour_window().unwrap();
    let weekly = limits.codex_weekly_window().unwrap();
    assert_eq!(five_hour.used_percent, 99.0);
    assert_eq!(weekly.used_percent, 99.0);
    assert_eq!(five_hour.resets_at_epoch_secs, Some(2_700_001_800));
    assert_eq!(weekly.resets_at_epoch_secs, Some(2_700_604_800));
}

#[test]
fn codex_rate_limit_parser_falls_back_when_aggregate_bucket_missing() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 35 },
                    "primary": { "windowDurationMins": 300, "usedPercent": 4 }
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.codex_five_hour_window().unwrap().used_percent, 4.0);
    assert_eq!(limits.codex_weekly_window().unwrap().used_percent, 35.0);
}

#[test]
fn codex_rate_limit_parser_detects_rate_limit_reached_type() {
    let payload = serde_json::json!({
        "result": {
            "rateLimits": {
                "primary": { "windowDurationMins": 300, "usedPercent": 10 },
                "secondary": { "windowDurationMins": 10080, "usedPercent": 20 },
                "rateLimitReachedType": "rate_limit_reached"
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert!(limits.explicit_reached);
}

#[test]
fn opencode_diagram_inherits_and_remembers_step_pairs() {
    use crate::harness_config::DEFAULT_OPENCODE_MODEL;
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let plan = graph.step("plan").unwrap();
    let enter = |app: &mut TuiApp, popover| {
        app.composer.popover = Some(popover);
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    };
    let provider = |id: &str, harness| ComposerPopover::WorkflowHarness {
        step_id: id.into(),
        selected: settings_harness_entries()
            .iter()
            .position(|h| *h == harness)
            .unwrap(),
    };
    let model = |value: &str| ComposerPopover::WorkflowModel {
        step_id: "plan".into(),
        value: value.into(),
        selected_entry: None,
    };
    for (id, effort) in [("implement", "high"), ("review", "high")] {
        enter(&mut app, provider(id, HarnessKind::OpenCode));
        let step = graph.step(id).unwrap();
        let preview = app.effective_workflow_step_profile(&workflow, step);
        assert_eq!(preview.model.as_deref(), Some(DEFAULT_OPENCODE_MODEL));
        assert_eq!(preview.effort.as_deref(), Some(effort));
        let options: TaskOptions =
            serde_json::from_value(json!(app.workflow_options(&workflow))).unwrap();
        let saved = options.harness_override_for_step(id).unwrap();
        assert!(saved.follow_opencode_role && saved.effort.is_none());
        let (_, resolved) = crate::task_runner::resolved_step_harness_options(
            step,
            step.harness_role.map(HarnessRole::manual_profile),
            &options,
            &app.forgra_config,
            &app.model_catalog,
        );
        assert_eq!(resolved.model, preview.model);
        assert_eq!(resolved.effort, preview.effort);
    }
    app.composer.popover = Some(provider("plan", HarnessKind::OpenCode));
    render_to_text(&mut app, 260, 30);
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ComposerWorkflowHarnessEntry(2))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(
        app.workflow_node_override(&workflow, "plan")
            .unwrap()
            .follow_opencode_role
    );
    let mut role = app.effective_role_profile(HarnessRole::WorkflowPlan);
    role.harness = HarnessKind::OpenCode;
    role.model = Some("custom/plan".into());
    role.effort = Some("low".into());
    app.set_role_profile(HarnessRole::WorkflowPlan, role);
    enter(
        &mut app,
        ComposerPopover::WorkflowEffort {
            step_id: "plan".into(),
            value: "default".into(),
            selected_entry: None,
        },
    );
    enter(&mut app, provider("plan", HarnessKind::Codex));
    drop(app);
    let mut app = test_app(root);
    enter(&mut app, provider("plan", HarnessKind::OpenCode));
    let preview = app.effective_workflow_step_profile(&workflow, plan);
    assert_eq!(preview.model.as_deref(), Some("custom/plan"));
    assert_eq!(preview.effort, None);
    assert!(
        app.workflow_model_entries_for_step(&workflow, plan)
            .iter()
            .any(|e| e.value == DEFAULT_OPENCODE_MODEL)
    );
    render_to_text(&mut app, 260, 30);
    let hit = composer_workflow_field_hit(&app, "plan", ComposerWorkflowField::Effort);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(
        matches!(&app.composer.popover, Some(ComposerPopover::WorkflowEffort {
        value, selected_entry: Some(_), ..
    }) if value == "default")
    );
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    let other = app.state_dir.join("other");
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: other.clone(),
        config: crate::harness_config::parse_forgra_config(
            r#"{
            "remembered_opencode":{"plan":{"model":"other/plan","effort":"max"}}
        }"#,
        )
        .unwrap(),
        catalog: Default::default(),
    });
    app.workflow_target_git_root = Some(other);
    assert_eq!(
        app.effective_workflow_step_profile(&workflow, plan),
        preview
    );
    enter(&mut app, model(""));
    enter(&mut app, provider("plan", HarnessKind::Antigravity));
    enter(&mut app, provider("plan", HarnessKind::OpenCode));
    let inherited = app.effective_workflow_step_profile(&workflow, plan);
    assert_eq!(inherited.model.as_deref(), Some("other/plan"));
    assert_eq!(inherited.effort.as_deref(), Some("max"));
    app.workflow_target_git_root = None;
    assert_eq!(
        app.effective_workflow_step_profile(&workflow, plan)
            .effort
            .as_deref(),
        Some("low")
    );
    enter(&mut app, model(DEFAULT_OPENCODE_MODEL));
    assert_eq!(
        app.effective_workflow_step_profile(&workflow, plan).effort,
        None
    );
    let before = app.workflow_overrides.clone();
    let _guard = super::super::guarded_fs::forbid_io();
    app.composer.popover = Some(model(""));
    for _ in 0..2 {
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        render_to_text(&mut app, 260, 30);
    }
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.workflow_overrides, before);
}

#[test]
fn opencode_go_workflow_nodes_and_picker_shorten_labels_and_preserve_full_ids() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.model_catalog
        .harnesses
        .insert(HarnessKind::OpenCode, opencode_go_test_catalog_entry());
    app.forgra_config.harness_profiles.insert(
        "opencode-model".to_owned(),
        HarnessProfile {
            opencode_agent: None,
            harness: HarnessKind::OpenCode,
            model: Some("opencode-go/gpt-6-luna".to_owned()),
            effort: Some("high".to_owned()),
            codex_service_tier: None,
            codex_sandbox: None,
            approval_policy: None,
        },
    );
    for info in crate::harness_config::HARNESS_ROLE_INFOS {
        app.forgra_config
            .roles
            .insert(info.role, "opencode-model".to_owned());
    }
    let workflow_id = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow_id).unwrap();
    let layout = app.composer_workflow_graph_layout(&workflow_id, &graph);
    assert!(
        layout
            .nodes
            .iter()
            .any(|node| node.detail.contains("OpenCode / gpt-6-luna")),
        "{:?}",
        layout
            .nodes
            .iter()
            .map(|node| &node.detail)
            .collect::<Vec<_>>()
    );
    assert!(
        layout
            .nodes
            .iter()
            .all(|node| !node.detail.contains("opencode-go/")),
        "{:?}",
        layout
            .nodes
            .iter()
            .map(|node| &node.detail)
            .collect::<Vec<_>>()
    );
    let entries = app.workflow_model_entries_for_step(&workflow_id, graph.step("plan").unwrap());
    let luna = entries
        .iter()
        .find(|entry| entry.value == "opencode-go/gpt-6-luna")
        .unwrap();
    assert!(luna.label.ends_with("gpt-6-luna"), "{luna:?}");
    assert!(!luna.label.contains("opencode-go/"), "{luna:?}");
    let claude = filter_picker_entries_for_query(entries.clone(), "haiku-5-5");
    assert_eq!(
        claude
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/claude-haiku-5-5"]
    );
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 260, 30);
        assert!(text.contains("gpt-6-luna"), "{text}");
        assert!(!text.contains("opencode-go/"), "{text}");
    }
}

#[test]
fn opencode_go_picker_collisions_show_full_identifiers_and_search_both_names() {
    let entries = picker_entries_for_models(
        HarnessKind::OpenCode,
        vec![
            HarnessModel::plain("opencode-go/glm-5.4"),
            HarnessModel::plain("glm-5.4"),
            HarnessModel::plain("opencode-go/gpt-6-luna"),
        ],
        [],
    );
    assert_eq!(
        entries,
        [
            PickerEntry {
                label: "opencode-go/glm-5.4".to_owned(),
                value: "opencode-go/glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "glm-5.4".to_owned(),
                value: "glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "gpt-6-luna".to_owned(),
                value: "opencode-go/gpt-6-luna".to_owned(),
            },
        ]
    );
    let short = filter_picker_entries_for_query(entries.clone(), "glm-5");
    assert_eq!(
        short
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4", "glm-5.4"]
    );
    let full = filter_picker_entries_for_query(entries, "opencode-go/glm");
    assert_eq!(
        full.iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4"]
    );
}

#[test]
fn command_palette_routes_core_views_without_interactive_picker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();

    assert!(
        app.palette_entries("")
            .iter()
            .all(|entry| entry.label != "Interactive")
    );

    app.execute_palette_entry(
        PaletteEntry::new("Settings", PaletteEntryKind::Core(MainView::Settings)),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));

    app.execute_palette_entry(
        PaletteEntry::new(
            "Archived Tasks",
            PaletteEntryKind::Core(MainView::ArchivedTasks),
        ),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));

    app.execute_palette_entry(
        PaletteEntry::new("Charts", PaletteEntryKind::Core(MainView::Charts)),
        &app_tx,
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Charts))
    ));
}

#[test]
fn chat_draft_transfer_isolated_reuse_and_discard() {
    for selector in ["/codex-review", "/antigravity-plan", "/agy"] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let dashboard = app.active_pane_tab_id().unwrap();
        let workflow = app.composer.workflow_id.clone();
        app.composer.set_prompt(format!("{selector} "));
        app.handle_composer_paste_text("one\ntwo\nthree");
        app.add_composer_png_attachment(composer_png_attachment("sample.png", 2, 1, 8))
            .unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        let id = app.active_pane_tab_id().unwrap();
        assert_ne!(id, dashboard);
        let chat = app.focused_chat().unwrap();
        assert!(chat.is_draft && chat.codex_process_owner.is_none());
        assert!(app.interactive_sessions.is_empty());
        if selector == "/codex-review" {
            assert!(app.composer.prompt_history.is_empty());
            assert_eq!(app.composer.prompt, "/review one\ntwo\nthree");
        } else {
            assert_eq!(app.composer.prompt_history, [selector]);
            assert_eq!(app.composer.prompt, "one\ntwo\nthree");
        }
        assert_eq!(app.composer.collapsed_pastes.len(), 1);
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert!(render_to_text(&mut app, 130, 30).contains("Target:"));
        assert!(app.layout.codex_composer_control_hits.is_empty());
        app.reload_tui_config();
        app.activate_tab_by_id(dashboard);
        assert_eq!(app.composer.mode, ComposerMode::Workflow);
        assert_eq!(app.composer.workflow_id, workflow);
        assert!(!app.composer.has_chat_input());
        let harness = app.composer.interactive_harness;
        let preset = app.composer.interactive_preset;
        app.open_chat_draft(harness, preset, 0);
        let empty = app.active_pane_tab_id().unwrap();
        assert_ne!(empty, id);
        app.composer.targets.entry(harness).or_default().model = Some("custom".into());
        app.composer.popover = Some(ComposerPopover::Target { selected: 1 });
        app.activate_tab_by_id(dashboard);
        app.open_chat_draft(harness, preset, 0);
        assert_eq!(app.active_pane_tab_id(), Some(empty));
        assert!(app.composer.popover.is_none());
        assert_eq!(
            app.composer.active_target_config().model.as_deref(),
            Some("custom")
        );
        app.close_active_tab();
        assert!(app.confirmation.is_none());
        app.activate_tab_by_id(id);
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert_ne!(
            app.composer.active_target_config().model.as_deref(),
            Some("custom")
        );
        app.close_active_tab();
        assert_eq!(
            app.current_visible_modal_dialog(),
            Some(VisibleModalDialog::Confirmation)
        );
        assert!(matches!(
            app.confirmation.take(),
            Some((_, ConfirmAction::DiscardChat { .. }))
        ));
        app.close_active_pane();
        assert!(matches!(
            app.confirmation.take(),
            Some((_, ConfirmAction::ClosePane { .. }))
        ));
        assert!(!app.request_quit());
        assert!(app.confirmation.unwrap().0.contains("draft"));
    }
}

#[test]
fn live_chat_status_variants() {
    let mut tab = codex_session_stub("Chat");
    let palette = ThemePalette::default();
    let label = |tab: &CodexSessionTab, width| {
        tab.live_status(IconMode::Unicode, 0, palette, width)
            .map(|line| line.to_string())
            .unwrap_or_default()
    };
    assert_eq!(label(&tab, 80), "◐ Working");
    tab.active_tools = 1;
    assert_eq!(label(&tab, 80), "◐ Working · 1 tool");
    tab.active_tools = 3;
    for (width, expected) in [
        (19, "◐ Working · 3 tools"),
        (18, "◐ Working · 3"),
        (12, "◐ 3"),
        (2, "◐"),
        (0, ""),
    ] {
        assert_eq!(label(&tab, width), expected);
    }
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        for frame in 0..4 {
            let line = tab.live_status(mode, frame, palette, 80).unwrap();
            assert_eq!(
                line.spans[0].content,
                super::super::tui_running_status_icon(mode, frame)
            );
            for index in [0, 2] {
                let style = line.spans[index].style;
                assert_eq!(style.fg, Some(palette.accent));
                assert!(style.add_modifier.contains(Modifier::BOLD));
            }
            assert_eq!(line.spans[1].style.fg, Some(palette.text));
        }
    }
    let mut options = codex_launch_options("");
    options.compact = true;
    tab.active_options = Some(options);
    assert_eq!(label(&tab, 80), "◐ Compacting");
    tab.pending_question = Some(codex_session_pending_question_stub());
    assert_eq!(label(&tab, 80), "? Waiting for input");
    assert_eq!(label(&tab, 10), "?");
    tab.cancellation_token.cancel();
    assert_eq!(label(&tab, 80), "◐ Stopping");
    tab.status = CodexSessionStatus::Idle;
    assert_eq!(label(&tab, 80), "");
    tab.status = CodexSessionStatus::Failed("failed".into());
    assert_eq!(label(&tab, 80), "");
}

#[test]
fn live_chat_status_click_and_repaint() {
    let (_temp, root) = temp_root();
    let path = root.join("older.md");
    let (mut app, tx, logs) = test_app_with_channels(root);
    let mut tab = codex_session_stub("Chat");
    fs::write(
        &path,
        encoded_transcript(&TranscriptEvent::agent("x".repeat(131_072) + "tail")),
    )
    .unwrap();
    let mut folds = TranscriptFoldState::default();
    folds.section = Some(0);
    let older = super::super::tasks::indexed_history(&path, &folds, false, None)
        .unwrap()
        .unwrap();
    tab.history = Some((1, older));
    tab.follow_tail = false;
    tab.ask = Some(super::super::ask_chat::AskKey {
        task: uuid::Uuid::new_v4(),
        sequence: 1,
    });
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.transcript_fold_states.insert(id, folds);
    app.handle_codex_session_event(id, CodexSessionEvent::ActiveTools(3));
    app.handle_codex_session_event_with_sender(id, 0, CodexSessionEvent::ActiveTools(8), None);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [130, 130, 120, 140] {
        assert!(app.next_animation_redraw_at(Instant::now()).is_some());
        let buffer = render_to_buffer(&mut app, width, 32);
        let content = buffer_area_text(&buffer, app.layout.main_content.unwrap());
        assert!(content.contains("Answer part 1 of 3"), "{content}");
        assert!(app.layout.progress_hits.is_empty());
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        let (working_x, status_y) =
            text_position_in_row(&buffer, " Working · 3 tools", area.y).expect("rendered status");
        let status_width = 1 + super::super::display_width(" Working · 3 tools") as u16;
        let status_x = working_x - 1;
        assert_eq!(status_y, area.y);
        assert!(header.trim_end().contains("Working · 3 tools"), "{header}");
        let left = buffer_row_text(&buffer, status_y, area.x, status_x - area.x);
        let start = area.x + super::super::display_width(left.trim_end()) as u16;
        assert!(header.ends_with("Read-Only"), "{header}");
        let right_start = area.right() - super::super::display_width("Read-Only") as u16;
        assert_eq!(status_x, start + (right_start - start - status_width) / 2);
        assert!(status_x + status_width < right_start);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    assert_eq!(app.composer.prompt, "xxxx");
    app.focus_pane = FocusPane::Main;
    let buffer = render_to_buffer(&mut app, 140, 32);
    let area = app.layout.composer.unwrap();
    let (working_x, _) =
        text_position_in_row(&buffer, " Working · 3 tools", area.y).expect("rendered status");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        working_x - 1,
        area.y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(app.progress_dialog.is_none());
    assert!(
        !app.palette_entries("")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    assert!(
        !app.palette_entries("agent progress")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    app.handle_codex_session_event(id, CodexSessionEvent::ActiveTools(1));
    let buffer = render_to_buffer(&mut app, 140, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Working · 1 tool"), "{text}");
    assert!(!text.contains("Agent Progress"), "{text}");
    assert!(!text.contains("No progress reported"));
}

#[test]
fn chat_draft_stop_after_dispatch_warns_about_delivery() {
    for local in [true, false] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
        let id = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt("sent".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        app.focused_chat()
            .unwrap()
            .pending_first_send
            .as_ref()
            .unwrap()
            .dispatch_claimed
            .store(true, std::sync::atomic::Ordering::Release);
        if local {
            app.stop_codex_session_turn(id);
        } else {
            app.handle_codex_session_event(id, CodexSessionEvent::Stopped);
        }
        assert!(app.status_message.unwrap().contains("Delivery uncertain"));
        assert!(!app.composer.has_chat_input());
    }
}

#[test]
fn chat_draft_pending_and_recovery() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        let id = app.active_pane_tab_id().unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for message in ["one\ntwo", "three", "four"] {
            app.composer.set_prompt(message.into());
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(!app.composer.has_chat_input());
            let tab = app.focused_chat().unwrap();
            assert_eq!(
                tab.semantic_transcript
                    .iter()
                    .filter_map(native_prompt_text)
                    .collect::<Vec<_>>(),
                [message]
            );
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for width in [100, 100, 80] {
                    let buffer = render_to_buffer(&mut app, width, 30);
                    let (x, y) = text_position(&buffer, message.lines().next().unwrap()).unwrap();
                    let bg = user_message_background(app.palette.composer_bg);
                    assert_eq!(buffer[(x + 12, y)].bg, bg);
                    app.handle_key(
                        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                }
            }
            app.composer.set_prompt(message.into());
            app.handle_key(enter, &tx, &logs).unwrap();
            assert_eq!(app.status_message.as_deref(), Some("Still sending"));
            assert!(app.composer.prompt_history.is_empty());
            if message == "four" {
                let now = Instant::now();
                let mut guard = ComposerPlainEnterPasteGuard::default();
                for event in ordinary_text_key_events("ab") {
                    guard.push_event(&mut app, event, now);
                }
                app.status_message = None;
                assert!(
                    guard
                        .push_event(&mut app, Event::Key(enter), now)
                        .is_empty()
                );
                assert_eq!(app.status_message.as_deref(), Some("Still sending"));
                app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
                assert!(
                    guard
                        .flush_due_events(now + COMPOSER_PASTE_ENTER_GUARD)
                        .is_empty()
                );
                assert_eq!(app.composer.prompt, message);
                assert_eq!(app.composer.prompt_history, [message]);
            } else {
                app.handle_codex_session_event(id, CodexSessionEvent::Stopped);
                assert_eq!(app.composer.prompt, message);
                assert!(app.focused_chat().unwrap().semantic_transcript.is_empty());
            }
            app.composer.clear_prompt();
            assert!(app.has_unsent_chat(app.active_pane_tab().unwrap()));
        }
        for expected in ["three", "one\ntwo"] {
            app.handle_key(ctrl_key('r'), &tx, &logs).unwrap();
            app.handle_key(enter, &tx, &logs).unwrap();
            assert_eq!(app.composer.prompt, expected);
            app.composer.clear_prompt();
        }
        assert!(!app.has_unsent_chat(app.active_pane_tab().unwrap()));
    }
}

#[test]
fn chat_draft_burst_guard() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let now = Instant::now();
    let mut single = ComposerPlainEnterPasteGuard::default();
    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    for event in ordinary_text_key_events("a") {
        single.push_event(&mut app, event, now);
    }
    assert!(single.push_event(&mut app, enter, now).is_empty());
    let next = ordinary_text_key_events("s").into_iter().next().unwrap();
    assert_eq!(single.push_event(&mut app, next, now).len(), 2);
    let resumed = now + Duration::from_secs(1);
    for event in ordinary_text_key_events("x") {
        single.push_event(&mut app, event, resumed);
    }
    assert!(
        single
            .push_event(
                &mut app,
                Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                resumed
            )
            .is_empty()
    );
    let next = ordinary_text_key_events("y").into_iter().next().unwrap();
    assert_eq!(single.push_event(&mut app, next, resumed).len(), 2);
    for delay in [0, 10, 11, 100] {
        let mut guard = ComposerPlainEnterPasteGuard::default();
        let later = now + Duration::from_millis(delay);
        for (event, at) in ordinary_text_key_events("ab").into_iter().zip([now, later]) {
            assert_eq!(guard.push_event(&mut app, event, at).len(), 1);
        }
        let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            guard.push_event(&mut app, enter.clone(), later).is_empty(),
            delay <= 10
        );
        if delay <= 10 {
            let more = ordinary_text_key_events("c").into_iter().next().unwrap();
            assert_eq!(
                guard
                    .push_event(&mut app, more, later + Duration::from_millis(145))
                    .len(),
                2
            );
            assert!(
                guard
                    .push_event(&mut app, enter, later + Duration::from_millis(146))
                    .is_empty()
            );
            let modified = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
            assert_eq!(
                guard
                    .push_event(
                        &mut app,
                        modified.clone(),
                        later + Duration::from_millis(147)
                    )
                    .last(),
                Some(&modified)
            );
        }
    }
}

#[test]
fn chat_draft_first_send_and_queued_followup() {
    for harness in InteractiveHarness::all() {
        for image_only in [false, true] {
            let (_temp, root) = writable_chat_root(harness);
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            app.captured_chat_launches = Some(Vec::new());
            if harness == InteractiveHarness::Claude {
                app.cached_claude_skills = vec!["grill-me".into()];
            } else {
                app.cached_skill_names = vec!["grill-me".into()];
            }
            app.open_chat_draft(harness, InteractivePreset::Default, 0);
            let id = app.active_pane_tab_id().unwrap();
            let cwd = app.focused_chat().unwrap().cwd.clone();
            app.target_input = root.join("missing").to_string();
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(app.interactive_sessions.is_empty());
            app.composer.set_prompt("/terminal".into());
            assert!(app.composer_slash_command_matches().is_empty());
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(app.error_message.take().unwrap().contains("unavailable"));
            app.composer.clear_prompt();
            if image_only {
                app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
                    .unwrap();
            } else {
                app.composer.set_prompt("/grill-me explain".into());
            }
            app.handle_key(enter, &tx, &logs).unwrap();
            assert_eq!(app.interactive_sessions.len(), 1, "{:?}", app.error_message);
            assert_eq!(app.active_pane_tab_id(), Some(id));
            assert_eq!(app.focus_pane, FocusPane::Composer);
            assert_eq!(app.focused_chat().unwrap().cwd, cwd);
            assert!(!app.focused_chat().unwrap().is_draft);
            let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
            assert_eq!(launch.image_attachments.len(), usize::from(image_only));
            if image_only {
                let mut legacy = launch.clone();
                legacy.display_prompt = None;
                assert!(legacy.needs_legacy_marker());
                assert_eq!(
                    native_prompt_text(&launch_prompt_marker(1, &legacy).unwrap()),
                    Some("[1 image(s)]")
                );
            }
            let marker = launch_prompt_marker(1, launch).unwrap();
            assert_eq!(
                native_prompt_text(&marker),
                Some(if image_only {
                    "[1 image(s)]"
                } else {
                    "/grill-me explain"
                })
            );
            assert!(app.composer.prompt_history.is_empty());
            assert!(!app.composer.has_chat_input());
            let mut guard = ComposerPlainEnterPasteGuard::default();
            let now = Instant::now();
            let command = if harness == InteractiveHarness::Antigravity {
                app.codex_session_tab_mut_by_id(id).unwrap().acp_settings =
                    Some(crate::acp::Session {
                        provider: Some(HarnessKind::Antigravity),
                        completed_compaction_ids: Default::default(),
                        last_session_usd: None,
                        opencode_context: None,
                        session_id: "s-1".into(),
                        cwd: root.clone(),
                        config: serde_json::Value::Null,
                        commands: json!([{"name": "example", "description": "Provider command"}]),
                        images: Some(true),
                        copilot: None,
                        writable_agent: None,
                    });
                "/example"
            } else {
                "/grill-me"
            };
            for event in ordinary_text_key_events(command) {
                for event in guard.push_event(&mut app, event, now) {
                    handle_terminal_event(&mut app, &tx, &logs, event).unwrap();
                }
            }
            assert!(app.composer.slash_completion.is_some());
            assert!(
                guard
                    .push_event(&mut app, Event::Key(enter), now)
                    .is_empty()
            );
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            assert!(
                guard
                    .flush_due_events(now + COMPOSER_PASTE_ENTER_GUARD)
                    .is_empty()
            );
            assert_eq!(app.composer.prompt, command);
            app.composer.clear_prompt();
            app.composer.slash_completion = None;
            if !image_only {
                assert_eq!(app.composer.prompt_history, ["/grill-me explain"]);
            }
            app.composer.set_prompt("next".into());
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
                &tx,
                &logs,
            )
            .unwrap();
            assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
            assert!(!app.composer.prompt_history.iter().any(|s| s == "next"));
            if image_only {
                app.composer.set_prompt("last".into());
                app.add_composer_png_attachment(composer_png_attachment("last.png", 2, 1, 8))
                    .unwrap();
                app.handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
                    &tx,
                    &logs,
                )
                .unwrap();
                app.handle_codex_session_event(
                    id,
                    CodexSessionEvent::Failed {
                        error: "previous turn failed".into(),
                    },
                );
                assert!(app.focused_chat().unwrap().queued_turns.is_empty());
                assert!(app.has_unsent_chat(app.active_pane_tab().unwrap()));
                for expected in ["last", "next"] {
                    app.handle_key(ctrl_key('r'), &tx, &logs).unwrap();
                    app.handle_key(enter, &tx, &logs).unwrap();
                    assert_eq!(app.composer.prompt, expected);
                    assert_eq!(
                        app.composer.image_attachments.len(),
                        usize::from(expected == "last")
                    );
                    app.composer.clear_submitted_prompt_and_attachments();
                }
                continue;
            }
            let tab = app.codex_session_tab_mut_by_id(id).unwrap();
            prepare_next_queued_codex_session_turn(id, tab).unwrap();
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Failed {
                    error: "resume failed".into(),
                },
            );
            assert_eq!(app.composer.prompt, "next");
            assert!(
                !app.focused_chat()
                    .unwrap()
                    .semantic_transcript
                    .iter()
                    .any(|event| native_prompt_text(event) == Some("next"))
            );
        }
    }
}

#[test]
fn chat_clear_completion_input_and_render_are_disk_free() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(harness, InteractivePreset::Review, 0);
        let id = app.active_pane_tab_id();
        app.cached_skill_names = vec!["clean".into(), "cl".into()];
        app.composer.prompt_history.push("shared".into());
        for click in [false, true] {
            app.add_composer_png_attachment(composer_png_attachment("discard.png", 2, 1, 8))
                .unwrap();
            {
                let _guard = super::super::guarded_fs::forbid_io();
                for c in "/cl".chars() {
                    app.handle_key(
                        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                    render_to_text(&mut app, 120, 30);
                }
                let rows = app.composer_slash_command_matches();
                if harness == InteractiveHarness::Claude {
                    assert!(rows.iter().all(|row| row.name != "/cl"));
                } else {
                    assert_eq!(rows[0].name, "/cl");
                    assert!(app.slash_enter_submits_prompt());
                }
                let index = rows.iter().position(|row| row.name == "/clear").unwrap();
                for _ in 0..index {
                    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &logs)
                        .unwrap();
                }
                assert!(!app.slash_enter_submits_prompt());
                render_to_text(&mut app, 120, 30);
            }
            if click {
                let index = app
                    .composer_slash_command_matches()
                    .iter()
                    .position(|row| row.name == "/clear")
                    .unwrap();
                let hit = popover_hit(
                    &app,
                    |kind| matches!(kind, PopoverHitKind::ComposerSlashCommand(i) if *i==index),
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
            } else {
                app.handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &tx,
                    &logs,
                )
                .unwrap();
            }
            assert_eq!(app.active_pane_tab_id(), id);
            assert!(!app.composer.has_chat_input());
            assert!(app.composer.slash_completion.is_none());
            assert_eq!(app.composer.prompt_history, ["shared"]);
            assert!(app.interactive_sessions.is_empty());
            assert_eq!(app.tabs.len(), 2);
        }
    }
}

#[test]
fn chat_clear_keeps_queue_and_reopens_idle_or_failed_sessions() {
    for harness in InteractiveHarness::all() {
        for running in [true, false] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(vec![]);
            app.open_chat_draft(harness, InteractivePreset::Plan, 0);
            let old = app.active_pane_tab_id().unwrap();
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            app.composer.set_prompt("original".into());
            app.handle_key(enter, &tx, &logs).unwrap();
            app.handle_codex_session_event(old, CodexSessionEvent::PromptSent);
            let session = app.focused_chat().unwrap().session_id;
            if running {
                app.composer.set_prompt("next".into());
                app.handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
                    &tx,
                    &logs,
                )
                .unwrap();
            } else {
                app.handle_codex_session_event(
                    old,
                    CodexSessionEvent::Failed {
                        error: "failed".into(),
                    },
                );
            }
            app.composer.set_prompt("/clear".into());
            app.refresh_slash_completion(false);
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(app.pane_tree.pane_for_tab(old).is_none());
            assert!(app.focused_chat().unwrap().queued_turns.is_empty());
            assert_eq!(app.interactive_sessions.len(), 1);
            assert!(app.focused_chat().unwrap().is_draft);
            app.composer.interactive_preset = InteractivePreset::Review;
            app.persist_composer_config();
            app.open_interactive_session_card(session);
            assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
            assert!(!app.composer.has_chat_input());
            assert_eq!(app.active_pane_tab_id(), Some(old));
            assert_eq!(
                app.focused_chat().unwrap().queued_turns.len(),
                usize::from(running)
            );
            assert_eq!(app.focused_chat().unwrap().status.is_running(), running);
        }
    }
}

#[test]
fn chat_clear_detached_codex_releases_only_replayable_stopped_turns() {
    for (valid, failed) in [(true, false), (false, false), (true, true)] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
        let id = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt("first".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::AcpLaunchStarted(tokio::sync::oneshot::channel().0),
        );
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        let record = &mut app.interactive_sessions[0];
        let session = record.id;
        record.turns[0].acp_launch.as_mut().unwrap().native_thread = Some("thread".into());
        let content = if valid {
            encode_transcript_event(&TranscriptEvent::agent("answer")).unwrap()
        } else {
            "<!-- forgra:transcript-v2 {} -->".into()
        };
        fs::write(record.transcript_path.as_ref().unwrap(), content).unwrap();
        app.clear_chat_in_place();
        if failed {
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Failed {
                    error: "provider failure".into(),
                },
            );
        } else {
            app.abort_interactive_session_card(session);
        }
        assert_eq!(app.tab_index_by_id(id).is_none(), valid && !failed);
        app.open_interactive_session_card(session);
        assert_eq!(app.focused_chat().unwrap().session_id, session);
        if failed {
            assert!(
                matches!(&app.focused_chat().unwrap().status, CodexSessionStatus::Failed(e) if e == "provider failure")
            );
        }
    }
}

#[test]
fn chat_clear_prefix_shortcuts_and_quit() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let key = |app: &mut TuiApp, code, mods| {
        app.handle_key(KeyEvent::new(code, mods), &tx, &logs)
            .unwrap()
    };
    for (prefix, code, mods, expected) in [
        ("/cl", KeyCode::Tab, KeyModifiers::NONE, "/clear"),
        ("/cl", KeyCode::Esc, KeyModifiers::NONE, "/cl"),
        ("/cl", KeyCode::Enter, KeyModifiers::SHIFT, "/cl\n"),
        ("/pl", KeyCode::Enter, KeyModifiers::NONE, ""),
    ] {
        app.composer.clear_prompt();
        for c in prefix.chars() {
            key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
        }
        key(&mut app, code, mods);
        assert_eq!(app.composer.prompt.trim_end_matches(' '), expected);
    }
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    for c in "/agy-r".chars() {
        key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.composer.interactive_harness,
        InteractiveHarness::Antigravity
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    assert!(app.review_picker.is_some());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.composer.prompt.is_empty());
    for c in "/qui".chars() {
        key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    assert!(key(&mut app, KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.composer.prompt_history.last().unwrap(), "/quit");
}

#[test]
fn chat_draft_clear_preserves_busy_codex_and_fresh_replays() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("original".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.composer.set_prompt("/clear".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_ne!(app.active_pane_tab_id(), Some(id));
    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
    app.activate_tab_by_id(id);
    assert!(app.focused_chat().unwrap().status.is_running());
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/fr".into());
    app.refresh_slash_completion(false);
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_eq!(app.captured_chat_launches.unwrap()[1].prompt, "original");
}

#[test]
fn chat_draft_fresh_and_compact_preserve_input_on_preflight_failure() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("original".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    let launch = app.interactive_sessions[0].turns[0]
        .acp_launch
        .as_mut()
        .unwrap();
    launch.skill = Some("missing-forgra-test-skill".into());
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("skill unavailable")
    );
    assert_eq!(app.composer.prompt, "/fresh");
    fs::write(forgra_root(&root).join("config.json"), "{").unwrap();
    app.composer.set_prompt("/compact".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("config.json")
    );
    assert_eq!(app.composer.prompt, "/compact");
    assert_eq!(app.interactive_sessions[0].turns.len(), 1);
    assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
}

#[test]
fn chat_draft_fresh_rechecks_image_support() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            crate::harness_catalog::parse_codex_debug_models(
                r#"[{"id":"text-only","inputModalities":["text"]}]"#,
            )
            .unwrap(),
        )]),
    };
    app.composer.active_target_config_mut().model = Some("text-only".into());
    app.composer.set_prompt("/fresh".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(app.error_message.as_deref().unwrap().contains("text-only"));
    app.composer.active_target_config_mut().model = None;
    app.model_catalog = HarnessCatalog::with_static_fallbacks();
    let image = &app.interactive_sessions[0]
        .last_replay()
        .unwrap()
        .image_attachments[0];
    fs::write(&image.path, []).unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("attachment unavailable")
    );
    assert_eq!(app.composer.prompt, "/fresh");
    assert_eq!(app.captured_chat_launches.unwrap().len(), 1);
}

#[test]
fn chat_draft_fresh_attachment_recovery() {
    let (_temp, root) = writable_chat_root(InteractiveHarness::OpenCode);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(
        InteractiveHarness::Antigravity,
        InteractivePreset::Default,
        0,
    );
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("first".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.status = CodexSessionStatus::Idle;
    tab.harness = InteractiveHarness::OpenCode;
    app.composer.interactive_harness = InteractiveHarness::OpenCode;
    let file = super::super::opencode::Snapshot::sample();
    app.composer.text_files.push(file.clone());
    for command in ["/compact extra", "/compact", "/fresh"] {
        app.composer.set_prompt(command.into());
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, command);
        assert_eq!(app.composer.text_files, std::slice::from_ref(&file));
        assert_eq!(app.active_pane_tab_id(), Some(id));
    }
    app.composer.set_prompt("/fresh second".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let linked = app.active_pane_tab_id().unwrap();
    assert_ne!(id, linked, "{:?}", app.error_message);
    let sent = &app.captured_chat_launches.as_ref().unwrap()[1];
    let blocks = super::super::opencode::resources(&sent.text_files, &app.state_dir, None).unwrap();
    assert_eq!(blocks[0]["resource"]["text"], "approved");
    app.handle_codex_session_event(linked, CodexSessionEvent::Stopped);
    app.activate_tab_by_id(id);
    assert_eq!(app.composer.prompt, "/fresh second");
    assert_eq!(app.composer.text_files, [file]);
}

#[test]
fn chat_draft_fresh_inherits_originating_preset() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(Vec::new());
    let dashboard = app.active_pane_tab_id().unwrap();
    let agy = InteractiveHarness::Antigravity;
    app.open_chat_draft(agy, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("first".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.activate_tab_by_id(dashboard);
    app.open_chat_draft(agy, InteractivePreset::Review, 0);
    app.activate_tab_by_id(id);
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/fresh second".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert_ne!(app.active_pane_tab_id(), Some(id));
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    let linked = app.active_pane_tab_id().unwrap();
    assert_eq!(app.focus_pane, FocusPane::Composer);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "z");
    assert_eq!(
        app.focused_chat()
            .unwrap()
            .semantic_transcript
            .iter()
            .find_map(native_prompt_text),
        Some("second")
    );
    assert_eq!(app.composer.prompt_history, ["first"]);
    app.handle_codex_session_event(linked, CodexSessionEvent::Stopped);
    assert!(app.focused_chat().unwrap().semantic_transcript.is_empty());
    app.activate_tab_by_id(id);
    assert_eq!(app.composer.prompt, "/fresh second");
    assert_eq!(
        app.captured_chat_launches.unwrap()[1].preset,
        InteractivePreset::Plan
    );
}

#[test]
fn chat_draft_provider_defaults_are_independent() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard = app.active_pane_tab_id().unwrap();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let older = app.active_pane_tab_id().unwrap();
    app.activate_tab_by_id(dashboard);
    let agy = InteractiveHarness::Antigravity;
    app.open_chat_draft(agy, InteractivePreset::Default, 0);
    app.composer.targets.entry(agy).or_default().model = Some("latest".into());
    app.persist_composer_config();
    app.activate_tab_by_id(older);
    app.composer.interactive_preset = InteractivePreset::Review;
    app.persist_composer_config();
    app.activate_tab_by_id(dashboard);
    app.open_chat_draft(agy, InteractivePreset::Plan, 0);
    assert_eq!(
        app.composer.active_target_config().model.as_deref(),
        Some("latest")
    );
}

#[test]
fn chat_draft_failed_initialization_keeps_input() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        let id = app.active_pane_tab_id().unwrap();
        app.codex_session_tab_mut_by_id(id)
            .unwrap()
            .cwd
            .push("missing");
        app.composer.set_prompt("try again".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.error_message.is_some());
        assert!(app.focused_chat().unwrap().is_draft);
        assert!(app.interactive_sessions.is_empty());
        assert_eq!(app.composer.prompt, "try again");
        assert!(app.composer.prompt_history.is_empty());
    }
}

#[test]
fn antigravity_automatic_pickers_preserve_inherited_chat_and_step_choices() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "harness_profiles":{"shared":{"harness":"agy","model":"Gemini 3.5 Flash","effort":"Medium"}},
        "roles":{"implement":"shared","plan":"shared"}
    }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let step = graph.step("plan").unwrap();
    for field in [ComposerWorkflowField::Model, ComposerWorkflowField::Effort] {
        render_to_text(&mut app, 240, 30);
        let hit = composer_workflow_field_hit(&app, "plan", field);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        assert!(matches!(
            app.composer.popover,
            Some(
                ComposerPopover::WorkflowModel {
                    selected_entry: Some(0),
                    ..
                } | ComposerPopover::WorkflowEffort {
                    selected_entry: Some(0),
                    ..
                }
            )
        ));
        app.handle_composer_popover_key(enter);
    }
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.focus_pane = FocusPane::Composer;
    assert!(render_to_text(&mut app, 200, 30).contains("Helium / High"));
    for focus in [ComposerFocus::Model, ComposerFocus::Effort] {
        app.composer.focus = focus;
        app.handle_key(enter, &app_tx, &log_tx).unwrap();
        assert!(matches!(
            app.composer.popover,
            Some(
                ComposerPopover::Model {
                    selected_preset: Some(0),
                    ..
                } | ComposerPopover::Effort {
                    selected_entry: Some(0),
                    ..
                }
            )
        ));
        app.handle_composer_popover_key(enter);
    }
    let mut profile = app.effective_role_profile(HarnessRole::ImplementMedium);
    profile.model = Some("Gemini 4 Neon".into());
    profile.effort = Some("High".into());
    app.set_role_profile(HarnessRole::ImplementMedium, profile);
    let options = app
        .interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("Gemini Helium"));
    assert_eq!(options.effort.as_deref(), Some("High"));
    let profile = app
        .workflow_preview_profiles(&workflow)
        .launch_profile(step);
    assert_eq!(profile.model.as_deref(), Some("Gemini 3.5 Flash"));
    assert_eq!(profile.effort.as_deref(), Some("Medium"));
}

#[test]
fn interactive_image_submit_checks_antigravity_default_after_paste() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer
        .targets
        .remove(&InteractiveHarness::Antigravity);
    app.model_catalog.harnesses.insert(
        HarnessKind::Antigravity,
        crate::harness_catalog::parse_codex_debug_models(
            r#"{"id":"Gemini Helium","capabilities":{"input":{"text":true,"image":false}}}"#,
        )
        .unwrap(),
    );
    set_test_clipboard_image(Some(tiny_clipboard_image()));
    app.handle_key(ctrl_key('v'), &app_tx, &log_tx).unwrap();
    set_test_clipboard_image(None);
    let screen = render_to_text(&mut app, 80, 24);
    let prompt = rendered_composer_prompt_area(&app);
    assert!(
        screen
            .lines()
            .nth(usize::from(prompt.y - 1))
            .unwrap()
            .contains("image-1.png")
    );
    assert!(app.error_message.is_none());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("Antigravity model 'Helium'")
    );
    assert_eq!(app.composer.image_attachments.len(), 1);
}

#[test]
fn interactive_codex_image_submit_retains_draft_until_model_switch() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex");
    session.cwd = app.base_dir.clone();
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    attach_codex_session_record_for_tab(&mut app, tab_id, "text-only");
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("Look here".to_owned());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    app.composer.targets.insert(
        InteractiveHarness::Codex,
        ComposerTargetConfig {
            agent_selection: Default::default(),
            model: Some("text-only".to_owned()),
            effort: None,
            codex_service_tier: None,
            model_presets: Vec::new(),
        },
    );
    app.model_catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Codex,
            crate::harness_catalog::parse_codex_debug_models(
                r#"[{"id":"text-only","inputModalities":["text"]},{"id":"vision","inputModalities":["image","text"]}]"#
            ).unwrap(),
        )]),
    };
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some(
            "Codex model 'text-only' is advertised as text-only and cannot receive image attachments"
        )
    );
    assert_eq!(app.composer.image_attachments.len(), 1);
    assert_eq!(app.composer.prompt, "Look here");
    assert!(
        !interactive_transcript_dir(&app.base_dir)
            .join("attachments")
            .exists()
    );

    app.composer.popover = Some(ComposerPopover::Model {
        value: "vision".to_owned(),
        open_effort_after_selection: false,
        selected_preset: None,
    });
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    assert!(app.composer.prompt.is_empty() && app.composer.image_attachments.is_empty());
    let Some(MainTabKind::CodexSession(tab)) = active_tab_kind_mut(&mut app) else {
        panic!("expected Codex session");
    };
    assert_eq!(tab.queued_turns.len(), 1);
    let options = tab.queued_turns.pop_front().unwrap().options;
    assert_eq!(options.harness_options.model.as_deref(), Some("vision"));
    assert_eq!(options.prompt, "Look here");
    assert_eq!(options.image_attachments.len(), 1);
    assert!(options.image_attachments[0].path.is_file());
}

#[test]
fn interactive_codex_options_gate_untrusted_repo_full_access_profile() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access",
                    "codex_sandbox": "danger_full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let app = test_app(root);

    let options =
        app.interactive_harness_options(InteractiveHarness::Codex, InteractivePreset::Plan);

    assert_eq!(options.approval_policy, Some(ApprovalPolicy::AskUser));
    assert_eq!(options.codex_sandbox, None);
}

#[test]
fn standalone_chat_options_use_launch_project_config_and_trust() {
    use crate::harness_adapters::CodexServiceTier;
    use crate::runtime_config::load_validated_forgra_config;
    use InteractiveHarness::*;
    use InteractivePreset as Mode;
    let cases = [
        (
            Codex,
            Mode::Default,
            r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access","codex_service_tier":"standard"}},"roles":{"implement_medium":"work"}}"#,
            r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access","codex_service_tier":"fast"}},"roles":{"implement_medium":"work"}}"#,
            None,
            Some(CodexServiceTier::Fast),
        ),
        (
            OpenCode,
            Mode::Default,
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access","opencode_agent":"owner-agent"}},"roles":{"implement_medium":"work"}}"#,
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"ask_user","opencode_agent":"target-agent"}},"roles":{"implement_medium":"work"}}"#,
            Some("target-agent"),
            None,
        ),
        (
            OpenCode,
            Mode::Plan,
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access","opencode_agent":"owner-agent"}},"roles":{"plan":"work"}}"#,
            r#"{"harness_profiles":{"work":{"harness":"opencode","approval_policy":"full_access","opencode_agent":"target-agent"}},"roles":{"plan":"work"}}"#,
            Some("target-agent"),
            None,
        ),
    ];
    for (harness, preset, owner_config, target_config, expected_agent, expected_tier) in cases {
        let (_temp, owner) = temp_git_root();
        let target = owner.join("nested-target");
        fs::create_dir_all(&target).unwrap();
        init_git_repo(&target);
        write_forgra_config(&owner, owner_config);
        write_forgra_config(&target, target_config);
        let owner_settings = load_validated_forgra_config(&owner).unwrap();
        match harness {
            Codex => {
                crate::codex_trust::trust_codex_config(&owner, &owner_settings).unwrap();
            }
            OpenCode => {
                crate::opencode_trust::trust_opencode_config(&owner, &owner_settings).unwrap();
                crate::opencode_trust::trust_opencode_repository_only(&target).unwrap();
            }
            Antigravity | Muse | InteractiveHarness::Claude | InteractiveHarness::Copilot => {
                unreachable!()
            }
        }
        let (mut app, tx, logs) = test_app_with_channels(owner);
        app.target_input = target.to_string();
        app.captured_chat_launches = Some(Vec::new());
        app.open_chat_draft(harness, preset, 0);
        assert_eq!(app.focused_chat().unwrap().cwd, target);
        app.composer.set_prompt("hello".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();

        let launches = app.captured_chat_launches.as_ref().unwrap();
        assert_eq!(
            launches.len(),
            1,
            "{harness:?} {preset:?}: {:?}",
            app.error_message
        );
        let options = &launches[0].harness_options;
        if harness == OpenCode && preset == Mode::Plan {
            assert!(launches[0].restricted_read_only());
            assert!(!crate::opencode_trust::launch_trust_for_repo(&target).full_access);
        }
        assert_eq!(
            options.approval_policy,
            Some(ApprovalPolicy::AskUser),
            "{harness:?} {preset:?}"
        );
        assert_eq!(options.codex_sandbox, None, "{harness:?} {preset:?}");
        assert_eq!(
            options.opencode_agent.as_deref(),
            expected_agent,
            "{harness:?} {preset:?}"
        );
        assert_eq!(
            options.codex_service_tier, expected_tier,
            "{harness:?} {preset:?}"
        );
    }
}

#[test]
fn plan_handoff_options_use_owner_permissions_and_worktree_speed() -> anyhow::Result<()> {
    use crate::harness_adapters::CodexServiceTier;
    use crate::runtime_config::load_validated_forgra_config;
    let (_temp, owner) = temp_git_root();
    write_forgra_config(
        &owner,
        r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"full_access","codex_sandbox":"danger_full_access","codex_service_tier":"standard"}},"roles":{"implement_medium":"work"}}"#,
    );
    let repo = GitRepo::require(&owner)?;
    let managed = repo.acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")?;
    write_forgra_config(
        &managed,
        r#"{"harness_profiles":{"work":{"harness":"codex","approval_policy":"ask_user","codex_service_tier":"fast"}},"roles":{"implement_medium":"work"}}"#,
    );
    let owner_settings = load_validated_forgra_config(&owner)?;
    crate::codex_trust::trust_codex_config(&owner, &owner_settings)?;
    let (mut app, _tx, _logs) = test_app_with_channels(owner);
    let mut composer = app.composer.clone();
    composer.mode = ComposerMode::Interactive;
    composer.interactive_harness = InteractiveHarness::Codex;
    composer.interactive_preset = InteractivePreset::Default;
    let plan = PlanImplementation {
        foreground: false,
        origin: PlanOrigin {
            tab_id: 1,
            session_id: uuid::Uuid::new_v4(),
            generation: 0,
        },
        choice: PlanChoice::ImplementCurrent,
        confirmation: None,
    };

    let options = app
        .build_plan_implementation_options(
            plan,
            &managed,
            &mut composer,
            "Implement the plan",
            "Implement the plan",
        )?
        .expect("plan implementation options");

    assert_eq!(
        options.harness_options.approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(
        options.harness_options.codex_sandbox,
        Some(CodexSandboxMode::DangerFullAccess)
    );
    assert_eq!(
        options.harness_options.codex_service_tier,
        Some(CodexServiceTier::Fast)
    );
    Ok(())
}

#[test]
fn close_pane_prompts_once_for_live_interactive() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.switch_tab_previous();

    app.close_active_pane();

    let (message, action) = app.confirmation.as_ref().unwrap();
    assert!(message.contains("1 live Codex"));
    assert!(matches!(action, ConfirmAction::ClosePane { .. }));
    let text = render_to_text(&mut app, 140, 44);
    assert!(
        text.contains("Close pane and discard/kill 1 live Codex session(s)?"),
        "{text}"
    );
    app.handle_key(ctrl_key('d'), &app_tx, &log_tx).unwrap();
    render_to_text(&mut app, 140, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.tabs.is_empty());
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(active_tab_kind(&app).is_none());
}

#[test]
fn interactive_chat_border_shows_right_aligned_usage_and_updates_in_memory() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.set_side_panel_visible(false);
    let mut tab = codex_session_stub("Codex");
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    let harness = tab.harness;
    let session_id = tab.session_id;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);
    app.focus_pane = FocusPane::Main;
    let mut record = InteractiveSessionRecord::new(
        harness,
        "Codex".into(),
        root.clone(),
        None,
        Vec::new(),
        Vec::new(),
        tab_id,
    );
    record.id = session_id;
    push_reported_usage_turn(
        &mut record,
        InteractiveSessionTurnStatus::Completed,
        0.20,
        10,
        4,
        0,
    );
    app.interactive_sessions.push(record);

    let expected_title = app.tab_title(&app.tabs[app.active_tab]);
    assert!(expected_title.ends_with(" Codex"), "{expected_title}");
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 120, 24);
        let (border, strip, content) = chat_border_and_tab_strip(&app, &buffer, tab_id);
        assert!(strip.contains(&format!(" {expected_title} x ")), "{strip}");
        assert!(!border.contains("Codex"), "{border}");
        assert_chat_border_usage(&buffer, content, &border, "$0.20 · 10 in · 4 out");
    }

    let updated = app
        .update_interactive_session(session_id, |record| {
            push_reported_usage_turn(
                record,
                InteractiveSessionTurnStatus::Running,
                0.30,
                20,
                2,
                0,
            );
        })
        .expect("usage update");
    updated.persistence.unwrap();

    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 120, 24);
            let (border, strip, content) = chat_border_and_tab_strip(&app, &buffer, tab_id);
            assert!(strip.contains(&format!(" {expected_title} x ")), "{strip}");
            assert!(!border.contains("Codex"), "{border}");
            assert_chat_border_usage(&buffer, content, &border, "$0.50 · 30 in · 6 out");
        }
    }
}

#[test]
fn codex_stop_control_cancels_turn_clears_queue_and_keeps_tab_open() {
    for click_row_offset in 0..3 {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        clear_startup_tab(&mut app);
        let mut session = codex_session_stub("Codex session");
        let token = session.cancellation_token.clone();
        session
            .queued_turns
            .push_back(codex_launch_options("queued"));
        session.transcript.push("assistant output".to_owned());
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
        app.focus_pane = FocusPane::Composer;
        render_to_text(&mut app, 100, 24);
        let hit = app.layout.codex_composer_control_hits[0];

        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y.saturating_add(click_row_offset),
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        assert!(token.is_cancelled());
        assert!(app.tabs.iter().any(|tab| tab.id == tab_id));
        let session = codex_session_tab_ref(&app, tab_id);
        assert!(session.queued_turns.is_empty());
        assert!(
            session
                .transcript
                .iter()
                .any(|line| line == "assistant output")
        );
        assert!(
            !session
                .transcript
                .iter()
                .any(|line| line.contains("killed"))
        );
    }
}

#[test]
fn codex_terminal_metadata_save_failure_blocks_queued_turn_and_preserves_recovery() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (session_id, turn_index, turn_generation) =
        attach_codex_session_record_for_tab(&mut app, tab_id, "gpt-5.3-codex");
    let queued_turn_index = app
        .add_interactive_session_pending_turn(
            session_id,
            Some("gpt-5.3-codex".to_owned()),
            None,
            None,
            None,
            false,
        )
        .expect("persisted queued turn");
    let mut queued_options = codex_launch_options("queued prompt");
    queued_options.harness_options.model = Some("gpt-5.3-codex".to_owned());
    let tab = app
        .codex_session_tab_mut_by_id(tab_id)
        .expect("Codex session tab");
    tab.queued_turns
        .push_back_with_turn_index(queued_options, Some(queued_turn_index));

    let completed_at = OffsetDateTime::now_utc();
    let usage = StepUsageMetrics {
        tokens_read: 1_500,
        tokens_written: 300,
        ..StepUsageMetrics::default()
    };
    save_interactive_session_terminal_result(
        &root,
        InteractiveHarness::Codex,
        &InteractiveSessionTerminalResult::successful(
            session_id,
            turn_index,
            turn_generation,
            Some("gpt-5.3-codex".to_owned()),
            completed_at,
            usage,
            Vec::new(),
        ),
    )
    .unwrap();
    let metadata_path = interactive_session_metadata_path(&root, session_id);
    let expected_path = metadata_path.as_std_path().to_path_buf();
    let fault = set_before_persist_fault_hook(move |path| {
        if path == expected_path {
            anyhow::bail!("injected terminal metadata failure");
        }
        Ok(())
    });

    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(InteractiveSessionTerminalResult::successful(
                codex_session_tab_ref(&app, tab_id).session_id,
                turn_index,
                codex_session_tab_ref(&app, tab_id).turn_generation,
                Some("gpt-5.3-codex".to_owned()),
                completed_at,
                usage,
                Vec::new(),
            )),
        },
        Some(&app_tx),
    );

    let tab = codex_session_tab_ref(&app, tab_id);
    assert!(matches!(
        &tab.status,
        CodexSessionStatus::Failed(error)
            if error.contains("injected terminal metadata failure")
    ));
    assert!(tab.queued_turns.is_empty());
    assert_eq!(tab.active_turn_generation, None);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|error| error.contains("injected terminal metadata failure"))
    );
    let in_memory = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert_eq!(in_memory.status, InteractiveSessionStatus::Running);
    assert_eq!(
        in_memory
            .turns
            .iter()
            .find(|turn| turn.index == turn_index)
            .unwrap()
            .status,
        InteractiveSessionTurnStatus::Running
    );
    assert_eq!(
        in_memory
            .turns
            .iter()
            .find(|turn| turn.index == queued_turn_index)
            .unwrap()
            .status,
        InteractiveSessionTurnStatus::Pending
    );
    let persisted: InteractiveSessionRecord = read_json(&metadata_path).unwrap();
    assert_eq!(persisted.status, InteractiveSessionStatus::Running);
    assert_eq!(persisted.turns.len(), 2);
    assert_eq!(
        persisted
            .turns
            .iter()
            .find(|turn| turn.index == turn_index)
            .unwrap()
            .status,
        InteractiveSessionTurnStatus::Running
    );
    assert_eq!(
        persisted
            .turns
            .iter()
            .find(|turn| turn.index == queued_turn_index)
            .unwrap()
            .status,
        InteractiveSessionTurnStatus::Pending
    );
    let checkpoint: InteractiveSessionTerminalResult =
        read_json(interactive_session_terminal_result_path(&root, session_id)).unwrap();
    assert_eq!(checkpoint.usage, usage);

    drop(fault);
    assert_eq!(
        recover_running_interactive_sessions_on_startup(&root).unwrap(),
        1
    );
    let recovered: InteractiveSessionRecord = read_json(metadata_path).unwrap();
    assert_eq!(recovered.status, InteractiveSessionStatus::Completed);
    assert_eq!(recovered.completed_at, Some(completed_at));
    assert_eq!(recovered.turns.len(), 1);
    assert_eq!(recovered.turns[0].usage, usage);
}

#[tokio::test]
async fn acp_compact_requires_advertisement_and_skips_plan_wrapping() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut first = codex_launch_options("first");
    first.preset = InteractivePreset::Plan;
    fs::write(root.join("plan-mode"), "").unwrap();
    app.open_native_chat(InteractiveHarness::Antigravity, first, &tx, None);
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    app.composer.interactive_preset = InteractivePreset::Plan;
    app.composer.set_prompt("/compact".into());
    app.submit_slash_command(&tx, &logs).unwrap();
    assert!(app.error_message.is_some());
    assert_eq!(app.composer.prompt, "/compact");
    app.focused_acp_session_mut()
        .unwrap()
        .acp_settings
        .as_mut()
        .unwrap()
        .commands = json!([{"name":"compact"}]);
    fs::write(root.join("advertise-compact"), "").unwrap();
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/com".into());
    app.refresh_slash_completion(false);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    let prompts = log
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["method"] == "session/prompt")
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "/compact");

    let session_id = app.focused_chat().unwrap().session_id;
    let path = interactive_session_metadata_path(&root, session_id).with_file_name("acp.json");
    let mut saved: crate::acp::Session = crate::artifacts::read_json(&path).unwrap();
    saved.last_session_usd = Some(1.25);
    write_json(&path, &saved).unwrap();
    fs::remove_file(root.join("advertise-compact")).unwrap();
    app.composer.set_prompt("/compact".into());
    app.submit_slash_command(&tx, &logs).unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(
        app.error_message
            .as_deref()
            .unwrap()
            .contains("does not advertise")
    );
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert_eq!(log.matches("session/prompt").count(), 2);
    let mut saved: crate::acp::Session = crate::artifacts::read_json(&path).unwrap();
    assert_eq!(saved.last_session_usd, Some(1.25));
    saved.session_id = "expired".into();
    write_json(&path, &saved).unwrap();
    app.error_message = None;
    app.focus_pane = FocusPane::Composer;
    let edits = &mut app.focused_acp_session_mut().unwrap().acp_edits;
    edits.model = Some("selected".into());
    edits.effort = Some("high".into());
    app.composer.set_prompt("retain on resume failure".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert_eq!(app.composer.prompt, "retain on resume failure");
    let edits = &app.focused_acp_session().unwrap().acp_edits;
    assert_eq!(edits.model.as_deref(), Some("selected"));
    assert_eq!(edits.effort.as_deref(), Some("high"));
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|e| e.contains("/fresh")),
        "{:?}",
        app.error_message
    );
    let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert_eq!(log.matches("session/prompt").count(), 2);

    drop(app);
    write_forgra_config(
        &root,
        r#"{"harness_profiles":{"chat":{"harness":"agy","model":"Gemini 3.5 Flash","effort":"Medium"}},"roles":{"implement":"chat"}}"#,
    );
    let mut app = test_app(root.clone());
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    app.interactive_sessions[0].composer_settings =
        Some((InteractivePreset::Default, HarnessOptions::default()));
    app.open_interactive_session_card(session_id);
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("try new defaults".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let launch = &app
        .focused_chat()
        .unwrap()
        .active_options
        .as_ref()
        .unwrap()
        .harness_options;
    assert_eq!(launch.model.as_deref(), Some("Gemini Helium"));
    assert_eq!(launch.effort.as_deref(), Some("High"));
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
}

#[tokio::test]
async fn acp_compact_failure_stops_follow_up() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for status in ["failed", "cancelled"] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        let mut first = codex_launch_options("first");
        first.preset = InteractivePreset::Plan;
        fs::write(root.join("plan-mode"), "").unwrap();
        app.open_native_chat(InteractiveHarness::Antigravity, first, &tx, None);
        while app.focused_chat().unwrap().status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        app.composer.interactive_preset = InteractivePreset::Plan;
        app.focused_acp_session_mut()
            .unwrap()
            .acp_settings
            .as_mut()
            .unwrap()
            .commands = json!([{"name":"compact"}]);
        fs::write(root.join("advertise-compact"), "").unwrap();
        fs::write(root.join("compact-status"), status).unwrap();
        app.focus_pane = FocusPane::Composer;
        for prompt in ["/compact", "must stay unsent"] {
            app.composer.set_prompt(prompt.into());
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
        while app.focused_chat().unwrap().status.is_running() {
            let msg = receive_tui_message(&mut rx).await;
            app.handle_tui_message_with_sender(msg, &tx);
        }
        assert!(
            app.error_message
                .as_deref()
                .is_some_and(|e| e.contains(status)),
            "{:?}",
            app.error_message
        );
        let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        assert_eq!(requests.matches("session/prompt").count(), 2);
    }
}

#[tokio::test]
async fn muse_nested_chat_rejects_new_parent_on_resume_and_fork() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let cwd = root.join("nested");
    fs::create_dir(&cwd)?;
    init_git_repo(&cwd);
    fs::write(cwd.join("proposal-test"), "")?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.target_input = cwd.to_string();
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Plan, 0);
    for attempt in 0..2 {
        app.composer.set_prompt("probe-plan-question".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        if attempt == 0 {
            assert!(app.error_message.is_none(), "{:?}", app.error_message);
            let id = app.focused_chat().unwrap().session_id;
            let path = interactive_session_metadata_path(&root, id).with_file_name("muse.json");
            let session = crate::muse::Recovery::thread(&path)?;
            let dest = path.with_file_name("fork.json");
            fs::rename(cwd.join(".git"), cwd.join("saved.git"))?;
            let err = crate::muse::fork(&path, &dest, &cwd, &session)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("owner"), "{err}");
            assert!(!dest.exists());
        }
    }
    assert!(app.error_message.unwrap().contains("owner changed"));
    assert_eq!(app.composer.prompt, "probe-plan-question");
    let requests = fs::read_to_string(cwd.join("requests.jsonl"))?;
    assert!(!requests.contains("session/resume"));
    assert_eq!(requests.matches("turn/start").count(), 1);
    Ok(())
}

#[tokio::test]
async fn muse_legacy_subdirectory_chat_resumes_and_forks() -> anyhow::Result<()> {
    let (_temp, root) = temp_git_root();
    let cwd = root.join("subdir");
    fs::create_dir(&cwd)?;
    fs::write(cwd.join("proposal-test"), "")?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.target_input = cwd.to_string();
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Plan, 0);
    for _ in 0..2 {
        app.composer.set_prompt("probe-plan-question".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        // Before owner-based inheritance the catalog target was the chat directory.
        let id = app.focused_chat().unwrap().session_id;
        let path = interactive_session_metadata_path(&root, id).with_file_name("muse.json");
        let mut state: serde_json::Value = crate::artifacts::read_json(&path)?;
        state["version"] = json!(1);
        state["target"] = json!(cwd);
        crate::artifacts::write_json(&path, &state)?;
    }
    let requests = fs::read_to_string(cwd.join("requests.jsonl"))?;
    assert_eq!(requests.matches("session/resume").count(), 1);
    assert_eq!(requests.matches("turn/start").count(), 2);
    app.fork_chat(&tx)?;
    app.drain_opencode_fork().await?;
    Ok(())
}

#[tokio::test]
async fn muse_reopens_completed_chat_and_fork_after_restart() {
    let (_temp, root) = temp_git_root();
    let cwd = root.join("subdir");
    fs::create_dir(&cwd).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.target_input = cwd.to_string();
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Plan, 0);
    app.composer.set_prompt("Original reply probe-plan".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    let parent = app.focused_chat().unwrap().session_id;
    while app.current_reply().is_none() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert_eq!(
        &*app.current_reply().unwrap().1.text,
        "Implement this proposal."
    );
    app.fork_chat(&tx).unwrap();
    app.drain_opencode_fork().await.unwrap();
    drop(app);

    let mut app = test_app(root.clone());
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    let fork = app
        .interactive_sessions
        .iter()
        .find(|r| r.linked_session == Some(parent))
        .unwrap();
    assert!(fork.turns.is_empty());
    app.runtime_tx = Some(tx.clone());
    for (id, thread) in [(parent, "chat"), (fork.id, "child")] {
        app.open_interactive_session_card(id);
        let chat = app.focused_chat().unwrap();
        assert_eq!(chat.session_id, id);
        assert_eq!(chat.cwd, cwd);
        assert_eq!(chat.thread_id.as_deref(), Some(thread));
        assert!(!chat.transcript_only);
        loop {
            let message = receive_tui_message(&mut rx).await;
            let loaded = matches!(message, TuiMessage::ChatHistory(..));
            app.handle_tui_message_with_sender(message, &tx);
            if loaded {
                break;
            }
        }
        assert_eq!(
            app.current_reply().map(|(_, r)| r.text.as_ref()),
            (id == parent).then_some("Implement this proposal.")
        );
        assert!(!app.plan_ready());
    }
    // A new nested repository changes the configuration owner, even at the same cwd.
    init_git_repo(&cwd);
    app.fork_chat(&tx).unwrap();
    let error = app.drain_opencode_fork().await.unwrap_err();
    assert!(error.to_string().contains("Invalid Muse fork owner"));

    let path = interactive_session_metadata_path(&root, parent).with_file_name("muse.json");
    crate::muse::Recovery::retry(&path).unwrap();
    let record = app
        .interactive_sessions
        .iter()
        .find(|r| r.id == parent)
        .unwrap();
    assert!(!app.can_reopen_chat(record));
}

#[tokio::test]
async fn codex_reopen_compact_and_queue() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.open_native_chat(
        InteractiveHarness::Codex,
        codex_launch_options("first"),
        &tx,
        None,
    );
    let session = app.focused_chat().unwrap().session_id;
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("/compact".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(app.interactive_sessions[0].turns.len(), 2);
    assert_eq!(
        app.interactive_sessions[0].turns[1]
            .usage
            .context_window_compactions,
        1
    );
    let live = app.focused_chat().unwrap();
    assert!(live.codex_process_owner.is_some());
    let id = app.active_pane_tab_id().unwrap();
    app.codex_session_tab_mut_by_id(id).unwrap().thread_id = Some("expired".into());
    app.composer.set_prompt("live editable".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert_eq!(app.composer.prompt, "live editable");
    assert!(app.error_message.as_deref().unwrap().contains("/fresh"));
    app.composer.interactive_preset = InteractivePreset::Review;
    app.composer.active_target_config_mut().model = Some("changed".into());
    app.persist_composer_config();
    drop(app);
    let log = root.join("requests.jsonl");
    let before = fs::read(&log).unwrap();
    let mut app = test_app(root.clone());
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    app.open_interactive_session_card(session);
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    assert_eq!(
        app.composer.active_target_config().model.as_deref(),
        Some("changed")
    );
    app.composer.interactive_preset = InteractivePreset::Default;
    app.composer.active_target_config_mut().model = None;
    assert_eq!(fs::read(&log).unwrap(), before);
    assert_eq!(
        app.focused_chat().unwrap().thread_id.as_deref(),
        Some("saved")
    );
    let _shared = crate::codex_process_pool::CodexProcessPool::global()
        .borrow(&root)
        .await
        .unwrap();
    fs::write(root.join("report-cwd"), "").unwrap();
    fs::write(root.join("unconfirmed"), "").unwrap();
    app.focus_pane = FocusPane::Composer;
    for prompt in ["/compact", "follow up"] {
        app.composer.set_prompt(prompt.into());
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(app.composer.prompt.is_empty());
    }
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert!(
        app.focused_chat()
            .unwrap()
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("Compaction unconfirmed"))
    );
    assert!(app.focused_chat().unwrap().codex_process_owner.is_some());
    let idle = app.active_pane_tab_id().unwrap();
    let settings = app.composer.config();
    app.composer.set_prompt("/clear".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(app.focused_chat().unwrap().is_draft);
    assert_eq!(app.composer.config(), settings);
    assert!(app.tab_by_id(idle).is_none());
    assert!(app.interactive_sessions[0].live_tab_id.is_none());
    app.open_interactive_session_card(session);
    assert_eq!(app.focused_chat().unwrap().session_id, session);
    assert_eq!(
        app.focused_chat().unwrap().thread_id.as_deref(),
        Some("saved")
    );
    drop(app);
    let mut app = test_app(root.clone());
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    app.open_interactive_session_card(session);
    app.focus_pane = FocusPane::Composer;
    assert!(
        app.focused_chat()
            .unwrap()
            .semantic_transcript
            .iter()
            .any(|event| {
                matches!(event, crate::artifacts::TranscriptEvent::Agent { .. })
                    && event.body().contains("Compaction unconfirmed")
            })
    );
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 140, 42);
            assert!(text.contains("Compaction unconfirmed"), "{text}");
        }
    }
    let requests = fs::read_to_string(&log).unwrap();
    assert_eq!(requests.matches(r#""method":"initialize""#).count(), 2);
    assert_eq!(requests.matches("thread/compact/start").count(), 2);
    assert_eq!(requests.matches("turn/start").count(), 2);
    assert_eq!(requests.matches("thread/start").count(), 1);
    app.codex_session_tab_mut_by_id(app.active_pane_tab_id().unwrap())
        .unwrap()
        .thread_id = Some("expired".into());
    app.composer.set_prompt("keep editable".into());
    let id = app.active_pane_tab_id().unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    let cancelled = app.focused_chat().unwrap().turn_generation;
    app.stop_codex_session_turn(id);
    app.handle_key(enter, &tx, &logs).unwrap();
    assert!(app.focused_chat().unwrap().turn_generation > cancelled);
    app.handle_codex_session_event_with_sender(
        id,
        cancelled,
        CodexSessionEvent::Stopped,
        Some(&tx),
    );
    assert!(app.focused_chat().unwrap().status.is_running());
    while app.focused_chat().unwrap().status.is_running() {
        let msg = receive_tui_message(&mut rx).await;
        app.handle_tui_message_with_sender(msg, &tx);
    }
    assert_eq!(app.composer.prompt, "keep editable");
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|msg| msg.contains("/fresh"))
    );
    let log = fs::read_to_string(&log).unwrap();
    assert_eq!(log.matches("turn/start").count(), 2);
    assert_eq!(log.matches("thread/start").count(), 1);
    let transcript = app.interactive_sessions[0].transcript_path.clone().unwrap();
    fs::write(&transcript, "<!-- forgra:transcript-v2 {} -->").unwrap();
    drop(app);
    let mut app = test_app(root.clone());
    validate_restored_chat(&mut app).await;
    assert!(app.focused_chat().is_none());
    app.interactive_sessions = load_interactive_sessions(&root).unwrap();
    app.open_interactive_session_card(session);
    assert!(app.focused_chat().is_none());
    assert!(
        app.error_message
            .unwrap()
            .contains("unsupported transcript")
    );
}

#[test]
fn codex_queued_turns_start_fifo_after_success_and_clear_on_failure_or_stop() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.proposal = Some(super::super::shell::PlanProposal::new(
        session.turn_generation,
        "old".into(),
    ));
    session
        .queued_turns
        .push_back(codex_launch_options("first"));
    session
        .queued_turns
        .push_back(codex_launch_options("second"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        session.active_tools = 4;
        prepare_next_queued_codex_session_turn(tab_id, session).expect("queued turn")
    };
    assert_eq!(codex_session_tab_ref(&app, tab_id).active_tools, 0);
    assert_eq!(turn.options.prompt, "first");
    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.proposal.is_none());
    assert_eq!(session.queued_turns.len(), 1);
    assert_eq!(session.queued_turns[0].prompt, "second");
    assert!(session.status.is_running());

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::Failed {
            error: "turn failed".to_owned(),
        },
    );
    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.queued_turns.is_empty());
    assert!(matches!(session.status, CodexSessionStatus::Failed(_)));

    let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
        panic!("expected Codex session tab");
    };
    session.status = CodexSessionStatus::Running;
    session.cancellation_token = CancellationToken::new();
    session
        .queued_turns
        .push_back(codex_launch_options("discarded"));
    app.stop_codex_session_turn(tab_id);
    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.queued_turns.is_empty());
}

#[test]
fn live_interactive_close_and_quit_prompt_before_kill() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let first = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillCodexSession { tab_id }) if *tab_id == first
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!app.tabs.iter().any(|tab| tab.id == first));
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::CodexSession(_)))
    );

    app.open_core_tab(MainView::Settings);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.switch_tab_previous();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitWithLiveInteractive)
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(should_quit);
}

#[test]
fn interactive_key_encoding() {
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(vec![3])
    );
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        Some(b"\x1b[D".to_vec())
    );
}

#[test]
#[ignore = "requires an authenticated agy acp; creates a chat in a disposable workspace"]
fn live_antigravity_native_chat_lifecycle() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    let options = |prompt: &str| InteractiveLaunchOptions {
        opencode_approval: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: prompt.to_owned(),
        preset: InteractivePreset::Default,
        skill: None,
        image_attachments: vec![],
        harness_options: HarnessOptions::default(),
    };
    let tab_id = app.next_tab_id;
    app.open_codex_session_tab(options("First run exactly Get-ChildItem in the workspace. Create chat-smoke.txt with the text OK using your file editor. Then ask me a yes/no question with ask_question. After my answer finish the turn."), &tx);
    let session_id = codex_session_tab_ref(&app, tab_id).session_id;
    let start = Instant::now();
    let mut form_seen = false;
    let mut steered = false;
    loop {
        assert!(
            start.elapsed() < Duration::from_secs(160),
            "live ACP turn timed out"
        );
        while let Ok(message) = rx.try_recv() {
            app.handle_tui_message_with_sender(message, &tx);
        }
        let tab = codex_session_tab_ref(&app, tab_id);
        if let Some(request) = tab.pending_question.clone() {
            let index = if request.kind == HarnessQuestionKind::AcpPermission {
                let body = request
                    .question
                    .strip_prefix("Antigravity requests permission\n")
                    .unwrap()
                    .split_once("\nRequest ")
                    .unwrap()
                    .0;
                let tool: serde_json::Value = serde_json::from_str(body).unwrap();
                let raw = &tool["rawInput"];
                let scoped_edit = tool["kind"] == "edit"
                    && ["TargetFile", "Path", "path"]
                        .iter()
                        .filter_map(|k| raw[k].as_str())
                        .any(|p| root.join(p) == root.join("chat-smoke.txt"));
                let scoped_command = tool["kind"] == "execute"
                    && raw["CommandLine"]
                        .as_str()
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("Get-ChildItem"));
                assert!(
                    scoped_command || scoped_edit,
                    "unexpected action {}",
                    request.question
                );
                request
                    .options
                    .iter()
                    .position(|o| o.description == "allow")
                    .expect("one-time approval")
            } else {
                form_seen = true;
                request
                    .options
                    .iter()
                    .position(|o| o.label == "Skip")
                    .unwrap_or(0)
            };
            if !steered {
                app.composer
                    .set_prompt("Finish with the text smoke complete.".into());
                assert!(
                    app.try_steering(options("Finish with the text smoke complete."))
                        .unwrap()
                );
                app.composer.clear_prompt();
                assert!(app.submit_focused_codex_session_turn(
                    options("Reply with the single word ACK."),
                    &tx
                ));
                steered = true;
            }
            let answer = HarnessLiveAnswer {
                selected_index: index,
                selected_indices: Vec::new(),
                notes: None,
                answer: json!({"acpRequest":crate::acp::question_request_token(&request.question).unwrap()}),
            };
            let generation = codex_session_tab_ref(&app, tab_id)
                .active_turn_generation
                .unwrap();
            if let Err(error) = app.answer_codex_session_user_question(
                tab_id,
                generation,
                answer,
                "Smoke test answer",
            ) {
                let until = Instant::now() + Duration::from_secs(5);
                while Instant::now() < until {
                    while let Ok(message) = rx.try_recv() {
                        app.handle_tui_message_with_sender(message, &tx);
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
                panic!(
                    "Answering {:?}: {error}, turn status {:?}",
                    request.kind,
                    codex_session_tab_ref(&app, tab_id).status
                );
            }
        } else if !tab.status.is_running() {
            assert_eq!(tab.status, CodexSessionStatus::Idle);
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(form_seen && steered);
    assert_eq!(
        fs::read_to_string(root.join("chat-smoke.txt"))
            .unwrap()
            .trim(),
        "OK"
    );
    let prior = codex_session_tab_ref(&app, tab_id).thread_id.clone();
    app.close_tab_by_id(tab_id);
    app.open_interactive_session_card(session_id);
    let reopened = app.active_pane_tab_id().unwrap();
    assert_eq!(codex_session_tab_ref(&app, reopened).thread_id, prior);
    assert!(app.submit_focused_codex_session_turn(
        options("Ask me a question using ask_question before continuing."),
        &tx
    ));
    let start = Instant::now();
    while codex_session_tab_ref(&app, reopened)
        .pending_question
        .is_none()
    {
        assert!(start.elapsed() < Duration::from_secs(90));
        while let Ok(message) = rx.try_recv() {
            app.handle_tui_message_with_sender(message, &tx);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(app.confirm_acp_stop(reopened));
    let (_, action) = app.confirmation.take().unwrap();
    app.execute_confirmed(action, &tx, &mpsc::unbounded_channel().0)
        .unwrap();
    while codex_session_tab_ref(&app, reopened).status.is_running() {
        assert!(start.elapsed() < Duration::from_secs(90));
        while let Ok(message) = rx.try_recv() {
            app.handle_tui_message_with_sender(message, &tx);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(
        interactive_session_status(&app, session_id),
        InteractiveSessionStatus::Killed
    );
}

#[test]
fn agent_progress_stays_visible_in_chat_without_dialog_or_palette() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Chat",
    ))));
    let send = |app: &mut TuiApp, generation, update| {
        app.handle_codex_session_event_with_sender(
            id,
            generation,
            CodexSessionEvent::Progress(update),
            None,
        );
    };
    send(
        &mut app,
        1,
        Update::Context(Some(Context {
            used: 169240,
            capacity: Some(272000),
        })),
    );
    send(
        &mut app,
        1,
        Update::Checklist(
            (0..40)
                .map(|i| Entry {
                    status: match i {
                        0 => Status::Completed,
                        1 | 2 => Status::Active,
                        _ => Status::Pending,
                    },
                    text: format!("Item {i}"),
                })
                .collect(),
        ),
    );
    send(&mut app, 0, Update::Reset);
    let buffer = render_to_buffer(&mut app, 130, 36);
    let text = buffer_to_text(&buffer);
    assert!(
        text.contains("Checklist 1/40 · Item 1 +1") && text.matches("Ctx 62%").count() == 1,
        "{text}"
    );
    assert!(app.layout.progress_hits.is_empty());
    for query in ["", "agent", "progress", "agent progress"] {
        assert!(
            !app.palette_entries(query)
                .iter()
                .any(|entry| entry.label == "Agent Progress"),
            "query {query:?}"
        );
    }
    let (progress_x, progress_y) =
        text_position(&buffer, "Checklist 1/40").expect("rendered top progress line");
    app.focus_pane = FocusPane::Composer;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        progress_x,
        progress_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.progress_dialog.is_none());
    let area = app.layout.composer.unwrap();
    let (working_x, status_y) = text_position_in_row(&buffer, " Working", area.y)
        .unwrap_or_else(|| panic!("missing status in {text}"));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        working_x - 1,
        status_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert!(app.progress_dialog.is_none());
    let (context_x, context_y) = text_position_in_row(&buffer, "Ctx 62%", area.y)
        .unwrap_or_else(|| panic!("missing context in {text}"));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        context_x,
        context_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.progress_dialog.is_none());
    let tall = render_to_text(&mut app, 200, 60);
    assert!(!tall.contains("Agent Progress"), "{tall}");
    assert!(!tall.contains("169,240 / 272,000 tokens (62%)"), "{tall}");
    let (tx, _) = mpsc::unbounded_channel();
    let (log, _) = mpsc::unbounded_channel();
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(!render_to_text(&mut app, 66, 20).contains("Agent Progress"));
    send(&mut app, 1, Update::Checklist(Vec::new()));
    assert!(!render_to_text(&mut app, 90, 24).contains("Item 39"));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(app.progress_dialog.is_none());
    assert!(
        codex_session_tab_ref(&app, id)
            .semantic_transcript
            .is_empty()
    );
}

#[test]
fn compacting_chat_shows_only_centered_status_and_reclaims_top_row() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut tab = codex_session_stub("Chat");
    tab.semantic_transcript
        .push(TranscriptEvent::agent(chat_fold_agent_lines(
            "probe line",
            24,
        )));
    tab.semantic_transcript_version = 1;
    let mut options = codex_launch_options("");
    options.compact = true;
    tab.active_options = Some(options);
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(id);
    let send = |app: &mut TuiApp, update| {
        app.handle_codex_session_event_with_sender(
            id,
            1,
            CodexSessionEvent::Progress(update),
            None,
        );
    };

    // Dedicated compaction alone reserves no top row in a chat. The
    // context reading lives in the composer header, not on that row.
    let area = ratatui::layout::Rect::new(0, 0, 80, 20);
    assert_eq!(app.progress_content_area(area, id), area);
    send(
        &mut app,
        Update::Context(Some(Context {
            used: 169_240,
            capacity: Some(272_000),
        })),
    );
    assert_eq!(app.progress_content_area(area, id), area);

    // The centered status keeps its narrow-width behavior: at widths
    // where only the animated icon fits, the label is dropped rather
    // than restored above the transcript.
    let palette = ThemePalette::default();
    let session = codex_session_tab_ref(&app, id);
    for frame in 0..4 {
        let icon = super::super::tui_running_status_icon(IconMode::Unicode, frame);
        assert_eq!(
            session
                .live_status(IconMode::Unicode, frame, palette, 2)
                .unwrap()
                .to_string(),
            icon
        );
        assert_eq!(
            session
                .live_status(IconMode::Unicode, frame, palette, 1)
                .unwrap()
                .to_string(),
            icon
        );
        assert!(
            session
                .live_status(IconMode::Unicode, frame, palette, 0)
                .is_none()
        );
    }
    assert_eq!(
        session
            .live_status(IconMode::Unicode, 0, palette, 80)
            .unwrap()
            .to_string(),
        format!(
            "{} Compacting",
            super::super::tui_running_status_icon(IconMode::Unicode, 0)
        )
    );

    // Cold and warm repaints at wide and narrow widths, with no I/O.
    super::super::projections::reset_projection_load_counts();
    let mut wide_body = None;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _pass in 0..2 {
            let buffer = render_to_buffer(&mut app, 130, 36);
            let text = buffer_to_text(&buffer);
            assert!(!text.contains("Compacting\u{2026}"), "{text}");
            assert_eq!(text.matches("Compacting").count(), 1, "{text}");
            assert_eq!(text.matches("Ctx 62%").count(), 1, "{text}");
            assert!(text.contains("probe line"), "{text}");
            assert!(app.layout.progress_hits.is_empty());
            let body = chat_fold_body_area(&app, id);
            if wide_body.is_none() {
                wide_body = Some(body);
            }
            assert_eq!(Some(body), wide_body);
            let composer = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, composer.y, composer.x, composer.width);
            assert!(header.contains("Ctx 62%"), "{header}");
            let (label_x, status_y) = text_position_in_row(&buffer, " Compacting", composer.y)
                .unwrap_or_else(|| panic!("missing Compacting status in {header}"));
            assert_eq!(status_y, composer.y);
            let status_x = label_x - 1;
            let status_width = 1 + super::super::display_width(" Compacting") as u16;
            let icon = buffer[(status_x, status_y)].symbol();
            assert!(
                (0..4).any(
                    |frame| super::super::tui_running_status_icon(IconMode::Unicode, frame) == icon
                ),
                "animated icon {icon:?} in {header}"
            );
            assert_eq!(buffer[(status_x, status_y)].fg, app.palette.accent);
            assert!(
                buffer[(status_x, status_y)]
                    .modifier
                    .contains(Modifier::BOLD)
            );
            let (ctx_x, ctx_y) = text_position_in_row(&buffer, "Ctx 62%", composer.y)
                .unwrap_or_else(|| panic!("missing context in {header}"));
            assert_eq!(ctx_y, composer.y);
            assert!(status_x + status_width < ctx_x, "{header}");
        }
        for width in [64, 40, 32] {
            let buffer = render_to_buffer(&mut app, width, 28);
            let text = buffer_to_text(&buffer);
            assert!(
                !text.contains("Compacting\u{2026}"),
                "width {width}: {text}"
            );
            assert!(
                text.matches("Compacting").count() <= 1,
                "width {width}: {text}"
            );
            if let Some((_, y)) = text_position(&buffer, "Compacting") {
                assert_eq!(y, app.layout.composer.unwrap().y, "width {width}: {text}");
            }
            assert!(app.layout.progress_hits.is_empty());
        }
    }
    assert_eq!(super::super::projections::projection_load_count(), 0);
    assert_eq!(super::super::projections::dashboard_audit_load_count(), 0);
    let wide_body = wide_body.expect("wide transcript body");

    // Ordinary progress still reserves its row while compaction runs,
    // shifting the transcript down by exactly that row.
    send(
        &mut app,
        Update::Checklist(vec![
            Entry {
                status: Status::Completed,
                text: "First done".into(),
            },
            Entry {
                status: Status::Active,
                text: "Second active".into(),
            },
        ]),
    );
    assert_eq!(
        app.progress_content_area(area, id),
        ratatui::layout::Rect::new(0, 1, 80, 19)
    );
    let buffer = render_to_buffer(&mut app, 130, 36);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Checklist 1/2 · Second active"), "{text}");
    assert!(!text.contains("Compacting\u{2026}"), "{text}");
    assert_eq!(text.matches("Compacting").count(), 1, "{text}");
    let body = chat_fold_body_area(&app, id);
    assert_eq!(body.y, wide_body.y + 1, "{text}");
    assert_eq!(body.height, wide_body.height - 1, "{text}");

    // A provider notice likewise keeps its row, crowding out the
    // removed label: only the centered status remains.
    send(
        &mut app,
        Update::ProviderNotice(Some("Provider notice probe".into())),
    );
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Provider notice probe"), "{text}");
    assert!(!text.contains("Compacting\u{2026}"), "{text}");
    assert_eq!(text.matches("Compacting").count(), 1, "{text}");
}

#[tokio::test]
async fn codex_async_plan_chat_uses_dialogs_and_continues_the_same_turn() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for cancel in [false, true] {
        let (_tmp, root) = temp_git_root();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
        app.composer.set_prompt("probe-async".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let tab_id = app.active_tab_id().unwrap();
        let mut seen = Vec::new();
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
            let tab = app.focused_chat().unwrap();
            let Some(request) = &tab.pending_question else {
                continue;
            };
            assert!(app.pending_user_question_dialog().is_some());
            assert_eq!(request.kind, HarnessQuestionKind::CodexAppServerUserInput);
            let generation = tab.active_turn_generation.unwrap();
            assert_eq!(generation, 1);
            seen.push(request.question.clone());
            let (selected_index, notes) = match request.question.as_str() {
                "Which scope?" => {
                    assert!(request.options[0].recommended);
                    assert_eq!(request.options[1].label, "Fix");
                    assert_eq!(request.options[2].label, "None of the above");
                    (1, None)
                }
                "Anything else?" => (0, Some("Include tests".to_owned())),
                "Ship now?" => (0, None),
                other => panic!("unexpected dialog {other}"),
            };
            assert!(seen.len() <= 3);
            if cancel {
                let mut correction = tab.active_options.clone().unwrap();
                correction.prompt = "Keep the existing API".into();
                app.composer.set_prompt(correction.prompt.clone());
                assert!(app.try_steering(correction).unwrap());
                app.stop_codex_session_turn(tab_id);
                continue;
            }
            app.answer_codex_session_user_question(
                tab_id,
                generation,
                HarnessLiveAnswer {
                    selected_index,
                    selected_indices: Vec::new(),
                    notes,
                    answer: json!({}),
                },
                "",
            )
            .unwrap();
        }
        let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        assert_eq!(requests.matches("turn/interrupt").count(), 1);
        let turns: Vec<serde_json::Value> = requests
            .lines()
            .filter(|line| line.contains("turn/start"))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if cancel {
            assert_eq!(seen, ["Which scope?"]);
            assert!(!requests.contains("turn/steer"));
            assert!(app.focused_chat().unwrap().pending_question.is_none());
            assert_eq!(turns.len(), 1);
            assert!(!app.plan_ready());
            continue;
        }
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        assert_eq!(seen, ["Which scope?", "Anything else?", "Ship now?"]);
        assert!(app.plan_ready());
        assert_eq!(turns.len(), 3);
        for turn in &turns[1..] {
            let params = &turn["params"];
            for key in [
                "threadId",
                "sandboxPolicy",
                "approvalPolicy",
                "serviceTier",
                "effort",
                "collaborationMode",
            ] {
                assert_eq!(params[key], turns[0]["params"][key]);
            }
            assert!(!params["input"].to_string().contains("probe-async"));
        }
        assert!(
            turns[1]["params"]["input"]
                .to_string()
                .contains("Include tests")
        );
        assert!(turns[1]["params"]["input"].to_string().contains("Fix"));
        assert!(turns[2]["params"]["input"].to_string().contains("Yes"));
        let transcript =
            fs::read_to_string(&app.focused_chat().unwrap().markdown_log_path).unwrap();
        let transcript = crate::artifacts::visible_transcript_text(&transcript);
        for text in [
            "Which scope?",
            "Fix",
            "Anything else?",
            "Include tests",
            "Ship now?",
            "Yes",
            "Ship it",
        ] {
            assert_eq!(transcript.matches(text).count(), 1, "{transcript}");
        }
    }
}

#[tokio::test]
async fn muse_consent_full_access_hello_waits_and_submits_once() {
    use crate::muse::fixture;
    for fingerprint in [fixture::RELEASE_155, fixture::FUTURE] {
        check_muse_chat(fingerprint).await;
    }
}

async fn check_muse_chat(fingerprint: &str) {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
    let script = muse_consent_fixture(&root);
    let init = crate::muse::fixture::initialize(fingerprint, "durable");
    fs::write(
        script.join("initialize"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":init}).to_string(),
    )
    .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("hello".into());
    for action in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('1')] {
        app.composer.chat_approval = Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let mut asked = false;
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
            if app.pending_user_question_dialog().is_some() {
                assert!(!asked);
                asked = true;
                let text = render_to_text(&mut app, 130, 36);
                assert!(
                    text.contains("chat-full-access")
                        && text.contains("unsandboxed-shell")
                        && text.contains("local user")
                        && text.contains("> 2. Cancel"),
                    "{text}"
                );
                assert!(!script.join("requests").exists());
                app.handle_key(KeyEvent::new(action, KeyModifiers::NONE), &tx, &logs)
                    .unwrap();
            }
        }
        assert!(asked, "{:?}", app.error_message);
        let grants = update(&root, Action::Inspect, None).unwrap();
        assert!(
            grants.enabled(Scope::Chat)
                && !grants.enabled(Scope::Workspace)
                && !grants.enabled(Scope::WorkflowFullAccess)
        );
        for scope in [Scope::ChatFullAccess, Scope::UnsandboxedShell] {
            assert_eq!(grants.enabled(scope), action == KeyCode::Char('1'));
        }
        if action != KeyCode::Char('1') {
            assert_eq!(app.composer.prompt, "hello");
            assert!(!script.join("requests").exists());
        }
    }
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    assert!(requests.contains("session/setApprovalMode") && requests.contains("allowAll"));
    let calls: Vec<_> = requests
        .lines()
        .filter(|l| l.contains("turn/start"))
        .collect();
    assert_eq!(calls.len(), 1, "{requests}");
    assert!(calls[0].contains("hello"));
    let log = fs::read_to_string(&app.focused_chat().unwrap().markdown_log_path).unwrap();
    assert!(!log.contains("Grant permission"));
    assert!(
        log.contains("reply") && !log.contains("fingerprint"),
        "{log}"
    );

    // A completed Full Access session must obtain ordinary chat consent before handoff.
    update(&root, Action::Revoke, Some(Scope::Chat)).unwrap();
    app.composer.chat_approval = Some(crate::harness_adapters::ApprovalPolicy::ProviderAuto);
    app.composer.set_prompt("continue here".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let mut prompted = false;
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        if app.pending_user_question_dialog().is_some() {
            assert!(!prompted);
            prompted = true;
            assert!(render_to_text(&mut app, 130, 36).contains("Writable chat"));
            assert_eq!(
                fs::read_to_string(script.join("requests")).unwrap(),
                requests
            );
            app.handle_key(
                KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
    }
    assert!(prompted, "{:?}", app.error_message);
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    let calls: Vec<_> = requests
        .lines()
        .filter(|l| l.contains("turn/start"))
        .collect();
    assert_eq!(calls.len(), 2, "{requests}");
    assert!(
        calls[1].contains("hello") && calls[1].contains("continue here"),
        "{}",
        calls[1]
    );
}

#[tokio::test]
async fn muse_consent_worker_cancellation_preserves_newer_draft() {
    let (_temp, root) = temp_git_root();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("unsent".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    app.composer.set_prompt("new draft".into());
    while app.pending_user_question_dialog().is_none() {
        assert!(app.focused_chat().unwrap().status.is_running());
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    app.stop_codex_session_turn(app.active_pane_tab_id().unwrap());
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert_eq!(app.composer.prompt, "new draft");
    assert!(
        app.composer
            .failed_inputs
            .iter()
            .any(|input| input.prompt == "unsent")
    );
    assert!(app.composer.prompt_history.is_empty());
    assert!(
        !crate::trust_store::trust_path(&root, HarnessKind::Muse)
            .unwrap()
            .exists()
    );
}

#[tokio::test]
async fn muse_background_reply_precedes_next_prompt_in_chat() {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
    let script = muse_consent_fixture(&root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("first prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    // Existing chats predate the optional saved result. Reconciliation must
    // verify their saved reply against the transcript instead.
    let session_id = app.focused_chat().unwrap().session_id;
    let recovery_path =
        interactive_session_metadata_path(&root, session_id).with_file_name("muse.json");
    let mut saved: serde_json::Value = crate::artifacts::read_json(&recovery_path).unwrap();
    saved.as_object_mut().unwrap().remove("result");
    crate::artifacts::write_json(&recovery_path, &saved).unwrap();

    let agent = |turn: &str, id: &str, text: &str| {
        serde_json::json!({"itemId":id,"kind":"agentMessage","turnId":turn,"revision":2,
            "status":"completed","text":text,"messagePhase":"finalAnswer"})
    };
    fs::write(
        script.join("session-resume"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":{
            "session":{"sessionId":"chat","workspaceRoot":root.as_str(),
                "createdByClient":{"name":"forgra"},"providerId":"meta",
                "activeTurnId":null,"status":"idle","approvalMode":{"mode":"onRequest"}},
            "pendingRequests":[],"viewCursor":"348",
            "lastTurn":{"turnId":"bg","terminal":"completed"},
            "history":{"mode":"inline","items":[
                agent("t", "agent", "reply"),
                agent("bg", "bgItem", "Background hello")]}}})
        .to_string(),
    )
    .unwrap();
    let ev = |method: &str, params: serde_json::Value| serde_json::json!({"jsonrpc":"2.0","method":method,"params":params});
    fs::write(
        script.join("view-page"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":{"events":[
            ev("turn/started", serde_json::json!({"sessionId":"chat","turnId":"bg","viewCursor":"341"})),
            ev("item/completed", serde_json::json!({"sessionId":"chat","viewCursor":"342","item":agent("bg", "bgItem", "Background hello")})),
            ev("turn/completed", serde_json::json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"348"})),
        ],"nextCursor":"348"}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        script.join("turn-start"),
        r#"{"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","turnId":"t2","status":"accepted","startedNewTurn":true,"disposition":"started"}}
{"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat","item":{"turnId":"t2","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent2","revision":2,"text":"reply two","status":"completed"}}}
{"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat","turnId":"t2","terminal":"completed","viewCursor":"done2"}}"#,
    )
    .unwrap();

    app.composer.set_prompt("second prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    assert_eq!(requests.matches("turn/start").count(), 2, "{requests}");
    let log = fs::read_to_string(&app.focused_chat().unwrap().markdown_log_path).unwrap();
    let label = log.find("Muse background update").expect("label");
    let background = log.find("Background hello").expect("background reply");
    let prompt = log.find("second prompt").expect("second prompt marker");
    let reply = log.find("reply two").expect("second reply");
    assert!(
        label < background && background < prompt && prompt < reply,
        "{log}"
    );
    assert_eq!(log.matches("Muse background update").count(), 1, "{log}");
    let live = render_to_text(&mut app, 120, 40);
    let live_label = live.find("Muse background update").expect("live label");
    let live_background = live.find("Background hello").expect("live background");
    let live_prompt = live.find("second prompt").expect("live prompt");
    let live_reply = live.find("reply two").expect("live reply");
    assert!(
        live_label < live_background && live_background < live_prompt && live_prompt < live_reply,
        "{live}"
    );
}

#[tokio::test]
async fn muse_cancellation_during_attach_restores_prompt_without_submitting() {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
    let script = muse_consent_fixture(&root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("first prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);

    fs::write(
        script.join("session-resume"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":{
            "session":{"sessionId":"chat","workspaceRoot":root.as_str(),
                "createdByClient":{"name":"forgra"},"providerId":"meta",
                "activeTurnId":"bg","status":"running","approvalMode":{"mode":"onRequest"}},
            "pendingRequests":[],"viewCursor":"341",
            "lastTurn":{"turnId":"t","terminal":"completed"},
            "history":{"mode":"inline","items":[
                {"itemId":"agent","kind":"agentMessage","turnId":"t","revision":2,
                 "status":"completed","text":"reply","messagePhase":"finalAnswer"}]}}})
        .to_string(),
    )
    .unwrap();
    app.composer.set_prompt("second prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let requests_path = script.join("requests");
    let started = Instant::now();
    while !fs::read_to_string(&requests_path)
        .unwrap_or_default()
        .contains("session/resume")
    {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "attach never reached session/resume"
        );
        if let Ok(message) =
            tokio::time::timeout(Duration::from_millis(20), receive_tui_message(&mut rx)).await
        {
            app.handle_tui_message_with_sender(message, &tx);
        }
    }
    let log_path = app.focused_chat().unwrap().markdown_log_path.clone();
    assert!(
        !fs::read_to_string(&log_path)
            .unwrap()
            .contains("second prompt")
    );
    app.stop_codex_session_turn(app.active_pane_tab_id().unwrap());
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert_eq!(app.composer.prompt, "second prompt");
    let requests = fs::read_to_string(&requests_path).unwrap();
    assert_eq!(requests.matches("turn/start").count(), 1, "{requests}");
    assert!(
        !fs::read_to_string(&log_path)
            .unwrap()
            .contains("second prompt"),
        "cancelled prompt marker was retained"
    );
}

#[tokio::test]
async fn muse_failed_attach_keeps_catch_up_and_retries_without_duplicate() {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
    let script = muse_consent_fixture(&root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("first prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);

    let agent = |turn: &str, id: &str, text: &str| {
        serde_json::json!({"itemId":id,"kind":"agentMessage","turnId":turn,"revision":2,
            "status":"completed","text":text,"messagePhase":"finalAnswer"})
    };
    fs::write(
        script.join("session-resume"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":{
            "session":{"sessionId":"chat","workspaceRoot":root.as_str(),
                "createdByClient":{"name":"forgra"},"providerId":"meta",
                "activeTurnId":null,"status":"idle","approvalMode":{"mode":"onRequest"}},
            "pendingRequests":[],"viewCursor":"348",
            "lastTurn":{"turnId":"bg","terminal":"completed"},
            "history":{"mode":"inline","items":[
                agent("t", "agent", "reply"),
                agent("bg", "bgItem", "Background hello")]}}})
        .to_string(),
    )
    .unwrap();
    let ev = |method: &str, params: serde_json::Value| serde_json::json!({"jsonrpc":"2.0","method":method,"params":params});
    fs::write(
        script.join("view-page"),
        serde_json::json!({"jsonrpc":"2.0","id":"$id","result":{"events":[
            ev("turn/started", serde_json::json!({"sessionId":"chat","turnId":"bg","viewCursor":"341"})),
            ev("item/completed", serde_json::json!({"sessionId":"chat","viewCursor":"342","item":agent("bg", "bgItem", "Background hello")})),
            ev("turn/completed", serde_json::json!({"sessionId":"chat","turnId":"bg","terminal":"completed","viewCursor":"348"})),
        ],"nextCursor":"348"}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        script.join("session-setApprovalMode"),
        r#"{"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","status":"accepted","applyOutcome":"completed","effectiveMode":{"mode":"onRequest","source":"forged","lastCommandId":"$command"}}}"#,
    )
    .unwrap();
    app.composer.set_prompt("second prompt".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_some());
    assert_eq!(app.composer.prompt, "second prompt");
    let log_path = app.focused_chat().unwrap().markdown_log_path.clone();
    let log = fs::read_to_string(&log_path).unwrap();
    assert_eq!(log.matches("Muse background update").count(), 1, "{log}");
    assert!(!log.contains("second prompt"), "{log}");
    assert!(render_to_text(&mut app, 120, 40).contains("Muse background update"));

    fs::remove_file(script.join("session-setApprovalMode")).unwrap();
    fs::write(
        script.join("turn-start"),
        r#"{"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","turnId":"t2","status":"accepted","startedNewTurn":true,"disposition":"started"}}
{"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat","item":{"turnId":"t2","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent2","revision":2,"text":"reply two","status":"completed"}}}
{"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat","turnId":"t2","terminal":"completed","viewCursor":"done2"}}"#,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    assert_eq!(requests.matches("turn/start").count(), 2, "{requests}");
    let log = fs::read_to_string(&log_path).unwrap();
    let label = log.find("Muse background update").unwrap();
    let background = log.find("Background hello").unwrap();
    let prompt = log.find("second prompt").unwrap();
    let reply = log.find("reply two").unwrap();
    assert!(
        label < background && background < prompt && prompt < reply,
        "{log}"
    );
    assert_eq!(log.matches("Muse background update").count(), 1, "{log}");
}

pub(super) fn muse_consent_fixture(root: &camino::Utf8Path) -> camino::Utf8PathBuf {
    let script = root.join(".git/muse-fixture");
    fs::create_dir_all(&script).unwrap();
    fs::write(script.join("turn-start"),r#"{"jsonrpc":"2.0","id":"$id","result":{"commandId":"$command","turnId":"t","status":"accepted","startedNewTurn":true,"disposition":"started"}}
{"jsonrpc":"2.0","method":"item/completed","params":{"sessionId":"chat","item":{"turnId":"t","kind":"agentMessage","messagePhase":"finalAnswer","itemId":"agent","revision":2,"text":"reply","status":"completed"}}}
{"jsonrpc":"2.0","method":"turn/completed","params":{"sessionId":"chat","turnId":"t","terminal":"completed","viewCursor":"done"}}"#).unwrap();
    script
}

#[tokio::test]
async fn muse_consent_queued_follow_up_cancellation_recovers_remaining_inputs() {
    use crate::muse_trust::{Action, Scope, update};
    let (_temp, root) = temp_git_root();
    let script = muse_consent_fixture(&root);
    update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
    update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Muse, InteractivePreset::Default, 0);
    app.composer.set_prompt("first".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    while app.focused_chat().unwrap().pending_first_send.is_some() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        assert!(app.pending_user_question_dialog().is_none());
    }
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    assert!(requests.contains("promptUnmatched"), "{requests}");
    let first = app.interactive_sessions[0].turns[0]
        .approval
        .as_ref()
        .unwrap();
    assert_eq!(first.requested, ApprovalPolicy::AskUser);
    assert_eq!(first.effective, ApprovalPolicy::AskUser);
    assert_eq!(first.provider_setting, "promptUnmatched");
    for prompt in ["second", "third"] {
        app.composer.chat_approval = Some(crate::harness_adapters::ApprovalPolicy::FullAccess);
        app.composer.set_prompt(prompt.into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
    }
    assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 2);
    while app.pending_user_question_dialog().is_none() {
        assert!(app.focused_chat().unwrap().status.is_running());
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(render_to_text(&mut app, 120, 32).contains("chat-full-access"));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert_eq!(app.composer.prompt, "second");
    assert!(
        app.composer
            .failed_inputs
            .iter()
            .any(|i| i.prompt == "third")
    );
    assert!(
        !update(&root, Action::Inspect, None)
            .unwrap()
            .enabled(Scope::ChatFullAccess)
    );
    let requests = fs::read_to_string(script.join("requests")).unwrap();
    assert_eq!(
        requests
            .lines()
            .filter(|l| l.contains("turn/start"))
            .count(),
        1
    );
}
