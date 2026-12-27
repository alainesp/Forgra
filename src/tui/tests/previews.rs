use super::*;

#[test]
fn classification_artifacts_use_stored_filename_order_and_transcript_preview() {
    use crate::artifacts::{
        AuxiliaryTranscript, ClassificationFilename, TranscriptRequest, TranscriptStatus,
    };
    let (_temp, root) = temp_root();
    let (mut run, plan_path) = single_artifact_recent_task(&root, "plan", "plan.md", "Plan body");
    let execution_root = plan_path.parent().unwrap().to_path_buf();
    fs::write(
        execution_root.join("transcript.md"),
        encoded_transcript(&TranscriptEvent::agent("Plan transcript\n")),
    )
    .unwrap();
    let explain = TranscriptRequest::Explain {
        number: 1,
        request_id: uuid::Uuid::new_v4(),
    };
    fs::write(
        execution_root.join(explain.filename()),
        encoded_transcript(&TranscriptEvent::agent("Explain activity\n")),
    )
    .unwrap();
    let current = TranscriptRequest::classification(2);
    let legacy = TranscriptRequest::Classification {
        invocation: 3,
        filename: ClassificationFilename::LegacyTranscript,
    };
    fs::write(
        execution_root.join(current.filename()),
        encoded_transcript(&TranscriptEvent::agent("New classification activity\n")),
    )
    .unwrap();
    fs::write(
        execution_root.join(legacy.filename()),
        encoded_transcript(&TranscriptEvent::agent("Legacy classification activity\n")),
    )
    .unwrap();
    run.metadata.step_executions[0].transcripts = vec![
        AuxiliaryTranscript {
            request: explain,
            status: TranscriptStatus::Completed,
        },
        AuxiliaryTranscript {
            request: current,
            status: TranscriptStatus::Failed,
        },
        AuxiliaryTranscript {
            request: legacy,
            status: TranscriptStatus::Interrupted,
        },
    ];
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab = app.active_tab_id().unwrap();
    let entries = app.task_output_state_for_tab(tab).unwrap().entries;
    let files = task_output_file_labels_and_paths(&entries);
    assert_eq!(
        files
            .iter()
            .map(|(label, _)| label.as_str())
            .collect::<Vec<_>>(),
        [
            "transcript.md",
            "Explain 01",
            "classification.md (failed)",
            "classification-transcript.md (interrupted)",
            "plan.md",
        ]
    );

    let current_index = entries
        .iter()
        .position(|entry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, .. } if label == "classification.md (failed)"
            )
        })
        .unwrap();
    app.activate_task_output_index(tab, current_index);
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("New classification activity"), "{text}");
    assert!(!text.contains("forgra:transcript"), "{text}");
    assert!(text.contains("classification.md (failed)"), "{text}");

    let legacy_index = entries
        .iter()
        .position(|entry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, .. }
                    if label == "classification-transcript.md (interrupted)"
            )
        })
        .unwrap();
    app.activate_task_output_index(tab, legacy_index);
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("Legacy classification activity"), "{text}");
    assert!(!text.contains("forgra:transcript"), "{text}");

    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [160, 120, 160] {
        let _ = render_to_buffer(&mut app, width, 24);
    }
}

#[test]
fn review_minimum_completed_preview_uses_saved_threshold() {
    let (_temp, root) = temp_root();
    let mut run = reworkable_review_blocked_task(&root);
    run.metadata
        .runtime_options
        .get_or_insert_default()
        .review_minimum = crate::workflows::types::ReviewMinimum::High;
    let execution = run.metadata.latest_step_execution("review").unwrap();
    write_json(
        run.task_dir
            .join(&execution.execution_dir)
            .join("output.json"),
        &json!({"blockers":[{"impact":"medium","issue":"optional issue"}]}),
    )
    .unwrap();
    let preview = CompletionResultDialog::for_step(&run, "review", Some(execution), None);
    let mut app = test_app(root);
    app.show_step_preview(preview);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 120, 32);
        assert!(
            text.contains("✓ Review passed · Minimum High") && text.contains("optional issue"),
            "{text}"
        );
        assert_eq!(text.matches("Review passed").count(), 1, "{text}");
    }
}

#[test]
fn indexed_transcript_background_preview_rejects_stale_details_without_ui_io() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let text = encoded_transcript(&TranscriptEvent::tool_output(
        Some("acp/tool".into()),
        Some("read_file".into()),
        "saved result\n".repeat(25_000),
    ));
    fs::write(&path, &text).unwrap();
    let file = read_only_file_tab(&root, path.clone(), 0, 0);
    assert_eq!(file.transcript_max_scroll, Some(0));
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let tab = 42;
    let area = Rect::new(0, 0, 100, 20);
    let preview = |app: &mut TuiApp, width| {
        let _guard = super::super::guarded_fs::forbid_io();
        app.task_artifact_preview(tab, &path, Rect { width, ..area })
            .text
            .to_string()
    };
    assert!(preview(&mut app, 100).contains("Loading"));
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(!preview(&mut app, 90).contains("saved result"));
    let toggle = |app: &mut TuiApp, fold| {
        let _guard = super::super::guarded_fs::forbid_io();
        app.task_artifact_views
            .get_mut(&tab)
            .unwrap()
            .get_mut(&path)
            .unwrap()
            .folds
            .toggle(fold);
    };
    toggle(&mut app, FoldId::Group(0));
    assert!(preview(&mut app, 90).contains("read_file"));
    toggle(&mut app, FoldId::Call(0));
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(!preview(&mut app, 90).contains("saved result"));
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(preview(&mut app, 90).contains("saved result"));
    assert!(preview(&mut app, 70).contains("saved result"));
    assert!(rx.try_recv().is_err());
    fs::remove_file(&path).unwrap();
    toggle(&mut app, FoldId::Call(0));
    preview(&mut app, 70);
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(preview(&mut app, 70).contains("retrying"));
    fs::write(&path, text).unwrap();
    let view = app
        .task_artifact_views
        .get_mut(&tab)
        .unwrap()
        .get_mut(&path)
        .unwrap();
    view.toggle(FoldId::Call(0));
    view.toggle(FoldId::Call(0));
    preview(&mut app, 70);
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(!preview(&mut app, 70).contains("retrying"));
}

#[test]
fn task_output_preview_shows_tail_for_oversized_artifact() {
    let (_temp, root) = temp_root();
    let content = format!(
        "head marker\n{}\ntail marker\n",
        "x".repeat(FILE_SIZE_LIMIT as usize + 64)
    );
    let (run, _) = single_artifact_recent_task(&root, "large", "artifacts/large.txt", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);

    assert!(text.contains("Showing last 2.0 MB of"), "{text}");
    assert!(text.contains("tail marker"), "{text}");
    assert!(!text.contains("head marker"), "{text}");
    assert!(!text.contains("File is too large to preview"), "{text}");
    assert!(!copy.enabled);

    app.copy_selected_artifact_file(tab_id);
    assert!(
        app.error_message.as_deref().is_some_and(|message| message
            .starts_with("selected artifact file is too large")
            && message.contains("limit 2.0 MB")),
        "{:?}",
        app.error_message
    );
}

#[test]
fn task_output_preview_renders_complete_semantic_transcript_events_from_oversized_tail() {
    let (_temp, root) = temp_root();
    let event = encode_transcript_event(&TranscriptEvent::agent("tail semantic answer")).unwrap();
    let content = format!("{}\n{event}", "x".repeat(FILE_SIZE_LIMIT as usize + 64));
    let (run, _) = single_artifact_recent_task(&root, "plan", "artifacts/transcript.md", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);

    assert!(text.contains("Showing last 2.0 MB of"), "{text}");
    assert!(text.contains("tail semantic answer"), "{text}");
    assert!(!text.contains("forgra:transcript-v2"), "{text}");
    assert!(!text.contains("forgra:transcript-v3"), "{text}");
}

#[test]
fn task_output_preview_shows_readable_v3_body_tail() {
    let (_temp, root) = temp_root();
    let readable_body = format!(
        "readable head\n{}\nreadable v3 tail",
        "x".repeat(FILE_SIZE_LIMIT as usize + 64)
    );
    let readable = encode_transcript_event(&TranscriptEvent::agent(readable_body)).unwrap();
    let (run, _) =
        single_artifact_recent_task(&root, "readable", "artifacts/transcript.md", &readable);
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let text = render_to_text(&mut app, 130, 20);

    assert!(text.contains("readable v3 tail"), "{text}");
    assert!(!text.contains("forgra:transcript-v3"), "{text}");
}

#[test]
fn task_output_preview_and_copy_decode_malformed_semantic_transcripts_without_raw_records() {
    let (_temp, root) = temp_root();
    let source = format!(
        "{}<!-- forgra:transcript-v3 not-hex -->\nraw hex fragment\n<!-- /forgra:transcript -->\n{}",
        encoded_transcript(&TranscriptEvent::agent("valid preceding text\n")),
        encode_transcript_event(&TranscriptEvent::tool_call(
            "tool/request",
            Some("approval".to_owned()),
            json!({ "command": "cargo test", "risk": "low" }),
            "tool request body",
        ))
        .unwrap(),
    );
    let (mut run, path) =
        single_artifact_recent_task(&root, "mixed", "artifacts/transcript.md", &source);
    run.metadata.steps[0].artifact = None;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let preview = render_to_text(&mut app, 130, 24);
    let copied = read_copyable_artifact_text(&path).unwrap();

    assert!(preview.contains("valid preceding text"), "{preview}");
    assert!(preview.contains("Forgra omitted malformed"), "{preview}");
    assert!(!preview.contains("raw hex fragment"), "{preview}");
    assert!(!preview.contains("forgra:transcript-v3"), "{preview}");
    assert!(copied.contains("valid preceding text"), "{copied}");
    assert!(copied.contains("params:"), "{copied}");
    assert!(copied.contains("\"command\": \"cargo test\""), "{copied}");
    assert!(copied.contains("tool request body"), "{copied}");
    assert!(
        copied.contains(TRANSCRIPT_RECORD_OMISSION_WARNING),
        "{copied}"
    );
    assert!(!copied.contains("forgra:transcript"), "{copied}");
    assert!(!copied.contains("raw hex fragment"), "{copied}");
}

#[test]
fn saved_semantic_command_preview_and_replay_collapse_but_copy_expands() {
    let (_temp, root) = temp_root();
    let source = encode_transcript_event(
        &TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "first saved line\nsecond saved line",
        )
        .with_item_id(Some("cmd-saved".to_owned()))
        .with_command(Some("cargo test --all".to_owned()))
        .with_status(Some("exit 0".to_owned())),
    )
    .unwrap();
    let (mut run, path) =
        single_artifact_recent_task(&root, "saved", "artifacts/transcript.md", &source);
    run.metadata.steps[0].artifact = None;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);

    let preview = render_to_text(&mut app, 130, 24);
    let replay = String::from_utf8(task_transcript_replay_bytes(
        &run,
        &path,
        fs::metadata(&path).unwrap().len(),
    ))
    .unwrap();
    let copied = read_copyable_artifact_text(&path).unwrap();

    for collapsed in [&preview, &replay] {
        assert!(!collapsed.contains("$ cargo test --all"), "{collapsed}");
        assert!(collapsed.contains("1 command"), "{collapsed}");
        assert!(!collapsed.contains("first saved line"), "{collapsed}");
        assert!(!collapsed.contains("exit 0"), "{collapsed}");
    }
    assert!(copied.contains("first saved line"), "{copied}");
    assert!(copied.contains("second saved line"), "{copied}");
    assert!(!copied.contains("forgra:transcript"), "{copied}");
}

#[test]
fn task_output_browser_mouse_wheel_scrolls_selected_file_preview() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/implement.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_test_raw_artifact(
        &store,
        "implement",
        &format!(
            "{{\"lines\":[{}]}}\n",
            (0..80)
                .map(|index| format!("\"preview line {index}\""))
                .collect::<Vec<_>>()
                .join(",")
        ),
    );
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("task output content area");

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preview_area.x,
        preview_area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.output.selected == 2 && tab.output.transcript_scroll == 0 && tab.output.content_scroll > 0
    ));
}

#[test]
fn task_output_preview_cache_reused_for_scroll_bounds() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let visible = app.task_output_content_viewport_height(tab_id);

    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = visible + 42;

    assert_eq!(app.task_output_content_max_scroll_by_id(tab_id), 42);
}

#[test]
fn artifact_preview_window_limits_large_multiline_rendering_to_visible_rows() {
    let text = ratatui::text::Text::from(
        (0..200)
            .map(|index| ratatui::text::Line::from(format!("artifact line {index:03}")))
            .collect::<Vec<_>>(),
    );

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 80);
    let window = artifact_preview_viewport_text(&wrapped, 50, 5);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 7);
    assert_eq!(lines.first().map(String::as_str), Some("artifact line 050"));
    assert_eq!(lines.last().map(String::as_str), Some("artifact line 056"));
    assert!(!lines.iter().any(|line| line == "artifact line 049"));
    assert!(!lines.iter().any(|line| line == "artifact line 057"));
}

#[test]
fn task_output_preview_scroll_changes_window_without_rebuilding_cache() {
    let (_temp, root) = temp_root();
    let content = (0..120)
        .map(|index| format!("scroll line {index:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.txt", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let first = render_to_text(&mut app, 130, 18);
    assert!(first.contains("scroll line 000"), "{first}");
    let tab_id = app.active_pane_tab_id().unwrap();
    let key_before = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = 777;

    app.scroll_task_output_content_by_id(tab_id, 1, 20);
    let scrolled = render_to_text(&mut app, 130, 18);

    assert!(scrolled.contains("scroll line 020"), "{scrolled}");
    assert!(!scrolled.contains("scroll line 000"), "{scrolled}");
    let cache = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache");
    assert_eq!(cache.key, key_before);
    assert_eq!(cache.line_count, 777);
}

#[test]
fn artifact_preview_window_wraps_long_single_lines() {
    let long_line = format!("{}TAIL", "x".repeat(100));
    let text = ratatui::text::Text::from(long_line);

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 20);
    let window = artifact_preview_viewport_text(&wrapped, 0, 4);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 6);
    assert!(
        lines
            .iter()
            .all(|line| UnicodeWidthStr::width(line.as_str()) <= 20)
    );
    assert_eq!(lines[0], "x".repeat(20));
    assert_eq!(lines[5], "TAIL");
}

#[test]
fn artifact_preview_window_scrolls_by_wrapped_visual_rows() {
    let text = ratatui::text::Text::from(vec![
        ratatui::text::Line::from("alpha beta gamma delta"),
        ratatui::text::Line::from("second line"),
    ]);

    let (wrapped, _) = wrap_artifact_preview(&text, &[], &[], 12);
    let window = artifact_preview_viewport_text(&wrapped, 1, 2);
    let lines = text_line_strings(&window);

    assert_eq!(lines.first().map(String::as_str), Some("gamma delta"));
    assert_eq!(lines.get(1).map(String::as_str), Some("second line"));
}

#[test]
fn task_output_preview_cache_invalidates_when_artifact_file_changes() {
    let (_temp, root) = temp_root();
    let (run, artifact_path) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let key_before = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    let visible = app.task_output_content_viewport_height(tab_id);
    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = visible + 100;

    fs::write(
        &artifact_path,
        "{\"items\":[\"changed\",\"with\",\"more\",\"content\"]}\n",
    )
    .unwrap();

    assert_ne!(app.task_output_content_max_scroll_by_id(tab_id), 100);
    let key_after = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    assert_ne!(key_before, key_after);
    assert!(render_to_text(&mut app, 130, 18).contains("changed"));
}

#[test]
fn task_output_markdown_preview_cache_invalidates_when_width_changes() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "plan",
        "artifacts/plan.md",
        "# Plan\n\nA long markdown line that should wrap differently when the pane width changes.\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let wide_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("wide preview cache")
        .key
        .clone();

    render_to_text(&mut app, 70, 18);
    let narrow_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("narrow preview cache")
        .key
        .clone();

    assert_ne!(
        wide_key.markdown_options.max_width,
        narrow_key.markdown_options.max_width
    );
    assert_ne!(wide_key, narrow_key);
}

#[test]
fn task_output_plain_preview_cache_invalidates_when_width_changes() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.txt",
        "A long plain artifact line that wraps differently as the pane changes width.\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let wide_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("wide preview cache")
        .key
        .clone();

    render_to_text(&mut app, 70, 18);
    let narrow_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("narrow preview cache")
        .key
        .clone();

    assert_ne!(wide_key.preview_width, narrow_key.preview_width);
    assert_ne!(wide_key, narrow_key);
}

#[test]
fn task_output_plain_preview_sanitizes_terminal_controls() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.txt",
        "visible \x1b[1;40Htext^[[2K\x1b[?2004h\x07\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);

    assert!(text.contains("visible text"), "{text}");
    assert!(!text.contains("40H"), "{text}");
    assert!(!text.contains("?2004h"), "{text}");
    assert!(!text.contains("2K"), "{text}");
    assert!(!text.contains('\x1b'), "{text}");
}

#[test]
fn antigravity_chat_previews_role_overrides_and_resumes_with_the_session_selection() {
    let (_temp, root) = temp_root();
    write_forgra_config(
        &root,
        r#"{
        "harness_profiles":{"chat":{"harness":"agy","model":"Gemini 3.5 Flash","effort":"Medium","approval_policy":"full_access"}},
        "roles":{"implement":"chat"}
    }"#,
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer
        .targets
        .entry(InteractiveHarness::Antigravity)
        .or_default()
        .effort = Some("Low".into());
    let options = app
        .interactive_harness_options(InteractiveHarness::Antigravity, InteractivePreset::Default);
    assert_eq!(options.model.as_deref(), Some("Gemini Helium"));
    assert_eq!(options.effort.as_deref(), Some("Low"));
    assert!(render_to_text(&mut app, 160, 30).contains("Helium / Low"));

    let mut session = codex_session_stub("Reopened ACP chat");
    session.harness = InteractiveHarness::Antigravity;
    session.cwd = root.clone();
    session.acp_settings = Some(crate::acp::Session {
        provider: Some(HarnessKind::Antigravity),
        completed_compaction_ids: Default::default(),
        last_session_usd: None,
        opencode_context: None,
        session_id: "s".into(),
        cwd: root,
        commands: serde_json::Value::Null,
        images: None,
        copilot: None,
        writable_agent: None,
        config: json!([
            {"id":"model","currentValue":"other","options":[{"value":"other","name":"Another model"},{"value":"gemini-4-argon","name":"Gemini 4 Argon"}]},
            {"id":"thought_level","currentValue":"xhigh","options":[{"value":"xhigh","name":"Extra"}]}
        ]),
    });
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    attach_codex_session_record_for_tab(&mut app, tab_id, "Another model");
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    assert!(render_to_text(&mut app, 160, 30).contains("Another model / XHigh"));
    app.composer.set_prompt("continue".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let tab = app.codex_session_tab_mut_by_id(tab_id).unwrap();
    let followup = tab
        .queued_turns
        .pop_front()
        .unwrap()
        .options
        .harness_options;
    assert_eq!(followup.approval_policy, Some(ApprovalPolicy::FullAccess));
    assert_eq!((followup.model, followup.effort), (None, None));

    app.model_catalog.harnesses.insert(HarnessKind::Antigravity,
        crate::harness_catalog::parse_antigravity_models("gemini-4-argon-medium\tGemini 4 Argon (Medium)\ngemini-4-argon-low\tGemini 4 Argon (Low)").unwrap());
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.popover = Some(ComposerPopover::Model {
        value: String::new(),
        open_effort_after_selection: false,
        selected_preset: Some(2),
    });
    app.handle_composer_popover_key(enter);
    assert!(render_to_text(&mut app, 160, 30).contains("Argon / Medium"));
    app.composer.focus = ComposerFocus::Effort;
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    let text = render_to_text(&mut app, 160, 30);
    assert!(
        text.contains("Automatic") && text.contains("Medium") && text.contains("Low"),
        "{text}"
    );
    assert!(!text.contains("Extra"), "{text}");
    app.handle_composer_popover_key(enter);
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.set_prompt("use argon".into());
    app.handle_key(enter, &app_tx, &log_tx).unwrap();
    let followup = app
        .codex_session_tab_mut_by_id(tab_id)
        .unwrap()
        .queued_turns
        .pop_front()
        .unwrap()
        .options
        .harness_options;
    assert_eq!(followup.model.as_deref(), Some("Gemini 4 Argon"));
    assert_eq!(followup.effort.as_deref(), Some("Medium"));
}

#[test]
fn explorer_enter_opens_markdown_file_tab_in_preview_mode() {
    let (_temp, root) = temp_root();
    let file = root.join("README.md");
    fs::write(&file, "# Alpha\n\nBeta\n").unwrap();
    let mut app = test_app(root);
    app.explorer.selected = app
        .explorer
        .rows
        .iter()
        .position(|row| row.path == file)
        .unwrap();

    app.handle_explorer_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(tab)) if tab.path == file && tab.view_mode == FileViewMode::Preview
    ));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Alpha"));
    assert!(!text.contains("# Alpha"));
    assert!(text.contains("Beta"));
    assert!(!text.contains("1 # Alpha"));
}

#[test]
fn file_tab_v_toggles_markdown_preview_per_tab_without_persisting_state() {
    let (_temp, root) = temp_root();
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "# First\n\nbody\n").unwrap();
    fs::write(&second, "# Second\n\nbody\n").unwrap();
    let mut app = test_app(root.clone());

    app.open_file_tab(first.clone());
    app.open_file_tab(second.clone());
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(
        file_tab_view_mode(&app, &first),
        Some(FileViewMode::Preview)
    );
    assert_eq!(
        file_tab_view_mode(&app, &second),
        Some(FileViewMode::Source)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("1 # Second"));

    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

    assert_eq!(
        file_tab_view_mode(&app, &second),
        Some(FileViewMode::Preview)
    );
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Second"));
    assert!(!text.contains("# Second"));
    assert!(!text.contains("1 # Second"));
    assert!(!tui_state_path(&root).exists());
}

#[test]
fn markdown_mermaid_preview_renders_diagram_on_open() {
    let (_temp, root) = temp_root();
    let file = root.join("diagram.md");
    fs::write(
        &file,
        "# Diagram\n\n```mermaid\ngraph LR\n  A[Build] --> B[Test]\n```\n",
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());

    assert_eq!(file_tab_view_mode(&app, &file), Some(FileViewMode::Preview));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Build"));
    assert!(text.contains("Test"));
    assert!(text.contains("┌"));
    assert!(text.contains("▸"));
    assert!(!text.contains("graph LR"));
    assert!(!text.contains("A[Build] --> B[Test]"));
}

#[test]
fn markdown_preview_cache_rebuilds_for_pane_width_and_clamps_scroll() {
    let (_temp, root) = temp_root();
    let file = root.join("wide.md");
    fs::write(
        &file,
        concat!(
            "# Diagram\n\n",
            "```mermaid\n",
            "graph LR\n",
            "A[A very long source label that should wrap under a small pane] --> ",
            "B[Another very long target label for wrapping]\n",
            "```\n",
        ),
    )
    .unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    render_to_text(&mut app, 60, 20);
    let (narrow_width, narrow_lines) = file_tab_markdown_cache_info(&app, &file).unwrap();
    set_file_tab_scroll(&mut app, &file, narrow_lines.saturating_sub(1));

    render_to_text(&mut app, 140, 20);
    let (wide_width, wide_lines) = file_tab_markdown_cache_info(&app, &file).unwrap();

    assert!(wide_width > narrow_width);
    assert!(
        wide_lines < narrow_lines,
        "expected wider Mermaid render to use fewer lines: narrow={narrow_lines}, wide={wide_lines}"
    );
    assert_eq!(
        file_tab_scroll(&app, &file),
        Some(wide_lines.saturating_sub(1))
    );
}

#[test]
fn preview_tab_directory_conflict_and_folder_picker() {
    let (_temp, root) = temp_root();
    let dir = root.join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("child"), "text").unwrap();
    let path = root.join("keep.txt");
    fs::write(&path, "text").unwrap();
    let mut app = test_app(root);
    app.open_file_with_mode(path, TabOpenMode::Preview);
    let id = app.active_tab_id().unwrap();
    app.reveal_side_panel(SidePanel::Explorer);
    render_to_text(&mut app, 140, 30);
    let x = app.layout.side_panel.unwrap().x + 2;
    let row = app
        .layout
        .explorer_row_hits
        .iter()
        .find(|hit| app.explorer.rows[hit.index].path == dir)
        .unwrap();
    let click = mouse(MouseEventKind::Down(MouseButton::Left), x, row.y);
    app.handle_mouse_event(click);
    assert!(!app.explorer.selected_row().unwrap().expanded);
    app.handle_mouse_event(click);
    assert!(app.explorer.selected_row().unwrap().expanded);
    assert_eq!(app.active_tab_id(), Some(id));

    app.reveal_side_panel(SidePanel::Git);
    app.publish_git_status(parse_git_status_porcelain_z(
        b"## main\0UU conflict.txt\0?? folder/\0",
    ));
    render_to_text(&mut app, 140, 30);
    for path in ["conflict.txt", "folder/"] {
        let y = app
            .layout
            .git_row_hits
            .iter()
            .find(|hit| {
                app.git_rows()[hit.index]
                    .entry()
                    .is_some_and(|entry| entry.path == path)
            })
            .unwrap()
            .y;
        let click = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        app.handle_mouse_event(click);
        assert_eq!(app.active_tab_id(), Some(id));
        assert!(app.git_view.menu.is_none());
        app.handle_mouse_event(click);
        if path == "conflict.txt" {
            assert!(app.git_view.menu.take().is_some());
        } else {
            assert!(matches!(
                active_tab_kind(&app),
                Some(MainTabKind::GitDiff(_))
            ));
            assert!(!app.active_pane_tab().unwrap().preview);
        }
        assert!(app.tab_by_id(id).unwrap().preview);
    }
}

#[test]
fn preview_tab_pane_local_replacement_and_moves() {
    let (_temp, root) = temp_root();
    let a = root.join("a");
    let b = root.join("b");
    let c = root.join("c");
    for path in [&a, &b, &c] {
        fs::write(path, "text").unwrap();
    }
    let mut app = test_app(root.clone());
    let left = app.active_pane_id;
    app.open_file_with_mode(a.clone(), TabOpenMode::Preview);
    let first = app.active_tab_id().unwrap();
    app.open_file_tab(b.clone());
    let permanent = app.active_tab_id().unwrap();
    app.open_file_with_mode(c.clone(), TabOpenMode::Preview);
    let second = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(first).is_none());
    assert_eq!(app.pane_tree.tab_index_in_pane(left, second), Some(1));
    app.open_file_with_mode(root.join("missing"), TabOpenMode::Preview);
    assert_eq!(app.active_tab_id(), Some(second));
    app.open_file_with_mode(b.clone(), TabOpenMode::Preview);
    assert_eq!(app.active_tab_id(), Some(permanent));
    assert!(app.tab_by_id(second).unwrap().preview);
    render_to_text(&mut app, 220, 40);
    app.split_active_pane_right();
    let right = app.active_pane_id;
    assert_ne!(left, right);
    app.open_file_with_mode(a.clone(), TabOpenMode::Preview);
    let third = app.active_tab_id().unwrap();
    assert!(app.tab_by_id(second).unwrap().preview);
    app.move_tab_to_pane(third, right, Some(0));
    assert!(!app.tab_by_id(third).unwrap().preview);
    app.open_file_with_mode(c.clone(), TabOpenMode::Preview);
    let fourth = app.active_tab_id().unwrap();
    app.move_tab_to_pane(fourth, left, None);
    assert!(!app.tab_by_id(fourth).unwrap().preview);
    assert!(app.tab_by_id(second).unwrap().preview);
    app.activate_tab_by_id(second);
    render_to_text(&mut app, 220, 40);
    app.split_active_pane_right();
    assert!(!app.tab_by_id(second).unwrap().preview);
    app.open_file_with_mode(a.clone(), TabOpenMode::Preview);
    let last = app.active_tab_id().unwrap();
    app.open_file_tab(a);
    assert_eq!(app.active_tab_id(), Some(last));
    assert!(!app.tab_by_id(last).unwrap().preview);
}

#[test]
fn markdown_preview_terminal_palette_and_invalidation() {
    let (_temp, root) = temp_root();
    let file = root.join("doc.md");
    fs::write(&file,"# Chapter\n\n- [x] Done\n\n> [!NOTE]\n> **Unicode** 界\n\n```unknown-forgra-lang\n  literal\n```").unwrap();
    let mut app = test_app(root);
    app.open_file_tab(file);
    let _guard = super::super::guarded_fs::forbid_io();
    for palette in [
        ThemePalette::default(),
        ThemePalette::dark(),
        ThemePalette::light(),
        ThemePalette::high_contrast(),
    ] {
        app.palette = palette;
        for icons in [IconMode::Unicode, IconMode::Ascii] {
            app.icon_mode = icons;
            for width in [92, 92, 56] {
                let buf = render_to_buffer(&mut app, width, 24);
                let (fg, mods) = buffer_fragment_style(&buf, "Chapter", "Chapter");
                assert_eq!(fg, palette.document().accent);
                assert!(mods.contains(Modifier::BOLD | Modifier::UNDERLINED));
                assert!(buffer_to_text(&buf).contains(if icons == IconMode::Ascii {
                    "[x] Done"
                } else {
                    "☑ Done"
                }));
            }
        }
    }
}

#[test]
fn preview_limit_working_staged_history_and_copy() {
    assert_eq!(FILE_SIZE_LIMIT, 2_097_152);
    for size in [262_145, 2_097_152, 2_097_153] {
        let (_temp, root) = temp_git_root();
        let path = root.join("tracked.txt");
        fs::write(&path, vec![b'x'; size]).unwrap();
        let accepted = size <= 2_097_152;
        assert_eq!(
            matches!(load_file_content(&path), FileContent::Large(_)),
            accepted
        );
        assert_eq!(
            read_copyable_artifact_text(&path)
                .map(|text| text.len())
                .ok(),
            accepted.then_some(size)
        );
        let check = |content: GitDiffContent| match content {
            GitDiffContent::Diff(doc) => assert!(accepted && doc.large),
            GitDiffContent::TooLarge(bytes) => assert!(!accepted && bytes == size as u64),
            _ => panic!("unexpected diff"),
        };
        for status in [GitFileStatus::Unstaged, GitFileStatus::Staged] {
            if status == GitFileStatus::Staged {
                crate::git::run_git_status_at(&root, ["add", "tracked.txt"]).unwrap();
            }
            check(load_git_diff_content(
                &root,
                &GitChangeEntry::new(status, "tracked.txt"),
            ));
        }
        commit_all(&root, "large");
        let sha = crate::git::run_git_at(&root, ["rev-parse", "HEAD"]).unwrap();
        let file = load_git_commit_files(&root, sha.trim(), "large")
            .unwrap()
            .remove(0);
        check(load_git_diff_target_content(
            &root,
            &GitDiffTarget::CommitFile(Box::new(file)),
        ));
        fs::write(&path, "small").unwrap();
        check(load_git_diff_content(
            &root,
            &GitChangeEntry::new(GitFileStatus::Unstaged, "tracked.txt"),
        ));
    }
}

#[test]
fn large_preview_source_remembers_end_and_scroll_without_io() {
    let (_temp, root) = temp_root();
    let path = root.join("many.txt");
    fs::write(&path, format!("{}secondlast\nlast", "abc\n".repeat(66_000))).unwrap();
    let mut app = test_app(root);
    app.open_file_tab(path.clone());
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 110, 22).contains("Loading preview"));
    for code in [KeyCode::Home, KeyCode::End, KeyCode::Up] {
        app.handle_file_tab_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    assert!(finish_large_preview(&mut app, 110).contains("secondlast"));
    assert_eq!(file_tab_scroll(&app, &path), Some(66_000));
    assert!(render_to_text(&mut app, 110, 22).contains("secondlast"));
}

#[test]
fn large_preview_link_targets_are_resolved_by_layout() {
    let (_temp, root) = temp_root();
    let index = root.join("index.md");
    fs::write(
        &index,
        "[Jump](guide.md#repeat-1) [Missing](guide.md#missing) [First](rows.txt#L1) [Next](rows.txt:2)",
    )
    .unwrap();
    fs::write(
        root.join("guide.md"),
        format!(
            "# Repeat\n\n{}# Repeat\n\nDestination",
            "body text for layout\n\n".repeat(12_000)
        ),
    )
    .unwrap();
    fs::write(
        root.join("rows.txt"),
        format!(
            "First marker\nNext marker\n{}",
            "source line\n".repeat(22_000)
        ),
    )
    .unwrap();
    let mut app = test_app(root);
    app.open_file_tab(index);
    for (label, expected) in [
        ("Jump", "Destination"),
        ("Missing", "Heading unavailable"),
        ("First", "First marker"),
        ("Next", "Next marker"),
    ] {
        let buffer = render_to_buffer(&mut app, 120, 22);
        let (x, y) = text_position(&buffer, label).unwrap();
        assert!(app.activate_document_link(x, y));
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        if label == "Jump" {
            assert!(
                matches!(active_tab_kind(&app), Some(MainTabKind::File(file))
                if matches!(&file.layout.target, Some(FileTarget::Heading(s)) if s == "repeat-1"))
            );
        }
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let text = finish_large_preview(&mut app, 120);
            assert!(text.contains(expected), "{text}");
            if label == "Next" {
                assert!(!text.contains("First marker"));
            }
        }
        app.close_active_tab();
    }
}

#[test]
fn large_preview_diff_layout_and_refresh_failure_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut document = synthetic_diff_document(&["old"], &["new", "endmarker"]);
    document.large = true;
    app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(document)));
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 130, 22).contains("Loading preview"));
    app.handle_git_diff_tab_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    app.palette = ThemePalette::light();
    assert!(finish_large_preview(&mut app, 95).contains("endmarker"));
    let tab = app.active_tab_id().unwrap();
    let diff = app.git_diff_tab_mut(tab).unwrap();
    let failed = GitDiffTab::new(
        diff.target.clone(),
        GitDiffContent::Unreadable("gone".into()),
    );
    apply_reloaded_git_diff_tab(diff, failed);
    let text = render_to_text(&mut app, 95, 22);
    assert!(
        text.contains("Refresh failed") && text.contains("endmarker"),
        "{text}"
    );
}

#[test]
fn large_preview_transcript_file_keeps_wheel_keys_and_evicted_position() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(&path, "saved transcript line\n\n".repeat(12_000)).unwrap();
    let mut file = read_only_file_tab(&root, path.clone(), 0, 0);
    file.transcript_max_scroll = Some(0);
    let mut app = test_app(root);
    let tab = app.push_tab(MainTabKind::File(file));
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 110, 22);
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    loop {
        let message = rx.blocking_recv().unwrap();
        let loaded = matches!(message, TuiMessage::TranscriptLoaded(..));
        app.handle_tui_message(message);
        if loaded {
            break;
        }
    }
    assert!(render_to_text(&mut app, 110, 22).contains("Loading preview"));
    let area = app
        .layout
        .pane_hits
        .iter()
        .find(|p| p.tab_id == Some(tab))
        .unwrap()
        .content;
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, area.x + 1, area.y + 1));
    finish_large_preview(&mut app, 110);
    let max = app.task_artifact_preview_cache[&tab].line_count - usize::from(area.height - 2);
    assert_eq!(file_tab_scroll(&app, &path), Some(max - 4));
    app.task_artifact_preview_cache.remove(&tab);
    render_to_text(&mut app, 110, 22);
    assert!(app.layouts_loading());
    assert_eq!(file_tab_scroll(&app, &path), Some(max - 4));
    finish_large_preview(&mut app, 110);
    assert_eq!(file_tab_scroll(&app, &path), Some(max - 4));
    render_to_text(&mut app, 125, 22);
    app.handle_file_tab_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    finish_large_preview(&mut app, 125);
    assert_eq!(file_tab_scroll(&app, &path), Some(usize::MAX));
}

#[test]
fn large_preview_transcript_file_uses_transcript_scroll_range() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(&path, "transcript\n".repeat(25_000)).unwrap();
    let mut file = read_only_file_tab(&root, path.clone(), 0, 0);
    assert!(matches!(file.content, FileContent::Large(_)));
    file.transcript_max_scroll = Some(200);
    let mut app = test_app(root);
    app.push_tab(MainTabKind::File(file));
    let _guard = super::super::guarded_fs::forbid_io();
    for (key, expected) in [
        (KeyCode::End, usize::MAX),
        (KeyCode::Up, 199),
        (KeyCode::Home, 0),
        (KeyCode::Down, 1),
    ] {
        app.handle_file_tab_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(file_tab_scroll(&app, &path), Some(expected));
    }
}

#[test]
fn large_preview_diff_reflow_keeps_hunk_and_mouse_selection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut document = synthetic_diff_document(&["a", "b", "c"], &["x", "b", "y"]);
    document.large = true;
    let tab = app.push_tab(MainTabKind::GitDiff(synthetic_diff_tab(document)));
    let _guard = super::super::guarded_fs::forbid_io();
    finish_large_preview(&mut app, 140);
    render_to_text(&mut app, 150, 22);
    assert!(app.layouts_loading());
    app.navigate_git_diff_tab_hunk(tab, 1);
    finish_large_preview(&mut app, 150);
    assert_eq!(app.git_diff_tab_mut(tab).unwrap().hunk_index, Some(1));
    app.palette = ThemePalette::light();
    render_to_text(&mut app, 150, 22);
    assert!(app.layouts_loading());
    app.select_git_diff_tab_row(tab, 1);
    finish_large_preview(&mut app, 150);
    assert_eq!(app.git_diff_tab_mut(tab).unwrap().cursor, 1);
}

#[test]
fn large_preview_deferred_transcript_navigation_and_replay_without_io() {
    for terminal in [false, true] {
        let (_temp, root) = temp_root();
        let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
        let task = run.metadata.id;
        let prefix = if terminal { "\x1b[2K" } else { "" };
        let body = format!(
            "{prefix}{}last row",
            "preview transcript row\r\n".repeat(11_000)
        );
        write_test_execution_transcript(&store, "plan", &body);
        let mut app = test_app(root);
        app.recent_tasks = vec![run];
        app.open_dashboard_task_step_output_tab(task, "plan");
        let tab = app.active_tab_id().unwrap();
        app.set_task_output_focus(tab, TaskOutputFocus::Content);
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(tx);
        let key = |app: &mut TuiApp, code| {
            app.handle_task_output_key(tab, KeyEvent::new(code, KeyModifiers::NONE));
        };
        let mut publish = |app: &mut TuiApp| loop {
            let message = rx.blocking_recv().unwrap();
            let loaded = matches!(message, TuiMessage::TranscriptLoaded(..));
            app.handle_tui_message(message);
            if loaded {
                break;
            }
            render_to_text(app, 130, 22);
        };
        let guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 130, 22);
        publish(&mut app);
        assert!(render_to_text(&mut app, 130, 22).contains("Loading preview"));
        if terminal {
            key(&mut app, KeyCode::Home);
            key(&mut app, KeyCode::End);
        }
        key(&mut app, KeyCode::Up);
        app.task_dashboard_projection
            .publish_now(Default::default());
        render_to_text(&mut app, 130, 22);
        publish(&mut app);
        finish_large_preview(&mut app, 130);
        if terminal {
            assert_eq!(active_task_tab_scroll(&app), Some(1));
            render_to_text(&mut app, 120, 22);
            assert!(app.layouts_loading());
            finish_large_preview(&mut app, 120);
            key(&mut app, KeyCode::End);
            assert!(render_to_text(&mut app, 120, 22).contains("last row"));
            assert_eq!(active_task_tab_scroll(&app), Some(0));
        } else {
            let max = app.task_artifact_preview_cache[&tab].line_count
                - app.task_output_content_viewport_height(tab);
            assert_eq!(active_task_output_scroll(&app), Some(max - 1));
            render_to_text(&mut app, 115, 22);
            assert!(app.layouts_loading());
            app.scroll_to_document_row(tab, 257);
            key(&mut app, KeyCode::Down);
            finish_large_preview(&mut app, 115);
            assert_eq!(active_task_output_scroll(&app), Some(258));
            render_to_text(&mut app, 120, 22);
            key(&mut app, KeyCode::End);
            finish_large_preview(&mut app, 120);
            drop(guard);
            write_test_execution_transcript(&store, "plan", &(body + "\r\nadded output"));
            let _guard = super::super::guarded_fs::forbid_io();
            app.task_dashboard_projection
                .publish_now(Default::default());
            render_to_text(&mut app, 130, 22);
            publish(&mut app);
            assert!(finish_large_preview(&mut app, 130).contains("added output"));
        }
    }
}

#[test]
fn large_preview_artifact_switch_waits_for_previous_worker() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(&root, 1, vec![]);
    store.write_prompt("implement", "prompt").unwrap();
    write_test_execution_transcript(&store, "implement", "transcript");
    let task = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task);
    let tab = app.active_tab_id().unwrap();
    render_to_text(&mut app, 120, 22);
    let state = app.task_output_state_for_tab(tab).unwrap();
    assert!(state.entries.len() > 1);
    let selected = state.selected_output;
    let cache = app.task_artifact_preview_cache.remove(&tab).unwrap();
    let (started, running) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let job = app.artifact_jobs.entry(tab).or_default();
    job.request(cache.key.clone(), move || {
        started.send(()).unwrap();
        wait.recv().unwrap();
        (cache, Default::default())
    });
    running.recv().unwrap();
    app.move_task_output_selection(tab, if selected == 0 { 1 } else { -1 });
    assert_ne!(
        app.task_output_state_for_tab(tab).unwrap().selected_output,
        selected
    );
    assert!(app.artifact_jobs[&tab].busy());
    assert!(!app.artifact_jobs[&tab].loading);
    render_to_text(&mut app, 120, 22);
    assert!(app.artifact_jobs[&tab].busy());
    release.send(()).unwrap();
}

#[test]
fn large_preview_artifact_worker_and_refresh_failure_without_io() {
    let (_temp, root) = temp_root();
    let path = root.join("large.txt");
    fs::write(&path, "large artifact row\n".repeat(15000)).unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let area = Rect::new(0, 0, 100, 20);
    let _guard = super::super::guarded_fs::forbid_io();
    app.task_artifact_preview(1, &path, area);
    let TuiMessage::TranscriptLoaded(request, tab, loaded, result) = rx.blocking_recv().unwrap()
    else {
        panic!()
    };
    app.publish_transcript(request, tab, loaded, *result);
    app.task_artifact_preview(1, &path, area);
    assert!(app.artifact_jobs[&1].loading);
    let start = std::time::Instant::now();
    while app.artifact_jobs[&1].loading {
        assert!(start.elapsed().as_secs() < 30);
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.task_artifact_preview(1, &path, area);
    }
    let count = app.task_artifact_preview(1, &path, area).line_count;
    assert!(count >= 15000);
    let key = app.task_artifact_preview_cache[&1].key.clone();
    app.task_dashboard_projection
        .publish_now(Default::default());
    app.task_artifact_preview(1, &path, area);
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert_eq!(app.task_artifact_preview(1, &path, area).key, key);
    assert!(!app.artifact_jobs[&1].loading);
    let request = uuid::Uuid::new_v4();
    app.task_artifact_views
        .get_mut(&1)
        .unwrap()
        .get_mut(&path)
        .unwrap()
        .request = Some(request);
    app.publish_transcript(request, 1, path.clone(), Err("failed refresh".into()));
    assert_eq!(app.task_artifact_preview(1, &path, area).line_count, count);
    assert_eq!(app.error_message.as_deref(), Some("failed refresh"));
}

#[test]
fn workflow_transcript_dashboard_holds_navigation_until_windows_publish() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    let task = run.metadata.id;
    let path = store.transcript_artifact_path("plan");
    let body = (0..1600)
        .map(|i| {
            encoded_transcript(
                &TranscriptEvent::tool_output(
                    Some("acp/tool".into()),
                    Some(format!("entry-{i:04}")),
                    format!("body-{i}"),
                )
                .with_item_id(Some(i.to_string())),
            )
        })
        .collect::<String>();
    write_test_execution_transcript(&store, "plan", &body);
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_dashboard_task_step_output_tab(task, "plan");
    let tab = app.active_tab_id().unwrap();
    app.set_task_output_focus(tab, TaskOutputFocus::Content);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    let render = |app: &mut TuiApp| render_to_text(app, 130, 24);
    let mut publish = |app: &mut TuiApp| loop {
        let message = rx.blocking_recv().unwrap();
        let loaded = matches!(message, TuiMessage::TranscriptLoaded(..));
        app.handle_tui_message(message);
        let text = render(app);
        if loaded {
            break text;
        }
    };
    render(&mut app);
    let first = publish(&mut app);
    assert!(first.contains("1600 other tools"), "{first}");
    app.scroll_task_output_content_by_id(tab, -1, 3);
    render(&mut app);
    assert!(app.task_artifact_views[&tab][&path].folds.anchor.is_none());
    app.toggle_transcript_fold(tab, FoldId::Group(0));
    render(&mut app);
    assert!(app.task_artifact_views[&tab][&path].request.is_some());
    for (dir, amount) in [(1, 650), (1, 450), (-1, 100)] {
        app.scroll_task_output_content_by_id(tab, dir, amount);
        assert!(render(&mut app).contains("1600 other tools"));
    }
    let mut text = publish(&mut app);
    for _ in 0..8 {
        if app.task_artifact_views[&tab][&path].request.is_none() {
            break;
        }
        text = publish(&mut app);
    }
    assert!(text.contains("entry-0999"), "{text}");
    assert!(!text.contains("entry-0998"));
    app.scroll_task_output_content_by_id(tab, -1, 700);
    text = render(&mut app);
    for _ in 0..8 {
        if app.task_artifact_views[&tab][&path].request.is_none() {
            break;
        }
        text = publish(&mut app);
    }
    assert!(text.contains("entry-0299"), "{text}");
    assert!(!text.contains("entry-0298"));
    for (key, needle) in [(KeyCode::End, "entry-1599"), (KeyCode::Home, "entry-0000")] {
        let previous = text.lines().find(|line| line.contains("entry-")).unwrap();
        app.handle_task_output_key(tab, KeyEvent::new(key, KeyModifiers::NONE));
        let pending = render(&mut app);
        assert_eq!(
            pending.lines().find(|line| line.contains("entry-")),
            Some(previous)
        );
        assert!(app.task_artifact_views[&tab][&path].request.is_some());
        text = publish(&mut app);
        assert!(text.contains(needle), "{text}");
    }
}
