use super::*;

#[test]
fn closing_pane_detaches_running_acp_session_and_uses_harness_view_label() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    assert_eq!(app.view_label(), "Antigravity");

    app.close_active_pane();
    assert!(app.confirmation.is_none());
    assert!(app.pane_tree.pane_for_tab(tab_id).is_none());
    assert!(codex_session_tab_ref(&app, tab_id).status.is_running());
}

#[test]
fn current_session_step_error_renders_failure_dialog_and_enter_opens_step_output() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "broken workflow",
        TaskStatus::Failed,
        &[
            ("plan", None),
            ("implement", Some("compile failed\nmissing semicolon")),
        ],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 120, 32);
    let text = buffer_to_text(&buffer);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    assert_dashboard_connector_below(&buffer, card.area, "↑│");

    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("Reason"), "{text}");
    assert!(text.contains("compile failed"), "{text}");
    assert!(text.contains("[ Open Task ]"), "{text}");
    assert!(text.contains("[ Dismiss ]"), "{text}");
    assert!(!text.contains("Task:"), "{text}");
    assert!(!text.contains("ID:"), "{text}");
    assert!(!text.contains("Step:"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    let tab_id = app.active_tab_id().expect("active task output tab");
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { step_id, path, .. })
            if step_id == "implement" && path.ends_with("transcript.md")
    ));
}

#[test]
fn codex_session_streaming_history_boundary() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut saved = "previous line\n\n".repeat(32) + "Hello";
    fs::write(&path, encoded_transcript(&TranscriptEvent::agent(&saved))).unwrap();
    let mut history = super::super::tasks::indexed_history(&path, &Default::default(), false, None)
        .unwrap()
        .unwrap();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    app.focus_pane = FocusPane::Main;
    let mut chat = codex_session_stub("stream");
    chat.history = Some((1, history.clone()));
    let buffer = chat.output_buffer.clone();
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.activate_tab_by_id(id);
    let _guard = super::super::guarded_fs::forbid_io();
    let frame = |app: &mut TuiApp| {
        let text = render_to_buffer(app, 100, 16);
        // Compare styled content without the independently animated tab spinner.
        let area = app.layout.pane_hits[0].content;
        let mut content = Buffer::empty(area);
        for position in area.positions() {
            content[position] = text[position].clone();
        }
        let tab = codex_session_tab_ref(app, id);
        let body = tab.render_cache.as_ref().unwrap().body.clone();
        (content, tab.scroll, body)
    };
    let (first, initial, _) = frame(&mut app);
    assert!(initial > 0, "{first:?}");
    let width = app.layout.codex_session_transcript_body_hits[0].area.width;
    let edge = format!("\n\n{}", "x".repeat(usize::from(width)));
    let deltas = [
        " world",
        " con",
        "tin",
        "uous",
        " **bo",
        "ld**",
        &edge,
        "y",
        "\n\nparagraph",
    ];
    let mut previous = initial;
    for (index, delta) in deltas.into_iter().enumerate() {
        if delta == "\n\nparagraph" {
            app.scroll_codex_session_by_id(id, -6);
            let screen = render_to_buffer(&mut app, 100, 16);
            let (x, y) = text_position(&screen, "previous line").unwrap();
            assert!(app.handle_codex_session_transcript_mouse_down(x, y));
            assert!(app.handle_codex_session_transcript_mouse_drag(x + 5, y));
            app.finish_codex_session_transcript_selection_drag();
            previous = codex_session_tab_ref(&app, id).scroll;
        }
        let selection = |app: &TuiApp| {
            app.codex_session_transcript_selection
                .as_ref()
                .map(|s| s.range())
        };
        let before = selection(&app);
        push_codex_session_semantic_event(&buffer, 1, TranscriptEvent::agent(delta));
        app.drain_codex_session_output_buffer(id);
        let request = uuid::Uuid::new_v4();
        let boundary = index as u64 + 2;
        let tab = app.codex_session_tab_mut_by_id(id).unwrap();
        tab.pending_history = Some((boundary, tab.semantic_transcript_version));
        tab.history_request = Some((request, tab.semantic_transcript_version));
        let (live, scroll, cold) = frame(&mut app);
        let (warm, _, cached) = frame(&mut app);
        assert!(std::sync::Arc::ptr_eq(&cold, &cached));
        assert_eq!(live, warm);
        if index < 6 {
            let text = buffer_area_text(&live, live.area);
            assert!(text.contains("Hello world"), "{text}");
            if index >= 3 {
                assert!(text.contains("Hello world continuous"), "{text}");
            }
            assert_eq!(scroll, initial);
        } else if delta == "y" {
            assert_eq!(scroll, previous + 1);
        } else if before.is_some() {
            assert_eq!(scroll, previous);
            assert_eq!(selection(&app), before);
        }
        previous = scroll;
        saved.push_str(delta);
        history.events[0] = TranscriptEvent::agent(&saved);
        app.publish_chat_history(request, id, Ok((boundary, history.clone())));
        let (published, after, _) = frame(&mut app);
        assert_eq!(live, published);
        assert_eq!(scroll, after);
        assert_eq!(selection(&app), before);
    }
}

#[test]
fn codex_session_streaming_persisted_tool_boundary() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut writer = BatchedTranscriptWriter::new(fs::File::create(&path).unwrap());
    let history = || {
        super::super::tasks::indexed_history(&path, &Default::default(), false, None)
            .unwrap()
            .unwrap()
    };
    let saved = TranscriptEvent::agent("previous line\n\n".repeat(32) + "Before");
    writer
        .write_all(encoded_transcript(&saved).as_bytes())
        .unwrap();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut chat = codex_session_stub("stream");
    chat.history = Some((writer.boundary().unwrap(), history()));
    let request = uuid::Uuid::new_v4();
    chat.history_request = Some((request, 0));
    let buffer = chat.output_buffer.clone();
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.activate_tab_by_id(id);
    app.runtime_tx = Some(mpsc::unbounded_channel().0);
    for event in [
        TranscriptEvent::tool_call(
            "item/started",
            Some("read_file".into()),
            serde_json::Value::Null,
            "data",
        ),
        TranscriptEvent::agent("After"),
    ] {
        writer
            .write_all(encoded_transcript(&event).as_bytes())
            .unwrap();
        push_persisted_event(&writer, &buffer, 1, event);
        let _guard = super::super::guarded_fs::forbid_io();
        app.drain_codex_session_output_buffer(id);
    }
    let published = (writer.boundary().unwrap(), history());
    let _guard = super::super::guarded_fs::forbid_io();
    let frame = |app: &mut TuiApp| {
        let screen = render_to_buffer(app, 100, 16);
        let mut area = app.layout.main_content.unwrap();
        // Exclude the animated tab title.
        area.y += 2;
        area.height -= 2;
        let text = buffer_area_text(&screen, area);
        (text, codex_session_tab_ref(app, id).scroll)
    };
    let live = frame(&mut app);
    assert!(
        live.0.contains("After") && !live.0.contains("BeforeAfter"),
        "{}",
        live.0
    );
    assert_eq!(live, frame(&mut app));
    app.publish_chat_history(request, id, Ok(published));
    assert!(codex_session_tab_ref(&app, id).pending_history.is_none());
    assert_eq!(live, frame(&mut app));
}

#[test]
fn codex_session_streaming_after_folded_update() {
    check_streaming_tool_update(false, true);
}

#[test]
fn codex_session_streaming_expanded_snapshot() {
    check_streaming_tool_update(true, true);
    check_streaming_tool_update(true, false);
}

#[test]
fn codex_session_streaming_select_all_copy() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(&path, encoded_transcript(&TranscriptEvent::agent("Hello"))).unwrap();
    let history = super::super::tasks::indexed_history(&path, &Default::default(), false, None)
        .unwrap()
        .unwrap();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    let mut chat = codex_session_stub("stream");
    chat.history = Some((fs::metadata(&path).unwrap().len(), history));
    chat.markdown_log_path = path;
    chat.semantic_transcript = vec![TranscriptEvent::agent(" world")];
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "stream".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.id = chat.session_id;
    app.interactive_sessions.push(record);
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.activate_tab_by_id(id);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 120, 24);
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    app.copy_codex_session_transcript_selection(id);
    assert!(app.pending_transcript_copy.is_some());
    let TuiMessage::TranscriptCopy(_, _, result) = rx.blocking_recv().unwrap() else {
        panic!()
    };
    assert!(result.unwrap().contains("Hello world"));
}

#[test]
fn codex_session_streaming_message_revisions_cold_and_warm() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut chat = codex_session_stub("chat");
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    for (id, text) in [
        ("a", "Obsolete"),
        ("a", "**Five minutes**"),
        ("b", "**Five minutes**"),
    ] {
        chat.semantic_transcript.extend(messages.observe(
            "item/completed",
            &json!({"item":{"type":"agentMessage","id":id,"text":text}}),
        ));
    }
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.activate_tab_by_id(id);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 120, 24);
        assert_eq!(text.matches("Five minutes").count(), 2, "{text}");
        assert!(
            !text.contains("Obsolete")
                && !text.contains("**Five")
                && !text.contains("forgra/codex-message")
        );
    }
}

#[test]
fn codex_session_streaming_plan_revisions_preserve_tool_offsets() {
    let (_temp, root) = temp_root();
    let plan = |revision: &str, body: &str| {
        TranscriptEvent::tool_output(Some(PLAN_STREAM.into()), None, body)
            .with_item_id(Some("turn".into()))
            .with_status(Some(revision.into()))
    };
    let path = root.join("transcript.md");
    fs::write(&path, encoded_transcript(&plan("1", "First"))).unwrap();
    let history = super::super::tasks::indexed_history(&path, &Default::default(), false, None)
        .unwrap()
        .unwrap();
    for revision in ["1", "2"] {
        let mut app = test_app(root.clone());
        clear_startup_tab(&mut app);
        let mut chat = codex_session_stub("plan");
        chat.history = Some((100, history.clone()));
        chat.semantic_transcript = vec![
            plan(revision, " step"),
            TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), "data")
                .with_item_id(Some("read".into()))
                .with_status(Some("completed".into())),
            TranscriptEvent::agent("After tool"),
        ];
        let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
        app.activate_tab_by_id(id);
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 24);
        assert!(
            text.contains("step") && text.contains("After tool"),
            "{text}"
        );
        assert_eq!(text.contains("First step"), revision == "1", "{text}");
        let cache = codex_session_tab_ref(&app, id)
            .render_cache
            .as_ref()
            .unwrap();
        assert_eq!(cache.header_lines[0].1, FoldId::Group(101));
    }
}

#[test]
fn codex_session_semantic_render_cache_reuses_and_invalidates() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let buffer = codex_session_tab_ref(&app, tab_id).output_buffer.clone();
    push_codex_session_semantic_event(&buffer, 1, TranscriptEvent::agent("# First **answer**"));
    push_codex_session_semantic_event(
        &buffer,
        1,
        TranscriptEvent::tool_output(
            Some("process/outputDelta".to_owned()),
            Some("process".to_owned()),
            "tool body\n",
        ),
    );
    app.drain_codex_session_output_buffer(tab_id);

    render_to_text(&mut app, 120, 20);
    let first = codex_session_cache_snapshot(&app, tab_id);
    render_to_text(&mut app, 120, 20);
    let reused = codex_session_cache_snapshot(&app, tab_id);
    assert_eq!(reused.0, first.0);
    assert_eq!(reused.1, first.1);

    push_codex_session_semantic_event(&buffer, 1, TranscriptEvent::agent("Second semantic event"));
    app.drain_codex_session_output_buffer(tab_id);
    render_to_text(&mut app, 120, 20);
    let semantic = codex_session_cache_snapshot(&app, tab_id);
    assert_ne!(semantic.0.semantic_version, first.0.semantic_version);
    assert_eq!(semantic.1, first.1 + 1);

    app.toggle_transcript_fold(tab_id, FoldId::Group(1));
    render_to_text(&mut app, 120, 20);
    let folded = codex_session_cache_snapshot(&app, tab_id);
    assert_ne!(folded.0.fold_signature, semantic.0.fold_signature);
    assert_eq!(folded.1, semantic.1 + 1);

    app.palette.text = Color::Yellow;
    render_to_text(&mut app, 120, 20);
    let rethemed = codex_session_cache_snapshot(&app, tab_id);
    assert_ne!(rethemed.0.palette, folded.0.palette);
    assert_eq!(rethemed.1, folded.1 + 1);

    app.icon_mode = IconMode::Ascii;
    render_to_text(&mut app, 120, 20);
    let markdown_options = codex_session_cache_snapshot(&app, tab_id);
    assert_ne!(
        markdown_options.0.markdown_options,
        rethemed.0.markdown_options
    );
    assert_eq!(markdown_options.1, rethemed.1 + 1);

    render_to_text(&mut app, 90, 20);
    let resized = codex_session_cache_snapshot(&app, tab_id);
    assert_ne!(resized.0.viewport_width, markdown_options.0.viewport_width);
    assert_eq!(resized.1, markdown_options.1 + 1);
}

#[test]
fn codex_session_raw_render_cache_invalidates_for_fallback_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::Output {
            chunk: "raw first".to_owned(),
        },
    );
    render_to_text(&mut app, 100, 18);
    let first = codex_session_cache_snapshot(&app, tab_id);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::Output {
            chunk: "\nraw second".to_owned(),
        },
    );
    render_to_text(&mut app, 100, 18);
    let appended = codex_session_cache_snapshot(&app, tab_id);

    assert_ne!(appended.0.raw_version, first.0.raw_version);
    assert_eq!(appended.1, first.1 + 1);
}

#[test]
fn codex_session_raw_fallback_normalizes_complete_powershell_wrapper_lines() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let wrapper = r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command "Get-ChildItem src""#;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::Output {
            chunk: format!("  $ {wrapper}  \nmentions {wrapper}"),
        },
    );
    let text = render_to_text(&mut app, 140, 18);

    assert!(text.contains("$ Get-ChildItem src"), "{text}");
    assert!(text.contains(&format!("mentions {wrapper}")), "{text}");
    assert!(
        !text.contains("$ \"C:\\Program Files\\PowerShell"),
        "{text}"
    );
    let raw = codex_session_tab_ref(&app, tab_id).transcript.join("\n");
    assert!(raw.contains(wrapper), "{raw}");
}

#[test]
fn codex_session_follow_tail_uses_wrapped_visual_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let repeated = "wrapped segment ".repeat(30);
    let chunk = (1..=4)
        .map(|line| format!("wrapped line {line:02} {repeated}tail-marker-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Output { chunk });

    let text = render_to_text(&mut app, 48, 16);

    assert!(codex_session_tab_ref(&app, tab_id).scroll > 0);
    assert!(text.contains("tail-marker-04"), "{text}");
    assert!(!text.contains("wrapped line 01"), "{text}");
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_manual_scroll_pauses_follow_tail_across_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 40);
    render_to_text(&mut app, 100, 16);
    let tail_scroll = codex_session_tab_ref(&app, tab_id).scroll;
    assert!(tail_scroll > 0);

    app.scroll_codex_session_by_id(tab_id, -6);
    let paused_scroll = codex_session_tab_ref(&app, tab_id).scroll;
    assert!(paused_scroll < tail_scroll);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    append_codex_session_lines(&mut app, tab_id, 41, 48);
    let text = render_to_text(&mut app, 100, 16);

    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, paused_scroll);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    assert!(!text.contains("codex transcript line 48"));
}

#[test]
fn codex_session_scrolling_back_to_end_resumes_follow_tail() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 40);
    render_to_text(&mut app, 100, 16);
    app.scroll_codex_session_by_id(tab_id, -6);
    append_codex_session_lines(&mut app, tab_id, 41, 48);
    render_to_text(&mut app, 100, 16);
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);

    app.scroll_codex_session_by_id(tab_id, 1_000);
    let text = render_to_text(&mut app, 100, 16);

    assert!(text.contains("codex transcript line 48"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn codex_session_start_params_default_to_implement_effort() {
    let (_temp, root) = temp_root();
    let options = InteractiveLaunchOptions {
        opencode_approval: None,
        opencode_scope: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };

    let thread_params = codex_session_thread_start_params(&root, &options);
    let turn_params = codex_session_turn_start_params(&root, &options, "thread_fake").unwrap();

    assert_eq!(
        thread_params["config"]["model_reasoning_effort"],
        turn_params["effort"]
    );
    assert!(thread_params.get("reasoningEffort").is_none());
    assert!(turn_params.get("reasoningEffort").is_none());
    assert_eq!(turn_params["effort"], "medium");
    assert_eq!(turn_params["collaborationMode"]["mode"], "default");
    assert_eq!(
        turn_params["collaborationMode"]["settings"]["reasoning_effort"],
        "medium"
    );
}

#[test]
fn codex_session_service_tier_params_override_global_defaults() {
    let (_temp, root) = temp_root();
    for (tier, expected) in [
        (None, Some(serde_json::Value::Null)),
        (
            Some(CodexServiceTierOverride::UltraFast),
            Some(serde_json::json!("ultrafast")),
        ),
        (Some(CodexServiceTierOverride::Standard), Some(json!(null))),
        (Some(CodexServiceTierOverride::Fast), Some(json!("fast"))),
    ] {
        let options = InteractiveLaunchOptions {
            opencode_approval: None,
            opencode_scope: None,
            agent_selection: None,
            provider_command: false,
            text_files: vec![],
            review: None,
            compact: false,
            selections: None,
            native_thread: None,
            display_prompt: None,
            submitted: None,
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions {
                codex_service_tier: tier,
                ..HarnessOptions::default()
            },
            image_attachments: Vec::new(),
        };

        let thread_params = codex_session_thread_start_params(&root, &options);
        let turn_params = codex_session_turn_start_params(&root, &options, "thread_fake").unwrap();
        assert_eq!(thread_params.get("serviceTier").cloned(), expected);
        assert_eq!(turn_params.get("serviceTier").cloned(), expected);
    }
}

#[test]
fn codex_session_start_params_infer_plan_and_preserve_explicit_effort() {
    let (_temp, root) = temp_root();
    let plan = InteractiveLaunchOptions {
        opencode_approval: None,
        opencode_scope: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: String::new(),
        skill: None,
        preset: InteractivePreset::Plan,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    };
    let review = InteractiveLaunchOptions {
        opencode_approval: None,
        opencode_scope: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        preset: InteractivePreset::Review,
        harness_options: HarnessOptions {
            effort: Some("medium".to_owned()),
            ..HarnessOptions::default()
        },
        ..plan.clone()
    };

    let plan_thread = codex_session_thread_start_params(&root, &plan);
    let plan_turn = codex_session_turn_start_params(&root, &plan, "thread_fake").unwrap();
    let review_thread = codex_session_thread_start_params(&root, &review);

    let review_turn = codex_session_turn_start_params(&root, &review, "thread_fake").unwrap();
    for (thread, turn, mode, effort) in [
        (plan_thread, plan_turn, "plan", "xhigh"),
        (review_thread, review_turn, "default", "medium"),
    ] {
        assert!(thread.get("reasoningEffort").is_none());
        assert_eq!(thread["config"]["model_reasoning_effort"], effort);
        assert_eq!(turn["effort"], effort);
        assert_eq!(turn["collaborationMode"]["mode"], mode);
        assert_eq!(
            turn["collaborationMode"]["settings"]["reasoning_effort"],
            effort
        );
    }
}

#[test]
fn codex_session_turn_input_includes_local_images_after_text() {
    let (_temp, root) = temp_root();
    let image_path = root.join("attachments/image-01.png");
    let options = InteractiveLaunchOptions {
        opencode_approval: None,
        opencode_scope: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: "inspect".to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: vec![HarnessImageAttachment {
            name: "image-1.png".to_owned(),
            path: image_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 75,
        }],
    };

    let input = codex_session_turn_input(&root, &options).unwrap();

    assert_eq!(
        input,
        vec![
            json!({
                "type": "text",
                "text": "inspect",
                "text_elements": []
            }),
            json!({
                "type": "localImage",
                "path": image_path.as_str(),
                "detail": null
            })
        ]
    );
}

#[test]
fn codex_session_tab_titles_include_state_markers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex",
    ))));

    assert_working_tab_title(
        &app.tab_title(&app.tabs[app.active_tab]),
        "Codex",
        IconMode::Unicode,
    );

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex tab");
        };
        tab.pending_question = Some(codex_session_pending_question_stub());
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "? Codex");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex tab");
        };
        tab.pending_question = None;
        tab.status = CodexSessionStatus::Idle;
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "✓ Codex");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex tab");
        };
        tab.status = CodexSessionStatus::Failed("session failed".to_owned());
    }
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "! Codex");
}

#[test]
fn codex_session_launch_dir_uses_target_input_and_empty_falls_back_to_base() {
    let (_temp, root) = temp_root();
    let target = root.join("target-dir");
    fs::create_dir_all(&target).unwrap();

    let launch_dir = codex_session_launch_dir(target.as_str(), &root).unwrap();
    assert_same_path(&launch_dir, &target);
    let fallback_dir = codex_session_launch_dir("", &root).unwrap();
    assert_same_path(&fallback_dir, &root);
}

#[test]
fn codex_session_omits_status_prefix_but_keeps_pending_question() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.icon_mode = IconMode::Unicode;
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("working"), "{text}");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = Some(codex_session_pending_question_stub());
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(text.contains("Continue?"), "{text}");
    assert_eq!(app.layout.user_question_option_hits.len(), 1);

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.pending_question = None;
        tab.status = CodexSessionStatus::Idle;
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("done"), "{text}");

    {
        let MainTabKind::CodexSession(tab) = &mut app.tabs[app.active_tab].kind else {
            panic!("expected Codex session tab");
        };
        tab.status = CodexSessionStatus::Failed("session failed".to_owned());
    }
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("status:"), "{text}");
    assert!(!text.contains("failed"), "{text}");
}

#[test]
fn codex_session_submitted_prompt_renders_before_semantic_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("summarize this file"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    push_codex_session_semantic_event(
        &codex_session_tab_ref(&app, tab_id).output_buffer,
        turn_generation,
        TranscriptEvent::agent("Codex semantic output"),
    );
    app.drain_codex_session_output_buffer(tab_id);

    let text = render_to_text(&mut app, 100, 24);
    let prompt_index = text.find("> summarize this file").expect("prompt marker");
    let output_index = text.find("Codex semantic output").expect("semantic output");
    assert!(prompt_index < output_index, "{text}");
}

#[test]
fn codex_session_prompted_failure_renders_error_after_prompt_marker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("launch with prompt"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::Failed {
            error: "starting Codex runtime failed: app-server unavailable".to_owned(),
        },
        None,
    );

    let text = render_to_text(&mut app, 100, 24);
    let prompt_index = text.find("> launch with prompt").expect("prompt marker");
    let error_index = text
        .find("starting Codex runtime failed: app-server unavailable")
        .expect("failure text");
    assert!(prompt_index < error_index, "{text}");
}

#[test]
fn codex_session_pending_question_renders_prompt_before_question_ui() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    session
        .queued_turns
        .push_back(codex_launch_options("start with this prompt"));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let turn_generation = {
        let MainTabKind::CodexSession(session) = active_tab_kind_mut(&mut app).unwrap() else {
            panic!("expected Codex session tab");
        };
        prepare_next_queued_codex_session_turn(tab_id, session)
            .expect("queued turn")
            .identity
            .turn_generation
    };
    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Continue?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
        None,
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> start with this prompt"), "{text}");
    assert!(text.contains("Continue?"), "{text}");
    assert!(app.layout.user_question_option_hits.len() == 1);
    assert!(!text.contains("answer:"), "{text}");
    let prompt_index = text
        .find("> start with this prompt")
        .expect("prompt marker");
    let question_index = text.find("Continue?").expect("question UI");
    assert!(prompt_index < question_index, "{text}");
}

#[test]
fn codex_session_drag_selection_highlights_and_copies_exact_text() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.transcript = vec!["alpha bravo".to_owned(), "beta charlie".to_owned()];
    app.focus_pane = FocusPane::Main;
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    let buffer = render_to_buffer(&mut app, 100, 24);
    let start = text_position(&buffer, "alpha").expect("alpha position");
    let charlie = text_position(&buffer, "charlie").expect("charlie position");
    let end_x = charlie.0.saturating_add("charlie".len() as u16 - 1);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), start.0, start.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Drag(MouseButton::Left), end_x, charlie.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), end_x, charlie.1),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_eq!(buffer[(start.0, start.1)].bg, app.palette.selection_bg);
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("alpha bravo\nbeta charlie")
    );
}

#[test]
fn codex_session_ctrl_a_copy_uses_logical_lines_without_wrap_newlines() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let line = "alpha beta gamma delta epsilon zeta eta theta";
    let mut session = codex_session_stub("Codex session");
    session.transcript = vec![line.to_owned()];
    app.focus_pane = FocusPane::Main;
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    render_to_text(&mut app, 28, 18);

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();

    assert_eq!(take_test_clipboard_text().as_deref(), Some(line));
}

#[test]
fn codex_session_right_click_copies_focused_and_unfocused_tab_selection() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let long_line = "alpha bravo gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon";
    let mut first = codex_session_stub("First chat");
    first.transcript = vec![long_line.to_owned()];
    let mut second = codex_session_stub("Second chat");
    second.semantic_transcript = vec![
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("cargo test".to_owned()),
            "hidden stdout line\n".to_owned(),
        ),
        TranscriptEvent::agent("visible agent line"),
    ];
    app.focus_pane = FocusPane::Main;
    let first_id = app.push_tab(MainTabKind::CodexSession(Box::new(first)));
    let second_id = app.push_tab(MainTabKind::CodexSession(Box::new(second)));
    render_to_text(&mut app, 140, 26);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 26);
    let second_pane = app.active_pane_id;
    let first_pane = app.pane_tree.pane_for_tab(first_id).unwrap();
    assert_ne!(first_pane, second_pane);
    assert_eq!(app.active_pane_tab_id(), Some(second_id));

    app.focus_pane(first_pane);
    render_to_text(&mut app, 140, 26);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        app.codex_session_transcript_selection
            .as_ref()
            .map(|s| s.tab_id),
        Some(first_id)
    );
    app.focus_pane(second_pane);
    render_to_text(&mut app, 140, 26);
    let first_body = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == first_id)
        .copied()
        .expect("unfocused first transcript body");
    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        first_body.area.x,
        first_body.area.y,
    ));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(long_line));
    assert_eq!(
        app.status_message.as_deref(),
        Some("copied transcript text")
    );
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_id, second_pane);
    assert_eq!(app.active_pane_tab_id(), Some(second_id));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(
        app.codex_session_transcript_selection
            .as_ref()
            .map(|s| s.tab_id),
        Some(first_id)
    );
    assert!(
        app.codex_session_transcript_selection
            .as_ref()
            .unwrap()
            .has_selection()
    );

    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    let second_body = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == second_id)
        .copied()
        .expect("focused second transcript body");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        second_body.area.x,
        second_body.area.bottom().saturating_sub(1),
    ));
    let copied = take_test_clipboard_text().expect("copied folded transcript");
    assert!(copied.contains("1 command"), "{copied}");
    assert!(copied.contains("visible agent line"), "{copied}");
    assert!(!copied.contains("$ cargo test"), "{copied}");
    assert!(!copied.contains("hidden stdout line"), "{copied}");
    assert_eq!(
        app.status_message.as_deref(),
        Some("copied transcript text")
    );
    assert_eq!(app.active_pane_id, second_pane);
    assert_eq!(app.active_pane_tab_id(), Some(second_id));
    assert_eq!(
        app.codex_session_transcript_selection
            .as_ref()
            .map(|s| s.tab_id),
        Some(second_id)
    );

    let old_body = second_body;
    let hidden_id = app.push_tab(MainTabKind::Core(MainView::Dashboard));
    render_to_text(&mut app, 140, 26);
    assert_eq!(app.active_pane_tab_id(), Some(hidden_id));
    assert!(
        !app.layout
            .codex_session_transcript_body_hits
            .iter()
            .any(|hit| hit.tab_id == second_id)
    );
    app.status_message = None;
    app.error_message = None;
    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        old_body.area.x,
        old_body.area.y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.active_pane_tab_id(), Some(hidden_id));
    assert_eq!(
        app.codex_session_transcript_selection
            .as_ref()
            .map(|s| s.tab_id),
        Some(second_id)
    );
}

#[test]
fn codex_session_right_click_unavailable_history_reports_error_without_focus_change() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Saved chat");
    session.transcript = vec!["selected transcript".to_owned()];
    app.focus_pane = FocusPane::Main;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    render_to_text(&mut app, 100, 24);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    let selection_before = app.codex_session_transcript_selection.clone();
    let active_pane = app.active_pane_id;
    app.codex_session_tab_mut_by_id(tab_id)
        .unwrap()
        .history_request = Some((uuid::Uuid::new_v4(), 1));
    let body = app.layout.codex_session_transcript_body_hits[0];
    app.status_message = Some("unchanged".to_owned());
    app.error_message = None;
    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        body.area.x,
        body.area.y,
    ));
    assert_eq!(
        app.error_message.as_deref(),
        Some("Transcript unavailable for copying")
    );
    assert_eq!(app.status_message.as_deref(), Some("unchanged"));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.codex_session_transcript_selection, selection_before);
}

#[test]
fn codex_session_fold_header_click_toggles_but_drag_selects() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.semantic_transcript = vec![
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("cargo test".to_owned()),
            "hidden stdout line\n".to_owned(),
        ),
        TranscriptEvent::agent("visible after tool"),
    ];
    app.focus_pane = FocusPane::Main;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    render_to_buffer(&mut app, 100, 24);
    let fold = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TranscriptFold(FoldId::Group(0)))
    });

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            fold.area.x,
            fold.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            fold.area.x,
            fold.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("$ cargo test"));
    assert!(!text.contains("hidden stdout line"));
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("hidden stdout line"), "{text}");

    app.toggle_transcript_fold(tab_id, FoldId::Group(0));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let fold = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TranscriptFold(FoldId::Group(0)))
    });
    let visible = text_position(&buffer, "visible after tool").expect("visible line");
    let visible_end = visible
        .0
        .saturating_add("visible after tool".len() as u16 - 1);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            fold.area.x,
            fold.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            visible_end,
            visible.1,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            visible_end,
            visible.1,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("hidden stdout line"), "{text}");
    assert!(app.codex_session_transcript_selection.is_some());

    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let copied = take_test_clipboard_text().expect("copied drag selection");
    assert!(!copied.contains("$ cargo test"), "{copied}");
    assert!(copied.contains("1 command"), "{copied}");
    assert!(copied.contains("visible after tool"), "{copied}");
    assert!(!copied.contains("hidden stdout line"), "{copied}");
}

#[test]
fn focused_codex_session_wrap_sizes_prompt_with_stop_button_gutter() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    render_to_text(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let width = usize::from(area.width) - COMPOSER_PROMPT_PREFIX_WIDTH;
    let prompt = "a".repeat(width * 3);
    app.composer.set_prompt(prompt.clone());
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (buffer, visible, position) = render_to_backend_state(&mut app, 100, 24);
    let area = rendered_composer_prompt_area(&app);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let stop = app.layout.codex_composer_control_hits[0].area;
    assert_eq!(area.right(), stop.x);
    assert_eq!(area.height, 4);
    assert!(visible);
    assert_eq!(position, (x, area.y + 3));
    assert_eq!(buffer[(area.right() - 1, area.y + 2)].symbol(), "a");
    app.handle_composer_mouse_down(x, area.y + 3);
    assert_eq!(app.composer.cursor, prompt.len());
    assert_eq!(app.composer.prompt, prompt);
}

#[test]
fn focused_codex_session_stop_button_centers_in_expanded_prompt() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.focus_pane = FocusPane::Composer;
    app.composer
        .set_prompt("one\ntwo\nthree\nfour\nfive".to_owned());

    let (buffer, _, _) = render_to_backend_state(&mut app, 100, 24);
    let hit = app
        .layout
        .codex_composer_control_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .copied()
        .expect("Codex composer control hit");
    let prompt_area = rendered_composer_prompt_area(&app);
    let stop_text = " ■ Stop ";
    let label_y = hit.area.y.saturating_add(hit.area.height / 2);

    assert_eq!(prompt_area.height, 5);
    assert_eq!(hit.area.height, 3);
    assert_eq!(hit.area.y, prompt_area.y.saturating_add(1));
    assert_eq!(label_y, prompt_area.y.saturating_add(2));
    assert_eq!(hit.area.x, prompt_area.right());
    assert_eq!(
        buffer_row_text(&buffer, label_y, hit.area.x, hit.area.width),
        stop_text
    );
}

#[test]
fn copy_reply_empty_review_before_started_survives_restart() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    let mut tab = codex_session_stub("review");
    let session = tab.session_id;
    tab.turn_generation = 2;
    tab.active_turn_generation = Some(2);
    tab.active_turn_index = Some(2);
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "saved".into(),
        root.clone(),
        None,
        vec![],
        vec![],
        id,
    );
    record.id = session;
    let index = record.push_running_turn(None, None);
    record.mark_turn_running(Some(index), 1);
    record.turns[0].acp_launch = Some(codex_launch_options("first"));
    record.mark_terminal(InteractiveSessionStatus::Completed);
    record.push_pending_turn(None, None);
    record.mark_running(None, vec![]);
    app.add_interactive_session(record).unwrap();
    app.handle_codex_session_event(id, CodexSessionEvent::EmptyReview);
    let saved = load_interactive_sessions(&root).unwrap().pop().unwrap();
    assert!(saved.suppress_reply && !saved.empty_review);
    assert_eq!(saved.turns.len(), 1);
    assert_eq!(saved.status, InteractiveSessionStatus::Completed);
}

#[test]
fn codex_session_terminal_event_atomically_updates_only_active_turn_record() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (session_id, turn_index, turn_generation) =
        attach_codex_session_record_for_tab(&mut app, tab_id, "gpt-5.3-codex");
    app.add_interactive_session_pending_turn(
        session_id,
        Some("gpt-5.3-codex".to_owned()),
        None,
        None,
        None,
        false,
    );

    app.handle_codex_session_event_with_sender(
        tab_id,
        turn_generation.saturating_add(1),
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(InteractiveSessionTerminalResult::successful(
                codex_session_tab_ref(&app, tab_id).session_id,
                turn_index,
                codex_session_tab_ref(&app, tab_id).turn_generation,
                Some("gpt-5.3-codex".to_owned()),
                OffsetDateTime::now_utc(),
                StepUsageMetrics {
                    tokens_read: 9_999,
                    ..StepUsageMetrics::default()
                },
                Vec::new(),
            )),
        },
        None,
    );
    let before_completion = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert_eq!(before_completion.status, InteractiveSessionStatus::Running);
    assert_eq!(
        before_completion
            .turns
            .iter()
            .find(|turn| turn.index == turn_index)
            .unwrap()
            .usage,
        StepUsageMetrics::default()
    );

    let completed_at = OffsetDateTime::now_utc();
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
                StepUsageMetrics {
                    tokens_read: 1_000,
                    tokens_written: 200,
                    ..StepUsageMetrics::default()
                },
                Vec::new(),
            )),
        },
        None,
    );

    let record = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert_eq!(record.status, InteractiveSessionStatus::Completed);
    assert_eq!(record.completed_at, Some(completed_at));
    assert_eq!(record.turns.len(), 1);
    let active = record
        .turns
        .iter()
        .find(|turn| turn.index == turn_index)
        .unwrap();
    assert_eq!(active.status, InteractiveSessionTurnStatus::Completed);
    assert_eq!(active.completed_at, Some(completed_at));
    assert_eq!(active.usage.tokens_read, 1_000);
    assert_eq!(active.usage.tokens_written, 200);
}

#[test]
fn codex_session_queued_prompt_creates_pending_turn_record() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (session_id, _turn_index, _turn_generation) =
        attach_codex_session_record_for_tab(&mut app, tab_id, "gpt-5.3-codex");

    let mut options = codex_launch_options("queued prompt");
    options.harness_options.model = Some("gpt-5.3-codex".to_owned());
    options.harness_options.effort = Some("medium".into());
    assert!(app.submit_focused_codex_session_turn(options, &app_tx));

    let session = codex_session_tab_ref(&app, tab_id);
    assert_eq!(session.queued_turns.len(), 1);
    assert_eq!(session.queued_turns[0].prompt, "queued prompt");
    let record = app
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert_eq!(record.turns.len(), 2);
    let pending = record.turns.iter().find(|turn| turn.index == 2).unwrap();
    assert_eq!(pending.status, InteractiveSessionTurnStatus::Pending);
    assert_eq!(pending.requested_model.as_deref(), Some("gpt-5.3-codex"));
    assert_eq!(pending.requested_effort.as_deref(), Some("medium"));
    assert_eq!(pending.effective_effort, None);
    assert!(pending.started_at.is_none());
}

#[test]
fn codex_session_clears_queued_pending_turn_records_on_failure_and_stop() {
    for stop_with_failure in [true, false] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
        clear_startup_tab(&mut app);
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
            "Codex session",
        ))));
        let (session_id, _turn_index, turn_generation) =
            attach_codex_session_record_for_tab(&mut app, tab_id, "gpt-5.3-codex");

        let mut options = codex_launch_options("discarded queued prompt");
        options.harness_options.model = Some("gpt-5.3-codex".to_owned());
        assert!(app.submit_focused_codex_session_turn(options, &app_tx));
        assert_eq!(
            app.interactive_sessions
                .iter()
                .find(|record| record.id == session_id)
                .unwrap()
                .turns
                .len(),
            2
        );

        if stop_with_failure {
            app.handle_codex_session_event_with_sender(
                tab_id,
                turn_generation,
                CodexSessionEvent::Failed {
                    error: "turn failed".to_owned(),
                },
                None,
            );
        } else {
            app.stop_codex_session_turn(tab_id);
        }

        let session = codex_session_tab_ref(&app, tab_id);
        assert!(session.queued_turns.is_empty());
        let record = app
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap();
        assert_eq!(record.turns.len(), 1);
        assert_ne!(
            record.turns[0].status,
            InteractiveSessionTurnStatus::Pending
        );
    }
}

#[test]
fn live_codex_session_close_and_quit_prompt_before_kill() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let session = codex_session_stub("Codex session");
    let token = session.cancellation_token.clone();
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));

    app.close_active_tab();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::KillCodexSession { tab_id: id }) if *id == tab_id
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 120, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(token.is_cancelled());
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::CodexSession(_)))
    );

    app.open_core_tab(MainView::Settings);
    let session = codex_session_stub("Codex session");
    let token = session.cancellation_token.clone();
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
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
    assert!(token.is_cancelled());
}

#[test]
fn codex_session_pending_request_accepts_keyboard_answer() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "please decide").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    let method = "item/commandExecution/requestApproval";
    let params = json!({
        "reason": "The verification needs this command.",
        "command": "powershell.exe -NoProfile -Command \"git status --short\"",
    });

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: crate::harness_adapters::codex_approval_question(method, &params),
            options: crate::harness_adapters::codex_approval_options(method, &params),
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    app.focus_pane = FocusPane::Composer;

    let text = render_to_text(&mut app, 100, 24);
    assert_eq!(
        text.matches("The verification needs this command.").count(),
        1,
        "{text}"
    );
    assert!(text.contains("Command: git status --short"), "{text}");
    assert!(text.contains("Approve"));
    assert_eq!(app.layout.user_question_option_hits.len(), 2);
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Deny");
    assert_eq!(answer.notes, None);
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_none())
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> please decide"), "{text}");
    assert!(text.contains("> Deny"), "{text}");
}

#[test]
fn codex_session_user_input_delays_non_default_answer_and_cancels_on_stop() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "First".to_owned(),
                    description: String::new(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Second".to_owned(),
                    description: String::new(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_receiver.try_recv().is_err());
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed Codex answer")
        .deadline;
    app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(answer_receiver.try_recv().unwrap().selected_index, 1);

    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose again.".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "First".to_owned(),
                    description: String::new(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Second".to_owned(),
                    description: String::new(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_submission.is_some());
    app.stop_codex_session_turn(tab_id);
    assert!(app.pending_user_question_submission.is_none());
    assert!(answer_receiver.try_recv().is_err());
}

#[test]
fn codex_session_stop_clears_hidden_question_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.stop_codex_session_turn(tab_id);

    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(!app.saved_user_question_drafts.contains_key(&key));
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn codex_session_question_preserves_unrelated_workflow_question_draft_state() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        mpsc::unbounded_channel().0,
        "Workflow question?",
        vec![
            UserQuestionOption {
                label: "Default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );
    render_to_text(&mut app, 100, 30);
    let workflow_key = UserQuestionKey::question(task_id, "plan");
    {
        let state = app.user_question_state.as_mut().unwrap();
        assert_eq!(state.key, workflow_key);
        state.selected_option = 1;
        state.editing_notes = true;
        state.notes.text = "workflow draft".to_owned();
        state.notes.cursor = state.notes.text.len();
    }

    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );

    let state = app
        .user_question_state
        .as_ref()
        .expect("workflow question draft state is preserved");
    assert_eq!(state.key, workflow_key);
    assert_eq!(state.selected_option, 1);
    assert!(state.editing_notes);
    assert_eq!(state.notes.text, "workflow draft");
    assert_eq!(state.notes.cursor, "workflow draft".len());
}

#[test]
fn codex_session_user_input_none_of_the_above_submits_notes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "need choice").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Proceed".to_owned(),
                    description: "Use the default path.".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "None of the above".to_owned(),
                    description: "Provide custom guidance.".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom guidance".chars() {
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

    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.notes.as_deref(), Some("custom guidance"));
    // The reader appends the marker once it knows whether the question is secret.
    assert!(!render_to_text(&mut app, 100, 24).contains("custom guidance"));
}

#[test]
fn codex_session_pending_requests_use_first_line_as_heading() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Question 1/1\nFor staged rows, choose how to proceed.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Proceed".to_owned(),
                description: "Continue.".to_owned(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert!(!text.contains("Codex requested input"), "{text}");
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");

    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Approve Codex command execution?\nNeed network".to_owned(),
            options: vec![UserQuestionOption {
                label: "Approve".to_owned(),
                description: "Allow it.".to_owned(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Approve Codex command execution?"), "{text}");
    assert!(text.contains("Need network"), "{text}");
    assert!(!text.contains("Codex requested input"), "{text}");
    assert_eq!(
        text.matches("Approve Codex command execution?").count(),
        1,
        "{text}"
    );
}

#[test]
fn hidden_codex_session_request_uses_notice_until_revealed() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard_id = app.active_pane_tab_id().expect("dashboard tab");
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Hidden tab question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    app.activate_tab_by_id(dashboard_id);

    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    assert!(text.contains("Question waiting"), "{text}");
    assert!(!text.contains("Hidden tab question?"), "{text}");
    assert!(app.pending_user_question_dialog().is_none());

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(text.contains("Hidden tab question?"), "{text}");
    assert!(app.modal_dialog_notice().is_none());
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
}

#[test]
fn dismissed_codex_session_request_can_be_revealed_from_notice() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Dismissed Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Dismissed Codex question?"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 100, 24);
    assert!(!text.contains("Dismissed Codex question?"), "{text}");
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    assert!(app.pending_user_question_dialog().is_none());

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Dismissed Codex question?"), "{text}");
    assert!(app.modal_dialog_notice().is_none());
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
}

#[test]
fn visible_codex_session_request_takes_priority_over_workflow_question() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    let workflow = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "ask",
        "Workflow question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    app.recent_tasks.push(workflow);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Codex question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let text = render_to_text(&mut app, 100, 24);
    let dialog = app.pending_user_question_dialog().expect("pending dialog");

    assert_eq!(dialog.key.codex_session_identity(), Some((tab_id, 1)));
    assert_eq!(dialog.question, "Codex question?");
    assert!(text.contains("Codex question?"), "{text}");
}

#[test]
fn codex_session_turn_status_failure_surfaces_error() {
    let error = ensure_codex_session_turn_succeeded(&json!({
        "id": "turn",
        "status": "failed",
        "error": {"message": "model request failed"}
    }))
    .unwrap_err();

    assert!(format!("{error:#}").contains("model request failed"));
}
