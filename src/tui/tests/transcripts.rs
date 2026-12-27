use super::*;

#[test]
fn interactive_session_card_opens_live_tab_or_persisted_transcript() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    let mut live_record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Live Antigravity session".to_owned(),
        root.clone(),
        Some(interactive_transcript_dir(&root).join("live.log")),
        Vec::new(),
        Vec::new(),
        0,
    );
    let mut live_tab = codex_session_stub("Live Antigravity session");
    live_tab.harness = InteractiveHarness::Antigravity;
    live_tab.session_id = live_record.id;
    let live_tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(live_tab)));
    live_record.live_tab_id = Some(live_tab_id);
    app.add_interactive_session(live_record.clone()).unwrap();
    app.open_core_tab(MainView::Dashboard);

    app.open_interactive_session_card(live_record.id);
    assert_eq!(app.active_tab_id(), Some(live_tab_id));

    let transcript = interactive_transcript_dir(&root).join("completed.log");
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, "completed transcript").unwrap();
    let mut completed_record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Completed Codex session".to_owned(),
        root.clone(),
        Some(transcript.clone()),
        Vec::new(),
        Vec::new(),
        0,
    );
    completed_record.live_tab_id = None;
    completed_record.mark_terminal(InteractiveSessionStatus::Completed);
    app.add_interactive_session(completed_record.clone())
        .unwrap();
    app.open_core_tab(MainView::Dashboard);

    app.open_interactive_session_card(completed_record.id);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file)) if file.path == transcript
    ));

    let path = interactive_transcript_dir(&root).join("saved.md");
    let snapshot = |body: &str| {
        encode_transcript_event(
            &TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), body)
                .with_item_id(Some("read".into()))
                .with_status(Some("completed".into())),
        )
        .unwrap()
    };
    fs::write(
        &path,
        snapshot("partial")
            + &snapshot("complete snapshot")
            + &encode_transcript_event(&TranscriptEvent::context_compaction()).unwrap(),
    )
    .unwrap();
    app.interactive_sessions
        .iter_mut()
        .find(|r| r.id == completed_record.id)
        .unwrap()
        .transcript_path = Some(path);
    app.open_interactive_session_card(completed_record.id);
    app.icon_mode = IconMode::Unicode;
    let _guard = super::super::guarded_fs::forbid_io();
    let compact = render_to_text(&mut app, 120, 32);
    assert!(compact.contains("─ Context compacted ─"), "{compact}");
    assert!(render_to_text(&mut app, 120, 32).contains("─ Context compacted ─"));
    assert!(
        compact.contains("1 read") && !compact.contains("complete snapshot"),
        "{compact}"
    );
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    render_to_text(&mut app, 120, 32);
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    app.handle_file_tab_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
    let expanded = render_to_text(&mut app, 120, 32);
    assert!(
        expanded.contains("complete snapshot") && !expanded.contains("partial"),
        "{expanded}"
    );
}

#[test]
fn transcript_usage_is_partitioned_by_execution_request_and_destination() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let mut step = dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    );
    let mut transcripts = Vec::new();
    for number in 1..=2 {
        let mut record = super::super::explain::sample_usage(1, now);
        record.usage.tokens_written = 100 * u64::from(number);
        transcripts.push(AuxiliaryTranscript {
            request: TranscriptRequest::Explain {
                number,
                request_id: record.request_id,
            },
            status: if number == 1 {
                TranscriptStatus::Cancelled
            } else {
                TranscriptStatus::Running
            },
        });
        step.explanation_usage.push(record);
    }
    transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Completed,
    });
    metadata.steps = vec![step];
    metadata.record_step_execution_start("plan", 1, now);
    let destination = metadata.record_step_execution_start("resolver", 1, now);
    metadata.step_executions[0].transcripts = transcripts;
    metadata.step_executions[0]
        .transcript_routes
        .push((3, destination));
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut audits = Vec::new();
    for (index, name) in ["plan", "plan_difficulty", "resolver", "plan"]
        .into_iter()
        .enumerate()
    {
        let usage = StepUsageMetrics {
            tokens_read: (index as u64 + 1) * 1000,
            ..Default::default()
        };
        let mut audit = dashboard_harness_invocation_audit(
            name,
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            usage,
        );
        audit.invocation_index = index as u32 + 1;
        audits.push(audit);
    }
    audits.push(dashboard_harness_invocation_audit(
        "plan",
        5,
        HarnessInvocationStatus::Failed,
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    ));
    store.write_harness_invocations("plan", &audits).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_attempt_transcript_event("plan", 1, &TranscriptEvent::agent("Plan activity"))
        .unwrap();
    for transcript in &execution.transcripts {
        store
            .append_auxiliary_event(
                execution,
                transcript.request,
                &TranscriptEvent::agent("Saved activity"),
            )
            .unwrap();
        store
            .append_auxiliary_event(
                execution,
                transcript.request,
                &TranscriptEvent::tool_output(
                    Some("item/started".into()),
                    Some("command".into()),
                    "",
                )
                .with_item_id(Some("inspect".into()))
                .with_command(Some("cargo metadata".into()))
                .with_status(Some("started".into())),
            )
            .unwrap();
    }
    app.refresh_tasks();
    let headers = &app.dashboard_task_projections[&metadata.id].transcripts;
    assert_eq!(headers["01-plan/transcript.md"].tokens.tokens_read, 5000);
    assert!(
        headers["01-plan/transcript.md"]
            .cost
            .text()
            .unwrap()
            .ends_with('+')
    );
    assert!(!headers["01-plan/classification.md"].cost.is_partial());
    assert_eq!(
        headers["01-plan/classification.md"].tokens.tokens_read,
        2000
    );
    assert_eq!(
        headers["02-resolver/transcript.md"].tokens.tokens_read,
        3000
    );
    assert_eq!(
        headers["01-plan/explain-01-transcript.md"]
            .tokens
            .tokens_written,
        100
    );
    assert_eq!(
        headers["01-plan/explain-02-transcript.md"]
            .tokens
            .tokens_written,
        200
    );
    app.open_task_tab(metadata.id);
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
            "Explain 01 (cancelled)",
            "Explain 02",
            "classification.md"
        ]
    );
    app.activate_task_output_index(tab, 3);
    let text = render_to_text(&mut app, 200, 28);
    assert!(
        text.contains("Explain 01") && text.contains("100 out") && text.contains("Saved activity"),
        "{text}"
    );
    assert!(!app.task_artifact_preview_cache[&tab].has_running_commands);
    app.activate_task_output_index(tab, 4);
    let _ = render_to_buffer(&mut app, 200, 28);
    assert!(app.task_artifact_preview_cache[&tab].has_running_commands);
    app.activate_task_output_index(tab, 3);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [200, 120, 200] {
        let _ = render_to_buffer(&mut app, width, 28);
    }
}

#[test]
fn classifier_repair_invocations_share_one_classification_transcript_and_cost() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("plan", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    )];
    metadata.record_step_execution_start("plan", 1, now);
    metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: TranscriptRequest::classification(2),
            status: TranscriptStatus::Completed,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut audits = Vec::new();
    for (index, (step, tokens)) in [
        ("plan", 1_000),
        ("plan_difficulty", 200),
        ("plan_difficulty", 300),
    ]
    .into_iter()
    .enumerate()
    {
        let mut audit = dashboard_harness_invocation_audit(
            step,
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read: tokens,
                ..Default::default()
            },
        );
        audit.invocation_index = index as u32 + 1;
        audits.push(audit);
    }
    store.write_harness_invocations("plan", &audits).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_auxiliary_event(
            execution,
            TranscriptRequest::classification(2),
            &TranscriptEvent::agent("Saved classification activity"),
        )
        .unwrap();
    app.refresh_tasks();
    let projection = &app.dashboard_task_projections[&metadata.id];
    let headers = &projection.transcripts;
    assert_eq!(headers["01-plan/transcript.md"].tokens.tokens_read, 1_000);
    assert_eq!(headers["01-plan/classification.md"].tokens.tokens_read, 500);
    assert_eq!(headers.len(), 2);
    assert!(!headers.contains_key("01-plan/classification-transcript.md"));
    assert!(!headers.contains_key("01-plan/classification-2.md"));
}

#[test]
fn classification_markdown_uses_transcript_filename_detection() {
    assert!(super::super::tasks::artifact_name_is_transcript(
        "01-plan/classification.md"
    ));
    assert!(super::super::tasks::artifact_name_is_transcript(
        "01-plan/classification-transcript.md"
    ));
    assert!(super::super::tasks::artifact_name_is_transcript(
        "01-plan/explain-01-transcript.md"
    ));
    assert!(!super::super::tasks::artifact_name_is_transcript(
        "01-plan/plan.md"
    ));
}

#[test]
fn task_transcript_saved_codex_jsonl_is_displayed_as_terminal_text() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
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
    let started = serde_json::to_string(&serde_json::json!({
        "type": "item.started",
        "item": {
            "type": "command_execution",
            "command": "cargo test"
        }
    }))
    .unwrap();
    let completed = serde_json::to_string(&serde_json::json!({
        "type": "item.completed",
        "item": {
            "type": "command_execution",
            "command": "cargo test",
            "aggregated_output": "ok\n",
            "exit_code": 0
        }
    }))
    .unwrap();
    write_test_latest_execution_transcript(&store, &format!("{started}\n{completed}\n"));
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let visible = task_transcript_text_for(&run);

    assert_eq!(visible.matches("$ cargo test").count(), 1);
    assert!(visible.contains("ok"));
    assert!(visible.contains("exit/status 0"));
    assert!(!visible.contains(r#""type":"item.started""#));
    assert!(!visible.contains("aggregated_output"));
}

#[test]
fn task_tab_defaults_to_merged_transcript_output() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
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
    store.write_logs("plan", "raw log tail", "").unwrap();
    write_test_latest_execution_transcript(&store, "human transcript\n");
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 100, 24);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "Artifacts: test");
    assert!(text.contains("human transcript"));
    assert!(!text.contains("Metadata"));
    assert!(!text.contains("Steps"));
    assert!(!text.contains("Artifact / patch"));
    assert!(!text.contains("raw log tail"));
}

#[test]
fn task_output_browser_lists_prompt_transcript_and_artifacts() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
            id: "plan".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/plan.md".to_owned()),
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
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("02-implement/output.json".to_owned()),
            patch: Some("02-implement/patch.patch".to_owned()),
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: Some("hidden failure".to_owned()),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "plan prompt").unwrap();
    store.write_prompt("implement", "implement prompt").unwrap();
    store
        .write_markdown_artifact("plan", "# Plan\n- one")
        .unwrap();
    write_test_raw_artifact(
        &store,
        "implement",
        &format!(
            "{{\n  \"summary\": \"implementation artifact\",\n  \"lines\": [\n{}\n  ]\n}}\n",
            (0..80)
                .map(|index| format!("    \"implementation line {index}\""))
                .collect::<Vec<_>>()
                .join(",\n")
        ),
    );
    fs::write(
        store.root().join("02-implement/patch.patch"),
        "diff --git a/file b/file\n",
    )
    .unwrap();
    write_test_execution_transcript(
        &store,
        "implement",
        "# Implement Transcript\n\n## Attempt 1\n\nhuman implementation transcript\n",
    );
    write_test_latest_execution_transcript(
        &store,
        &(0..40)
            .map(|index| format!("transcript line {index}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let buffer = render_to_buffer(&mut app, 180, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Artifacts"));
    assert!(text.contains("plan"));
    assert!(text.contains("implement"));
    assert!(text.contains("prompt.md"));
    assert!(text.contains("output.json"));
    assert!(text.contains("transcript.md"));
    assert!(text.contains("patch.patch"));
    assert!(!text.contains("attempt-01/prompt.md"));
    assert!(!text.contains("attempt-01/output.json"));
    assert!(!text.contains("attempt-01/patch.patch"));
    assert!(!text.contains("User prompt"));
    assert!(!text.contains("implement transcript"));
    assert!(!text.contains("transcript line 39"));
    assert!(!text.contains("Metadata"));

    let scroll_before = active_task_tab_scroll(&app).unwrap();

    let buffer = render_to_buffer(&mut app, 130, 24);
    let text = buffer_to_text(&buffer);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.output.focus == TaskOutputFocus::Content
                && tab.output.transcript_scroll == scroll_before
    ));
    assert!(text.contains("plan"));
    assert!(text.contains("implement"));
    assert!(!text.contains("artifacts/plan.md"));
    assert!(!text.contains("artifacts/implement.json"));
    assert!(!text.contains("# Plan"));
    assert!(!text.contains("patches/implement.patch"));
    assert!(!text.contains("hidden failure"));
    assert!(!text.contains("attempts"));
}

#[test]
fn task_output_browser_collapses_single_attempt_generic_and_attempt_transcripts() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![
            StepAuxiliaryArtifact {
                label: "implement transcript".to_owned(),
                path: "artifacts/implement-transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
        ],
    );
    write_test_execution_transcript(&store, "implement", "generic transcript\n");
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(&attempt_path, "attempt transcript\n").unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let entries = app.task_output_state_for_tab(tab_id).unwrap().entries;
    let labels = task_output_entry_labels(&entries);

    assert_eq!(
        labels
            .iter()
            .filter(|label| label.as_str() == "transcript.md")
            .count(),
        1
    );
    assert!(
        !labels
            .iter()
            .any(|label| label == "attempt-01/transcript.md")
    );
    assert_eq!(
        task_output_file_labels_and_paths(&entries)
            .into_iter()
            .filter(|(label, _)| label == "transcript.md")
            .collect::<Vec<_>>(),
        vec![(
            "transcript.md".to_owned(),
            "01-implement/transcript.md".to_owned()
        )]
    );
}

#[test]
fn task_output_transcript_artifact_first_open_scrolls_to_tail() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "implement transcript".to_owned(),
            path: "artifacts/implement-transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    write_test_execution_transcript(
        &store,
        "implement",
        &transcript_artifact_fixture("artifact transcript line", 80),
    );

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 120, 18);

    assert!(active_task_output_scroll(&app).is_some_and(|scroll| scroll > 0));
    assert!(text.contains("transcript line 79"), "{text}");
    assert!(!text.contains("transcript line 00"), "{text}");
}

#[test]
fn task_output_transcript_artifact_manual_scroll_survives_rerender_and_reselect() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        transcript_artifact_fixture("attempt transcript line", 80),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 120, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    app.move_task_output_selection(tab_id, -1);
    app.move_task_output_selection(tab_id, 1);
    let state = app.task_output_state_for_tab(tab_id).unwrap();
    let MainTabKind::Task(tab) = &app.tab_by_id(tab_id).unwrap().kind else {
        panic!("ordinary task tab")
    };
    assert_eq!(
        tab.output.selected_key,
        Some(state.entries[state.selected_output].selection_key())
    );
    render_to_text(&mut app, 120, 18);
    let initial_scroll = active_task_output_scroll(&app).unwrap();
    assert!(initial_scroll > 0);

    app.scroll_task_output_content_by_id(tab_id, -1, 5);
    let manual_scroll = active_task_output_scroll(&app).unwrap();
    assert_eq!(manual_scroll, initial_scroll.saturating_sub(5));

    app.move_task_output_selection(tab_id, -1);
    app.set_task_output_focus(tab_id, TaskOutputFocus::Content);
    render_to_text(&mut app, 120, 18);
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    render_to_text(&mut app, 120, 18);
    app.activate_task_output_index(tab_id, 2);
    render_to_text(&mut app, 120, 18);

    assert_eq!(active_task_output_scroll(&app), Some(manual_scroll));
    fs::write(
        &attempt_path,
        transcript_artifact_fixture("attempt transcript line", 100),
    )
    .unwrap();
    let paused = render_to_text(&mut app, 120, 18);
    assert!(paused.contains("New output"), "{paused}");
    let (label, _, _) = app.layout.new_output_hits[0];
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            label.right() - 1,
            label.y,
        ));
    }
    let tail = render_to_text(&mut app, 120, 18);
    assert!(tail.contains("transcript line 99"), "{tail}");
    assert!(app.layout.new_output_hits.is_empty());
}

#[test]
fn task_output_v3_transcript_collapses_tools_and_toggles_with_keyboard_and_mouse() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        [
            encoded_transcript(&TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("cargo test".to_owned()),
                "line one\nline two\n",
            )),
            encoded_transcript(&TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "command": "cargo test", "risk": "low" }),
                "",
            )),
        ]
        .join(""),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 120, 22);
    assert!(!text.contains("$ cargo test"));
    assert!(text.contains("1 command"));
    assert!(text.contains("command_approval"));
    assert!(text.contains("\"risk\""));
    assert!(!text.contains("line one"));

    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("$ cargo test"));
    assert!(!text.contains("line one"));
    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &app_tx);
    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &app_tx,
    );
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("line one"), "{text}");

    let call = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::TranscriptFold(FoldId::Group(0))
            )
        })
        .max_by_key(|hit| hit.area.y)
        .cloned()
        .expect("command summary fold hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        call.area.x,
        call.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 120, 22);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("$ cargo test"));
    assert!(text.contains("1 command"));
    assert!(!text.contains("line one"));
}

#[test]
fn task_output_v3_transcript_renders_context_compaction_notice_inline() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        encoded_transcript(&crate::artifacts::TranscriptEvent::context_compaction()),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    app.icon_mode = IconMode::Unicode;
    let text = render_to_text(&mut app, 120, 22);

    assert!(text.contains("─ Context compacted ─"), "{text}");
    assert!(!text.contains("+ context_compaction output"), "{text}");
}

#[test]
fn active_task_v3_transcript_renders_agent_events_on_fresh_lines() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("first"),
            },
        ),
    );
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "hidden tool output\n",
                ),
            },
        ),
    );
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("second"),
            },
        ),
    );

    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("first"));
    assert!(text.contains("second"));
    assert!(text.contains("1 other tool"));
    assert!(!text.contains("hidden tool output"));
    assert!(text.find("first").unwrap() < text.find("1 other tool").unwrap());
    assert!(text.find("1 other tool").unwrap() < text.find("second").unwrap());
}

#[test]
fn active_task_v3_transcript_renders_context_compaction_notice_inline() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: crate::artifacts::TranscriptEvent::context_compaction(),
            },
        ),
    );

    app.icon_mode = IconMode::Unicode;
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 110, 20);
    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("─ Context compacted ─"), "{text}");
    assert!(!text.contains("+ context_compaction output"), "{text}");
}

#[test]
fn indexed_transcript_live_step_advances_during_history_load() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let first = encoded_transcript(&TranscriptEvent::agent("persisted "));
    let both = format!(
        "{first}{}",
        encoded_transcript(&TranscriptEvent::agent("live"))
    );
    fs::write(&path, &both).unwrap();
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let state = &mut app.active_tasks.get_mut(&key).unwrap().semantic_transcript;
    state.bind("plan".into(), Some(path), None);
    state.boundary = first.len() as u64;
    app.request_step_history(key, TranscriptFoldState::default());
    app.handle_task_event(
        key,
        TaskEvent::TranscriptAdvanced {
            step_id: "plan".into(),
            boundary: both.len() as u64,
        },
    );
    for expected in ["persisted ", "persisted live"] {
        app.handle_tui_message(rx.blocking_recv().unwrap());
        let source = app.active_tasks[&key]
            .semantic_transcript
            .history
            .as_ref()
            .unwrap();
        assert_eq!(source.events.len(), 1);
        assert_eq!(source.events[0].body(), expected);
    }
    let _guard = super::super::guarded_fs::forbid_io();
    app.copy_selected_artifact_file(tab);
    assert!(
        app.pending_transcript_copy.is_some(),
        "{:?}",
        app.error_message
    );
    let TuiMessage::TranscriptCopy(_, _, result) = rx.blocking_recv().unwrap() else {
        panic!()
    };
    assert!(result.unwrap().contains("persisted live"));
    for width in [110, 110, 90] {
        let text = render_to_text(&mut app, width, 22);
        assert_eq!(text.matches("persisted live").count(), 1, "{text}");
    }
}

#[test]
fn active_task_semantic_transcript_bounds_long_streams_with_marker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");

    for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
        app.handle_task_event(
            task_key,
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "implement".to_owned(),
                    event: TranscriptEvent::tool_output(
                        Some(format!("method-{index}")),
                        Some(format!("name-{index}")),
                        format!("semantic event {index}"),
                    ),
                },
            ),
        );
    }

    let active = app.active_tasks.get(&task_key).unwrap();
    let events = active.semantic_transcript.events();
    assert!(events.len() <= SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 1);
    assert!(semantic_overflow_marker_body(&events[0]).is_some());
    assert!(
        events
            .iter()
            .any(|event| event.body().contains("semantic event 10004"))
    );
    assert!(
        !events
            .iter()
            .any(|event| event.body() == "semantic event 0")
    );

    let render = render_semantic_transcript(events, &TranscriptFoldState::default(), app.palette);
    assert!(semantic_text(&render.text).contains("Forgra omitted older live transcript events"));
}

#[test]
fn active_task_semantic_transcript_cache_reuses_and_invalidates() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("first semantic answer"),
            },
        ),
    );

    render_to_text(&mut app, 120, 20);
    let first = active_task_semantic_cache_snapshot(&app, task_key);
    render_to_text(&mut app, 120, 20);
    let reused = active_task_semantic_cache_snapshot(&app, task_key);

    assert_eq!(reused.0, first.0);
    assert_eq!(reused.1, first.1);

    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent(" with coalesced delta"),
            },
        ),
    );
    render_to_text(&mut app, 120, 20);
    let coalesced = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(coalesced.0.version, first.0.version);
    assert_eq!(coalesced.1, first.1 + 1);

    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "tool body\n",
                ),
            },
        ),
    );
    render_to_text(&mut app, 120, 20);
    let appended = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(appended.0.version, coalesced.0.version);
    assert_eq!(appended.1, coalesced.1 + 1);

    app.toggle_transcript_fold(tab_id, FoldId::Group(1));
    render_to_text(&mut app, 120, 20);
    let folded = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(folded.0.fold_signature, appended.0.fold_signature);
    assert_eq!(folded.1, appended.1 + 1);

    render_to_text(&mut app, 90, 20);
    let resized = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(resized.0.viewport_width, folded.0.viewport_width);
    assert_eq!(resized.1, folded.1 + 1);
    let resized_text = app
        .active_tasks
        .get(&task_key)
        .and_then(|active| active.semantic_transcript.render_cache())
        .map(|cache| semantic_text(&cache.text))
        .unwrap();

    app.palette.text = Color::Yellow;
    render_to_text(&mut app, 90, 20);
    let rethemed = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(rethemed.0.palette, resized.0.palette);
    assert_eq!(rethemed.1, resized.1 + 1);
    let rethemed_text = app
        .active_tasks
        .get(&task_key)
        .and_then(|active| active.semantic_transcript.render_cache())
        .map(|cache| semantic_text(&cache.text))
        .unwrap();
    assert_eq!(rethemed_text, resized_text);
}

#[test]
fn artifacts_live_and_completed_codex_transcripts_share_semantic_styles() {
    let (_temp, root) = temp_root();
    let events = vec![
        TranscriptEvent::agent(
            "# Semantic heading\n\nRendered **bold text** with `inline code`. [bench.py](src/bench.py#L717)\n\n```rust\nfn semantic_probe() -> bool { true }\n```",
        ),
        TranscriptEvent::tool_output(
            Some("item/commandExecution/outputDelta".to_owned()),
            Some("command".to_owned()),
            "running output",
        )
        .with_item_id(Some("running-command".to_owned()))
        .with_command(Some("styleprobe --warning normal-argument".to_owned())),
        TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "successful output",
        )
        .with_item_id(Some("successful-command".to_owned()))
        .with_command(Some("successprobe success-argument".to_owned()))
        .with_status(Some("exit 0".to_owned())),
        TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "failed output",
        )
        .with_item_id(Some("failed-command".to_owned()))
        .with_command(Some("failureprobe failure-argument".to_owned()))
        .with_status(Some("exit 1".to_owned())),
        TranscriptEvent::tool_call(
            "mcp/read",
            Some("style_tool".to_owned()),
            json!({ "path": "README.md" }),
            "",
        ),
        TranscriptEvent::tool_output(
            Some("mcp/read".to_owned()),
            Some("style_tool".to_owned()),
            "tool output",
        ),
    ];
    let transcript = events
        .iter()
        .map(|event| encode_transcript_event(event).unwrap())
        .collect::<String>();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    write_test_execution_transcript(&store, "plan", &transcript);
    let replay = task_transcript_text_for(&run);
    assert!(replay.contains("└ "), "{replay}");
    assert!(!replay.contains('\x1b'));

    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.palette.text = Color::Rgb(201, 202, 203);
    app.palette.muted = Color::Rgb(71, 72, 73);
    app.palette.accent = Color::Rgb(21, 122, 223);
    app.palette.warning = Color::Rgb(224, 145, 26);
    app.palette.success = Color::Rgb(27, 168, 69);
    app.palette.error = Color::Rgb(210, 41, 62);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "semantic styles");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.output.expanded_folders.insert("exec:1".to_owned());
        tab.output.selected = 1;
    }
    for event in events {
        app.handle_task_event(
            task_key,
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "plan".to_owned(),
                    event,
                },
            ),
        );
    }

    render_to_buffer(&mut app, 140, 36);
    assert!(app.toggle_first_visible_transcript_fold(tab_id));
    let live = render_to_buffer(&mut app, 140, 36);
    let live_text = buffer_to_text(&live);
    assert!(live_text.contains("Semantic heading"), "{live_text}");
    assert!(
        live_text.contains("Rendered bold text with inline code."),
        "{live_text}"
    );
    assert!(!live_text.contains("**bold text**"), "{live_text}");
    assert!(!live_text.contains("```rust"), "{live_text}");
    assert!(live_text.contains("bench.py:717"), "{live_text}");
    let live_markdown_styles = semantic_markdown_fixture_styles(&live);
    assert_eq!(live_markdown_styles[0].0, app.palette.document().accent);
    assert!(live_markdown_styles[0].1.contains(Modifier::BOLD));
    assert!(live_markdown_styles[1].1.contains(Modifier::BOLD));
    assert_ne!(live_markdown_styles[2].0, app.palette.text);
    let live_styles = semantic_transcript_fixture_styles(&live);
    assert_eq!(live_styles[0].0, app.palette.muted);
    assert_eq!(live_styles[1].0, app.palette.accent);
    assert!(live_styles[1].1.contains(Modifier::BOLD));
    assert_eq!(live_styles[2].0, app.palette.warning);
    assert_eq!(live_styles[3].0, app.palette.text);
    assert_eq!(live_styles[4].0, app.palette.accent);
    assert_eq!(live_styles[5].0, app.palette.success);
    assert_eq!(live_styles[6].0, app.palette.error);
    assert_eq!(live_styles[7].0, Color::DarkGray);
    assert_eq!(live_styles[8].0, app.palette.error);
    assert!(live_styles[8].1.contains(Modifier::BOLD));
    assert_eq!(live_styles[9].0, Color::DarkGray);
    let task_id = app.recent_tasks[0].metadata.id;
    app.recent_tasks[0].metadata.status = TaskStatus::Completed;
    app.recent_tasks[0].metadata.steps[0].status = StepStatus::Completed;
    app.replace_active_task_tab(task_key, task_id);
    app.active_tasks.remove(&task_key);
    app.clear_task_output_caches_for_tab(tab_id);

    render_to_buffer(&mut app, 140, 36);
    assert!(app.toggle_first_visible_transcript_fold(tab_id));
    let completed = render_to_buffer(&mut app, 140, 36);
    let completed_text = buffer_to_text(&completed);
    assert!(
        !completed_text.contains("**bold text**"),
        "{completed_text}"
    );
    assert!(!completed_text.contains("```rust"), "{completed_text}");
    assert!(completed_text.contains("bench.py:717"), "{completed_text}");
    let path = store.transcript_artifact_path("plan");
    let copied = read_copyable_artifact_text(&path).unwrap();
    assert!(copied.contains("[bench.py](src/bench.py#L717)"));
    assert_eq!(fs::read_to_string(path).unwrap(), transcript);
    let completed_markdown_styles = semantic_markdown_fixture_styles(&completed);
    assert_eq!(completed_markdown_styles, live_markdown_styles);
    let completed_styles = semantic_transcript_fixture_styles(&completed);
    assert_eq!(completed_styles, live_styles);
}

#[test]
fn codex_session_uses_semantic_transcript_renderer_and_fold_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut tab = codex_session_stub("Codex session");
    tab.follow_tail = false;
    tab.semantic_transcript
        .push(codex_session_prompt_marker_event(1, "submitted **prompt**").unwrap());
    tab.semantic_transcript
        .push(TranscriptEvent::agent("# Answer\n\n- **item**"));
    tab.semantic_transcript
        .push(crate::artifacts::TranscriptEvent::context_compaction());
    tab.semantic_transcript.push(TranscriptEvent::tool_output(
        Some("process/outputDelta".to_owned()),
        Some("process".to_owned()),
        "process body\n",
    ));
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);
    app.focus_pane = FocusPane::Side;

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> submitted **prompt**"), "{text}");
    assert!(text.contains("Answer"));
    assert!(text.contains("• item") || text.contains("• bold item"));
    assert!(!text.contains("**item**"));
    assert!(text.find("> submitted **prompt**").unwrap() < text.find("Answer").unwrap());
    assert!(text.contains("Context compacted"));
    assert!(!text.contains("+ context_compaction output"));
    assert!(text.contains("1 other tool"));
    assert!(!text.contains("process body"));

    assert!(app.toggle_first_visible_codex_session_fold(tab_id));
    assert!(
        app.transcript_fold_states
            .get(&tab_id)
            .is_some_and(|state| state.is_expanded(FoldId::Group(3)))
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("process"));
}

#[test]
fn indexed_transcript_live_command_loads_before_overflow() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let mut session = codex_session_stub("Chat");
    session.markdown_log_path = path.clone();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Chat".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.id = session.session_id;
    app.interactive_sessions.push(record);
    let buffer = session.output_buffer.clone();
    let tab = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let mut writer = BatchedTranscriptWriter::new(fs::File::create(&path).unwrap());
    for event in [
        TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some("read_file".into()),
            "line\n".repeat(25000),
        ),
        TranscriptEvent::tool_output(Some("item/started".into()), Some("command".into()), "")
            .with_command(Some("c".repeat(1100000))),
    ] {
        writer
            .write_all(encoded_transcript(&event).as_bytes())
            .unwrap();
        push_persisted_event(&writer, &buffer, 1, event);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            app.drain_codex_session_output_buffer(tab);
            let session = codex_session_tab_ref(&app, tab);
            assert!(session.semantic_transcript.is_empty());
            assert!(session.history_request.is_some());
        }
        app.handle_tui_message(rx.blocking_recv().unwrap());
        let (_, history) = codex_session_tab_ref(&app, tab).history.as_ref().unwrap();
        assert!(
            history
                .events
                .iter()
                .all(|e| e.body().is_empty() && e.command().is_none_or(|s| s.len() <= 4096))
        );
    }
}

#[test]
fn indexed_transcript_steering_uses_turn_relative_positions() {
    use super::super::tasks;
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "test".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.push_running_turn(None, None);
    record.turns[0].turn_generation = Some(1);
    record.turns[0].steering.push(SteeringSubmission {
        id: uuid::Uuid::new_v4(),
        status: crate::acp::Delivery::Accepted,
        launch: codex_launch_options("edit"),
        original: "edit".into(),
        fallback_turn: None,
        queued_before: 0,
        position: 256,
    });
    let prompt = codex_session_prompt_marker_event(1, "start").unwrap();
    let filler = encoded_transcript(&TranscriptEvent::tool_output(
        Some("warning".into()),
        None,
        "x",
    ));
    fs::write(
        &path,
        format!(
            "{}{}{}",
            encoded_transcript(&prompt),
            filler.repeat(255),
            encoded_transcript(&TranscriptEvent::agent("ab"))
        ),
    )
    .unwrap();
    let mut folds = TranscriptFoldState::default();
    for section in 0..2 {
        folds.section = Some(section);
        let mut source = tasks::indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        tasks::restore_preview_steering(&mut source, &record);
        if section == 0 {
            assert!(!source.events.iter().any(is_steering_event));
        } else {
            assert_eq!(source.events[0].body(), "a");
            assert!(is_steering_event(&source.events[1]));
            assert_eq!(source.events[2].body(), "b");
        }
    }
}

#[test]
fn indexed_transcript_steering_splits_original_and_sanitized_spans_in_order() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "test".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.push_running_turn(None, None);
    record.turns[0].turn_generation = Some(1);
    for prefix in ["".to_owned(), "x".repeat(128 * 1024)] {
        for (middle, expected) in [("cd", "cd"), ("cd\r\n", "cd\n"), ("\u{7}cd", "cd")] {
            let events = [
                codex_session_prompt_marker_event(1, "start").unwrap(),
                TranscriptEvent::agent(format!("{prefix}ab")),
                TranscriptEvent::agent(middle),
                TranscriptEvent::agent("ef"),
            ];
            fs::write(
                &path,
                events.iter().map(encoded_transcript).collect::<String>(),
            )
            .unwrap();
            record.turns[0].steering = [2, 2 + middle.len()]
                .map(|position| SteeringSubmission {
                    id: uuid::Uuid::new_v4(),
                    status: crate::acp::Delivery::Accepted,
                    launch: codex_launch_options("edit"),
                    original: "edit".into(),
                    fallback_turn: None,
                    queued_before: 0,
                    position: prefix.len() + position,
                })
                .into();
            let mut source =
                super::super::tasks::indexed_history(&path, &Default::default(), false, None)
                    .unwrap()
                    .unwrap();
            super::super::tasks::restore_preview_steering(&mut source, &record);
            let parts = &source.events[usize::from(prefix.is_empty())..];
            assert_eq!(parts.len(), 5, "{parts:?}");
            assert_eq!(parts[0].body(), "ab");
            assert!(is_steering_event(&parts[1]));
            assert_eq!(parts[2].body(), expected);
            assert!(is_steering_event(&parts[3]));
            assert_eq!(parts[4].body(), "ef");
        }
    }
}

#[test]
fn indexed_transcript_steering_uses_actual_part_edges_and_empty_records() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "test".into(),
        root,
        None,
        vec![],
        vec![],
        1,
    );
    record.push_running_turn(None, None);
    record.turns[0].turn_generation = Some(1);
    let head = "a".repeat(65_000) + "\n";
    let events = [
        codex_session_prompt_marker_event(1, "start").unwrap(),
        TranscriptEvent::agent(&head),
        TranscriptEvent::agent(""),
        TranscriptEvent::agent("ab"),
        TranscriptEvent::agent("c".repeat(70_000)),
    ];
    fs::write(
        &path,
        events.iter().map(encoded_transcript).collect::<String>(),
    )
    .unwrap();
    record.turns[0].steering.push(SteeringSubmission {
        id: uuid::Uuid::new_v4(),
        status: crate::acp::Delivery::Accepted,
        launch: codex_launch_options("edit"),
        original: "edit".into(),
        fallback_turn: None,
        queued_before: 0,
        position: head.len() + 2,
    });
    let mut folds = TranscriptFoldState::default();
    for section in 0..4 {
        folds.section = Some(section);
        let mut source = super::super::tasks::indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap();
        super::super::tasks::restore_preview_steering(&mut source, &record);
        if section == 2 {
            assert_eq!(source.preceding_bytes, head.len());
            assert_eq!(source.events[0].body(), "a");
            assert!(is_steering_event(&source.events[1]));
            assert!(source.events[2].body().starts_with("bc"));
        } else {
            assert!(!source.events.iter().any(is_steering_event));
        }
    }
}

#[test]
fn indexed_transcript_chat_parts_stay_out_of_selectable_text() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(
        &path,
        encoded_transcript(&TranscriptEvent::agent("x".repeat(131_072) + "tail")),
    )
    .unwrap();
    let history = super::super::tasks::indexed_history(&path, &Default::default(), false, None)
        .unwrap()
        .unwrap();
    for harness in [InteractiveHarness::Codex, InteractiveHarness::Antigravity] {
        let mut app = test_app(root.clone());
        clear_startup_tab(&mut app);
        let mut chat = codex_session_stub("parts");
        chat.harness = harness;
        chat.history = Some((1, history.clone()));
        let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
        app.activate_tab_by_id(id);
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [100, 100, 90] {
            let text = render_to_text(&mut app, width, 24);
            assert!(text.contains("Answer part 3 of 3"), "{text}");
            let body = &codex_session_tab_ref(&app, id)
                .render_cache
                .as_ref()
                .unwrap()
                .body;
            let (anchor, focus) = body.select_all_positions().unwrap();
            assert_eq!(
                body.selected_text(super::super::SelectableTextRange { anchor, focus })
                    .unwrap(),
                "tail"
            );
        }
    }
}

#[test]
fn indexed_transcript_published_part_stays_on_the_border_during_resize_and_loading() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(
        &path,
        encoded_transcript(&TranscriptEvent::agent("x".repeat(131_072) + "tail")),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    let id = app.push_tab(MainTabKind::File(read_only_file_tab(
        &root,
        path.clone(),
        0,
        0,
    )));
    app.activate_tab_by_id(id);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let render = |app: &mut TuiApp, width| {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(app, width, 24)
    };
    let publish = |app: &mut TuiApp, rx: &mut mpsc::UnboundedReceiver<TuiMessage>| {
        loop {
            let message = rx.blocking_recv().unwrap();
            let loaded = matches!(message, TuiMessage::TranscriptLoaded(..));
            app.handle_tui_message(message);
            if loaded {
                break;
            }
        }
    };
    assert!(render(&mut app, 120).contains("Loading transcript"));
    assert!(!render(&mut app, 100).contains("Answer part"));
    publish(&mut app, &mut rx);
    for width in [100, 100, 120] {
        let text = render(&mut app, width);
        assert!(text.contains("Answer part 3 of 3"), "{text}");
        assert!(text.contains("tail"));
        assert!(
            !app.task_artifact_preview_cache[&id]
                .text
                .to_string()
                .contains("Answer part")
        );
    }
    let part = app.task_artifact_preview_cache[&id].answer_part.unwrap();
    let mut terminal = Terminal::new(TestBackend::new(10, 4)).unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        terminal
            .draw(|frame| part.render(frame, frame.area(), ThemePalette::default()))
            .unwrap();
    }
    assert!(buffer_row_text(terminal.backend().buffer(), 3, 0, 10).contains("3/3"));
    app.task_artifact_views
        .get_mut(&id)
        .unwrap()
        .get_mut(&path)
        .unwrap()
        .folds
        .section = Some(1);
    assert!(render(&mut app, 120).contains("Answer part 3 of 3"));
    publish(&mut app, &mut rx);
    assert!(render(&mut app, 120).contains("Answer part 2 of 3"));
}

#[test]
fn indexed_transcript_page_changes_wait_for_visible_edges() {
    let mut folds = TranscriptFoldState::default();
    let headers = [(3, FoldId::Call(8))];
    let counts = BTreeMap::from([(8, 2), (usize::MAX, 3)]);
    let scroll = |state: &mut TranscriptFoldState, top, delta| {
        state.change_page(
            &headers,
            std::slice::from_ref(&(3..40)),
            &counts,
            60,
            top..top + 10,
            delta,
        )
    };
    assert!(!scroll(&mut folds, 25, 10));
    assert!(scroll(&mut folds, 30, 10));
    assert!(!scroll(&mut folds, 8, -10));
    assert!(scroll(&mut folds, 3, -10));
    assert_eq!(folds.section, Some(2));
}

#[test]
fn chat_transcript_pins_call_above_u16_and_collapses_with_keyboard() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Chat activity");
    session
        .semantic_transcript
        .push(TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some("read_file".into()),
            "line\n".repeat(66_000),
        ));
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.activate_tab_by_id(id);
    app.focus_pane = FocusPane::Main;
    let _guard = super::super::guarded_fs::forbid_io();
    app.toggle_transcript_fold(id, FoldId::Group(0));
    app.toggle_transcript_fold(id, FoldId::Call(0));
    app.codex_session_tab_mut_by_id(id).unwrap().scroll = 65540;
    let text = render_to_text(&mut app, 100, 24);
    assert!(
        text.contains("read_file") && text.contains("line"),
        "{text}"
    );
    assert!(app.toggle_first_visible_codex_session_fold(id));
    assert!(!app.transcript_fold_states[&id].is_expanded(FoldId::Call(0)));
    assert!(codex_session_tab_ref(&app, id).scroll < 3);
    assert!(!render_to_text(&mut app, 90, 20).contains("      line"));
}

#[test]
fn chat_transcript_pauses_on_expand_and_follows_after_end() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Unicode;
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Chat activity");
    session.follow_tail = true;
    session.semantic_transcript = vec![
        TranscriptEvent::agent("Inspecting the files"),
        TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some("read_file".into()),
            "content\n".repeat(50),
        )
        .with_item_id(Some("read".into()))
        .with_status(Some("completed".into())),
    ];
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.activate_tab_by_id(tab_id);
    app.focus_pane = FocusPane::Main;
    let press = |app: &mut TuiApp, code| {
        app.handle_codex_session_tab_key(KeyEvent::new(code, KeyModifiers::NONE))
    };
    let _guard = super::super::guarded_fs::forbid_io();
    let compact = render_to_text(&mut app, 100, 24);
    assert!(compact.contains("└ ▸ 1 read"), "{compact}");
    let hit = app.layout.codex_session_transcript_body_hits[0];
    assert!(app.handle_codex_session_transcript_mouse_down(hit.area.x, hit.area.y));
    app.finish_codex_session_transcript_selection_drag();
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    press(&mut app, KeyCode::Enter);
    render_to_text(&mut app, 100, 24);
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Char(' '));
    let expanded_buffer = render_to_buffer(&mut app, 80, 20);
    let expanded = buffer_to_text(&expanded_buffer);
    let body_area = app
        .layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .unwrap()
        .area;
    assert!(
        buffer_row_text(&expanded_buffer, body_area.y, body_area.x, body_area.width)
            .contains("read_file"),
        "{expanded}"
    );
    assert!(expanded.contains("content"), "{expanded}");
    assert!(!expanded.contains("New output"));
    let session = app.codex_session_tab_mut_by_id(tab_id).unwrap();
    session
        .semantic_transcript
        .push(TranscriptEvent::agent("Final message"));
    session.semantic_transcript_version += 1;
    let paused = render_to_text(&mut app, 80, 20);
    assert!(
        paused.contains("New output") && !paused.contains("Final message"),
        "{paused}"
    );
    let (label, target, _) = app.layout.new_output_hits[0];
    assert_eq!(target, tab_id);
    assert_eq!(label.width, 12);
    let down = |x| mouse(MouseEventKind::Down(MouseButton::Left), x, label.y);
    app.handle_mouse_event(down(label.x - 1));
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);
    app.finish_codex_session_transcript_selection_drag();
    app.handle_codex_session_tab_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    assert!(app.codex_session_transcript_selection.is_some());
    app.focus_pane = FocusPane::Composer;
    app.composer.prompt = "draft".into();
    app.composer.cursor = 2;
    let folds = app.transcript_fold_states[&tab_id].signature();
    app.push_transcript_fold_hits(label, tab_id, 0, &[(0, FoldId::Group(1))]);
    app.handle_mouse_event(down(label.x));
    assert!(app.codex_session_transcript_selection.is_none());
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
    assert_eq!(app.transcript_fold_states[&tab_id].signature(), folds);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.prompt, "draft");
    assert_eq!(app.composer.cursor, 2);
    let tail = render_to_text(&mut app, 80, 20);
    assert!(
        tail.contains("Final message") && !tail.contains("New output"),
        "{tail}"
    );
    assert!(app.layout.new_output_hits.is_empty());
    let session = app.codex_session_tab_mut_by_id(tab_id).unwrap();
    session
        .semantic_transcript
        .push(TranscriptEvent::agent("\nNext response"));
    session.semantic_transcript_version += 1;
    assert!(render_to_text(&mut app, 80, 20).contains("Next response"));
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::End);
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn chat_fold_reveal_handles_single_transcript_row() {
    assert_eq!(
        super::super::codex_session::reveal_scroll(10, 12..20, 1),
        12
    );
    assert_eq!(
        super::super::codex_session::reveal_scroll(10, 10..11, 1),
        10
    );
    assert_eq!(super::super::codex_session::reveal_scroll(0, 0..1, 0), 0);

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent(chat_fold_agent_lines("padding line", 12)),
        chat_fold_tool_event("read", "read_file", &"detail line\n".repeat(8)),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    render_to_buffer(&mut app, 80, 11);
    let area = chat_fold_body_area(&app, id);
    assert_eq!(area.height, 1, "{area:?}");
    app.toggle_transcript_fold(id, FoldId::Group(1));
    render_to_buffer(&mut app, 80, 11);
    assert_eq!(
        codex_session_tab_ref(&app, id).scroll,
        chat_fold_range(&app, id, FoldId::Group(1)).start
    );
    app.toggle_transcript_fold(id, FoldId::Call(1));
    let buffer = render_to_buffer(&mut app, 80, 11);
    let call = chat_fold_range(&app, id, FoldId::Call(1));
    assert_eq!(codex_session_tab_ref(&app, id).scroll, call.start);
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("read_file"), "{top}");
}

#[test]
fn codex_session_semantic_transcript_bounds_long_streams_with_marker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    let buffer = codex_session_tab_ref(&app, tab_id).output_buffer.clone();
    for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
        push_codex_session_semantic_event(
            &buffer,
            1,
            TranscriptEvent::tool_output(
                Some(format!("codex-method-{index}")),
                Some(format!("codex-name-{index}")),
                format!("codex semantic event {index}"),
            ),
        );
    }
    app.drain_codex_session_output_buffer(tab_id);

    let session = codex_session_tab_ref(&app, tab_id);
    assert!(session.semantic_transcript.len() <= SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 1);
    assert!(semantic_overflow_marker_body(&session.semantic_transcript[0]).is_some());
    assert!(
        session
            .semantic_transcript
            .iter()
            .any(|event| event.body().contains("codex semantic event 10004"))
    );
    assert!(
        !session
            .semantic_transcript
            .iter()
            .any(|event| event.body() == "codex semantic event 0")
    );

    let render = render_semantic_transcript(
        &session.semantic_transcript,
        &TranscriptFoldState::default(),
        app.palette,
    );
    assert!(semantic_text(&render.text).contains("Forgra omitted older live transcript events"));
}

#[test]
fn codex_session_raw_transcript_bounds_long_streams_with_marker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let chunk = format!(
        "old codex output\n{}tail codex output\n",
        "x".repeat(VISIBLE_OUTPUT_CAP_BYTES + 4096)
    );

    app.handle_codex_session_event(tab_id, CodexSessionEvent::Output { chunk });

    let session = codex_session_tab_ref(&app, tab_id);
    let transcript = session.transcript.join("\n");
    let transcript_bytes = session
        .transcript
        .iter()
        .map(String::len)
        .sum::<usize>()
        .saturating_add(session.transcript.len().saturating_sub(1));
    assert!(transcript_bytes <= VISIBLE_OUTPUT_CAP_BYTES + 2048);
    assert!(transcript.contains("Forgra omitted older live output"));
    assert!(transcript.contains("tail codex output"));
    assert!(!transcript.contains("old codex output"));
}

#[test]
fn codex_session_pending_question_stays_visible_while_transcript_follows_tail() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut tab = codex_session_stub("Codex session");
    tab.pending_question = Some(codex_session_pending_question_stub());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    append_codex_session_lines(&mut app, tab_id, 1, 36);

    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Continue?"));
    assert!(app.layout.user_question_option_hits.len() == 1);
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
    assert!(text.contains("codex transcript line 36"));
    assert!(!text.contains("codex transcript line 01"));
    assert!(!text.contains("answer:"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn task_output_browser_shows_attempt_transcript_and_hides_raw_logs() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 2,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: vec![
            StepAuxiliaryArtifact {
                label: "implement transcript".to_owned(),
                path: "artifacts/implement-transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-02/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-02/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/stdout.log".to_owned(),
                path: "artifacts/implement/attempt-01/stdout.log".to_owned(),
                kind: StepAuxiliaryArtifactKind::Log,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/stderr.log".to_owned(),
                path: "artifacts/implement/attempt-01/stderr.log".to_owned(),
                kind: StepAuxiliaryArtifactKind::Log,
            },
        ],
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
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
    let attempt_dir = store.root().join("01-implement");
    fs::create_dir_all(&attempt_dir).unwrap();
    fs::write(
        attempt_dir.join("transcript.md"),
        crate::artifacts::encode_transcript_event(&crate::artifacts::TranscriptEvent::agent(
            "visible stdout\nvisible stderr\n",
        ))
        .unwrap(),
    )
    .unwrap();
    fs::write(attempt_dir.join("stdout.log"), "raw stdout\n").unwrap();
    fs::write(attempt_dir.join("stderr.log"), "raw stderr\n").unwrap();
    let attempt_2_dir = store.root().join("02-implement");
    fs::create_dir_all(&attempt_2_dir).unwrap();
    fs::write(
        attempt_2_dir.join("transcript.md"),
        crate::artifacts::encode_transcript_event(&crate::artifacts::TranscriptEvent::agent(
            "second stdout\n",
        ))
        .unwrap(),
    )
    .unwrap();
    store
        .write_logs("implement", "latest stdout\n", "latest stderr\n")
        .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.output.expanded_folders = BTreeSet::from(["exec:1".to_owned(), "exec:2".to_owned()]);
        tab.output.selected = 2;
    }
    let entries = task_output_entries(
        app.recent_tasks.first().expect("recent task"),
        &BTreeSet::from(["exec:1".to_owned(), "exec:2".to_owned()]),
    );
    let labels = task_output_entry_labels(&entries);
    let files = task_output_file_labels_and_paths(&entries);
    assert!(
        files.iter().any(|(label, path)| {
            label == "transcript.md" && path == "01-implement/transcript.md"
        })
    );
    assert!(
        files.iter().any(|(label, path)| {
            label == "transcript.md" && path == "02-implement/transcript.md"
        })
    );
    assert!(!labels.iter().any(|label| label == "stdout.log"));
    assert!(!labels.iter().any(|label| label == "stderr.log"));

    let buffer = render_to_buffer(&mut app, 120, 18);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("visible stdout"));
    assert!(text.contains("visible stderr"));
    assert!(!text.contains("forgra:transcript"));
    assert!(!text.contains("1 visible stdout"));
    assert!(!text.contains("2 visible stderr"));
    assert!(text.find("visible stdout").unwrap() < text.find("visible stderr").unwrap());
    assert!(!text.contains("raw stdout"));
    assert!(!text.contains("raw stderr"));
}

#[test]
fn task_output_row_cache_invalidates_when_prompt_or_transcript_changes() {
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
        artifact: None,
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
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.output.expanded_folders.insert("exec:1".to_owned());
    }

    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(!labels.iter().any(|label| label == "prompt.md"));
    assert!(!labels.iter().any(|label| label == "stdout.log"));

    store.write_prompt("implement", "implement prompt").unwrap();
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(labels.iter().any(|label| label == "prompt.md"));

    let stdout = task_execution_file_path(store.root(), "implement", "stdout.log");
    fs::create_dir_all(stdout.parent().unwrap()).unwrap();
    fs::write(stdout, "implement stdout\n").unwrap();
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(!labels.iter().any(|label| label == "transcript.md"));
    assert!(!labels.iter().any(|label| label == "stdout.log"));

    write_test_execution_transcript(&store, "implement", "implement transcript\n");
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(labels.iter().any(|label| label == "transcript.md"));
}

#[test]
fn active_task_transcript_follows_tail_until_user_scrolls_up() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    for index in 0..30 {
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
            task_key,
            event: crate::task_runner::TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::Stdout {
                    step_id: "plan".to_owned(),
                    chunk: format!("active line {index}\r\n"),
                },
            ),
        }));
    }
    let text = render_to_text(&mut app, 100, 30);

    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .terminal
            .screen()
            .contents()
            .contains("active line 29")
    );
    assert!(text.contains("active line 29"), "{text}");
    assert!(!text.contains("active line 0"), "{text}");
    assert_eq!(active_task_tab_follow_tail(&app), Some(true));
    app.handle_task_transcript_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(active_task_tab_follow_tail(&app), Some(false));
    assert!(active_task_tab_scroll(&app).is_some_and(|scroll| scroll > 0));
    app.handle_task_transcript_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 100, 30);
    assert_eq!(active_task_tab_follow_tail(&app), Some(true));
    assert_eq!(active_task_tab_scroll(&app), Some(0));
    assert!(text.contains("active line 29"), "{text}");
    assert!(!text.contains("active line 0"), "{text}");
}

#[test]
fn active_task_output_keeps_live_transcript_selected_when_prompt_exists() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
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
    store.write_prompt("plan", "plan prompt body").unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(task_id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(store.root().to_path_buf());
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "live terminal output\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("prompt.md"), "{text}");
    assert!(text.contains("transcript.md"), "{text}");
    assert!(text.contains("live terminal output"), "{text}");
    assert!(!text.contains("plan prompt body"), "{text}");
}

#[test]
fn active_task_output_running_transcript_file_selects_live_stream() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    write_test_execution_transcript(&store, "plan", "plan artifact transcript\n");
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: TranscriptEvent::agent("unrelated live semantic stream"),
            },
        ),
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "unrelated live terminal\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 120, 30);
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert!(!text.contains("plan artifact transcript"), "{text}");
    assert!(text.contains("unrelated live semantic stream"), "{text}");
    assert!(!text.contains("unrelated live terminal"), "{text}");
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::LiveTranscript { step_id, .. }) if step_id == "plan"
    ));
}

#[test]
fn active_task_output_scroll_pins_transcript_file_when_run_advances() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(
        &root,
        &[
            ("plan", StepStatus::Running),
            ("implement", StepStatus::Pending),
        ],
    );
    write_test_execution_transcript(&store, "plan", "plan pinned transcript\n");
    write_test_execution_transcript(&store, "implement", "implement live transcript\n");
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    render_to_text(&mut app, 120, 30);
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("artifact preview area");

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preview_area.x,
        preview_area.y,
    ));
    if let Some(run) = app.recent_tasks.first_mut() {
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[1].status = StepStatus::Running;
    }
    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("plan pinned transcript"), "{text}");
    assert!(!text.contains("implement live transcript"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.output_selection_locked
                && tab.output.selected_key.is_some()
                && tab.output.expanded_folders.contains("exec:1")
    ));
}

#[test]
fn pinned_transcript_keeps_nested_details_across_step_change() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(
        &root,
        &[
            ("plan", StepStatus::Running),
            ("implement", StepStatus::Pending),
        ],
    );
    let events = [
        TranscriptEvent::agent("Plan activity"),
        TranscriptEvent::tool_output(
            Some("item/completed".into()),
            Some("command".into()),
            "pinned detail\n".repeat(50),
        )
        .with_command(Some("cargo check".into()))
        .with_status(Some("exit 0".into())),
    ];
    let saved = events
        .iter()
        .map(|event| encode_transcript_event(event).unwrap())
        .collect::<String>();
    write_test_execution_transcript(&store, "plan", &saved);
    write_test_execution_transcript(&store, "implement", "next step");
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let task_id = run.metadata.id;
    attach_active_task_tab_to_recent_task(&mut app, key, run.clone());
    let started = |step: &str, transcript_boundary| TaskEvent::StepStarted {
        task_id,
        step_id: step.into(),
        worktree: None,
        transcript_path: Some(store.transcript_artifact_path(step)),
        transcript_boundary,
    };
    app.handle_task_event(key, started("plan", saved.len() as u64));
    // Publish the matching dashboard snapshot after each step-start refresh.
    app.recent_tasks = vec![run.clone()];
    render_to_text(&mut app, 120, 30);
    app.toggle_transcript_fold(tab, FoldId::Group(1));
    render_to_text(&mut app, 120, 30);
    app.toggle_transcript_fold(tab, FoldId::Call(1));
    let live = render_to_text(&mut app, 120, 30);
    assert!(
        live.contains("Plan activity") && live.contains("pinned detail"),
        "{live}"
    );
    app.handle_task_event(key, started("implement", 0));
    app.recent_tasks = vec![run];
    app.recent_tasks[0].metadata.steps[0].status = StepStatus::Completed;
    app.recent_tasks[0].metadata.steps[1].status = StepStatus::Running;
    let pinned = render_to_text(&mut app, 120, 30);
    assert!(
        pinned.contains("Plan activity") && pinned.contains("pinned detail"),
        "{pinned}"
    );
}

#[test]
fn active_task_output_pinned_transcript_survives_row_insert_before_it() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    write_test_execution_transcript(&store, "plan", "stable transcript body\n");
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    render_to_text(&mut app, 120, 30);
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("artifact preview area");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        preview_area.x,
        preview_area.y,
    ));
    store
        .write_prompt("plan", "prompt inserted before transcript")
        .unwrap();
    let text = render_to_text(&mut app, 120, 30);
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert!(
        !text.contains("prompt inserted before transcript"),
        "{text}"
    );
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::LiveTranscript { step_id, .. }) if step_id == "plan"
    ));
    assert!(state.selected_output > 1);
}

#[test]
fn active_task_transcript_renders_cursor_redraws_as_terminal_screen() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "Thinking\rReady\x1b[K\nWarning\rDone\x1b[K\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 140, 40);

    assert!(text.contains("Ready"));
    assert!(text.contains("Done"));
    assert!(!text.contains("Task transcript"));
    assert!(!text.contains("Thinking"));
    assert!(!text.contains("Warning"));
    assert!(!text.contains("Wng"));
}

#[test]
fn saved_task_transcript_opens_the_execution_transcript_file() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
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
    write_test_latest_execution_transcript(&store, "Thinking\rReady\x1b[K\nWarning\rDone\x1b[K\n");
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 140, 40);

    assert!(text.contains("Ready"));
    assert!(text.contains("Done"));
    assert!(text.contains("transcript.md"));
    assert!(text.contains("Thinking"));
    assert!(text.contains("Warning"));
    assert!(!text.contains("Wng"));
}

#[test]
fn saved_task_transcript_replay_tails_oversized_transcript() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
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
    write_test_latest_execution_transcript(
        &store,
        &format!(
            "head-only marker\n{}\ntail-only marker\n",
            "x".repeat(FILE_SIZE_LIMIT as usize + 64)
        ),
    );
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Showing last 2.0 MB"), "{text}");
    assert!(text.contains("tail-only marker"), "{text}");
    assert!(!text.contains("head-only marker"), "{text}");
}

#[test]
fn active_task_transcript_resizes_parser_to_pane_content_area() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");

    render_to_text(&mut app, 80, 16);
    let first_content = app
        .layout
        .pane_hits
        .iter()
        .find(|hit| hit.tab_id.is_some())
        .map(|hit| hit.content)
        .unwrap();
    let first_terminal_area = app
        .task_artifact_preview_area_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    let first_active = app.active_tasks.get(&task_key).unwrap();
    let first_terminal_size = first_active.terminal.size();
    assert_eq!(
        first_terminal_size,
        HarnessTerminalSize {
            rows: first_terminal_area.height.max(1),
            cols: first_terminal_area.width.max(1),
        }
    );
    assert_eq!(
        first_active.terminal.screen().size(),
        (first_terminal_size.rows, first_terminal_size.cols)
    );

    render_to_text(&mut app, 120, 26);
    let second_content = app
        .layout
        .pane_hits
        .iter()
        .find(|hit| hit.tab_id.is_some())
        .map(|hit| hit.content)
        .unwrap();
    let second_terminal_area = app
        .task_artifact_preview_area_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    let second_active = app.active_tasks.get(&task_key).unwrap();
    let second_terminal_size = second_active.terminal.size();

    assert_ne!(first_content, second_content);
    assert_eq!(
        second_terminal_size,
        HarnessTerminalSize {
            rows: second_terminal_area.height.max(1),
            cols: second_terminal_area.width.max(1),
        }
    );
    assert_eq!(
        second_active.terminal.screen().size(),
        (second_terminal_size.rows, second_terminal_size.cols)
    );
}

#[test]
fn transcript_user_marker_preserves_indentation_and_tabs() {
    use ratatui::text::Line;
    let _guard = super::super::guarded_fs::forbid_io();
    let input = "\n  first\n\tfoo";
    let prompt = super::super::codex_session::prompt_with_images(input, 0);
    assert_eq!(
        super::super::codex_session::prompt_with_images(input, 1),
        format!("{input} [1 image(s)]")
    );
    assert!(codex_session_answer_marker_event(1, "  \n").is_none());
    for event in [
        codex_session_prompt_marker_event(1, &prompt).unwrap(),
        codex_session_answer_marker_event(1, input).unwrap(),
    ] {
        for width in [12, 12, 5, 1] {
            let render = render_semantic_transcript(
                std::slice::from_ref(&event),
                &TranscriptFoldState::default(),
                ThemePalette::default(),
            );
            let (preview, _) = wrap_artifact_preview(&render.text, &[], &render.messages, width);
            let body = render.selectable_body(width.into());
            let (anchor, focus) = body.select_all_positions().unwrap();
            assert_eq!(
                body.selected_text(super::super::SelectableTextRange { anchor, focus })
                    .unwrap(),
                format!("> {input}")
            );
            if width == 12 {
                assert_eq!(preview.lines[2].to_string().trim_end(), "    foo");
                assert_eq!(
                    Line::from(body.rows[2].spans.clone()).to_string(),
                    "    foo"
                );
                let mut start = focus;
                start.column = 4;
                assert_eq!(body.remap_position(&body, start), Some(start));
                assert_eq!(
                    body.selected_text(super::super::SelectableTextRange {
                        anchor: start,
                        focus
                    })
                    .unwrap(),
                    "foo"
                );
            }
        }
    }
}

#[test]
fn transcript_user_rows_reflow_and_copy_without_visual_padding() {
    use super::super::SelectableTextRange;
    let _guard = super::super::guarded_fs::forbid_io();
    for (palette, shade) in [
        (ThemePalette::default(), 33),
        (ThemePalette::dark(), 29),
        (ThemePalette::light(), 239),
        (ThemePalette::high_contrast(), 12),
    ] {
        assert_eq!(
            user_message_background(palette.composer_bg),
            Color::Rgb(shade, shade, shade)
        );
    }
    assert_eq!(
        user_message_background(Color::Rgb(255, 254, 1)),
        Color::Rgb(255, 255, 13)
    );
    let events = [TranscriptEvent::tool_output(
        Some(crate::artifacts::TRANSCRIPT_HARNESS_ANSWER_METHOD.into()),
        None,
        "> review this long line\n>\n>   > 界nested\n",
    )];
    for width in [8, 8, 32, 3] {
        let render = render_semantic_transcript(
            &events,
            &TranscriptFoldState::default(),
            ThemePalette::default(),
        );
        let (preview, _) = wrap_artifact_preview(&render.text, &[], &render.messages, width);
        let body = render.selectable_body(width.into());
        let (anchor, focus) = body.select_all_positions().unwrap();
        assert_eq!(
            body.selected_text(SelectableTextRange { anchor, focus })
                .unwrap(),
            "> review this long line\n\n  > 界nested"
        );
        assert_eq!(preview.lines.len(), body.rows.len());
        for (line, row) in preview.lines.iter().zip(&body.rows) {
            assert_eq!(line.style.bg, Some(Color::Rgb(33, 33, 33)));
            assert_eq!(line.width(), width as usize);
            assert_eq!(line.to_string().trim_end(), row.text.trim_end());
        }
        if width == 8 {
            assert_eq!(body.rows[1].text, "  this");
        }
    }
}

#[test]
fn transcript_markdown_file_tab_opens_top_aligned() {
    let (_temp, root) = temp_root();
    let file = root.join("transcript.md");
    let lines = (0..80)
        .map(|index| format!("static transcript line {index}  "))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&file, lines).unwrap();
    let mut app = test_app(root);

    app.open_file_tab(file.clone());
    let text = render_to_text(&mut app, 100, 20);

    assert_eq!(file_tab_scroll(&app, &file), Some(0));
    assert!(text.contains("static transcript line 0"), "{text}");
    assert!(!text.contains("static transcript line 79"), "{text}");
}

#[test]
fn codex_session_clicking_outside_transcript_clears_selection() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session.transcript = vec!["selected transcript".to_owned()];
    session.progress.context = Some(crate::agent_progress::Context {
        used: 800,
        capacity: Some(1000),
    });
    app.focus_pane = FocusPane::Main;
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    render_to_text(&mut app, 100, 24);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    assert!(app.codex_session_transcript_selection.is_some());
    let composer = app.layout.composer.expect("embedded composer");

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            composer.x,
            composer.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.codex_session_transcript_selection.is_none());
}

#[test]
fn process_success_exit_auto_closes_after_reader_finished_and_keeps_transcript() {
    let (_temp, root) = temp_root();
    let transcript_path = terminal_transcript_dir(&root).join("git.log");
    fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
    fs::write(&transcript_path, "git-output\n").unwrap();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let mut tab = process_stub(&app.base_dir, "git status");
    tab.transcript_path = transcript_path.clone();
    tab.writer = Some(recording_writer(Arc::new(Mutex::new(Vec::new()))));
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));
    let output_buffer = process_tab_ref(&app, tab_id).output_buffer.clone();

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(PtyExit {
            code: 0,
            signal: None,
            success: true,
        }),
    });

    assert!(app.tabs.iter().any(|tab| tab.id == tab_id));
    let tab = process_tab_ref(&app, tab_id);
    assert!(tab.drain_state.pending_success.is_some());
    assert!(tab.writer.is_none());
    assert!(tab.killer.is_none());
    assert!(tab.master.is_none());
    push_shared_output(&output_buffer, b"late process output\r\n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(
        TuiSessionOutputTarget::Process { tab_id },
    )));
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("late process output"), "{text}");
    app.handle_tui_message(TuiMessage::ProcessPtyReaderFinished {
        tab_id,
        result: Ok(()),
    });

    assert!(!app.tabs.iter().any(|tab| tab.id == tab_id));
    assert!(
        fs::read_to_string(transcript_path)
            .unwrap()
            .contains("git-output")
    );
}

#[test]
fn markdown_reopened_transcript_links_and_heading_scroll() {
    let (_temp, root) = temp_root();
    let directory = root.join("notes");
    fs::create_dir(&directory).unwrap();
    let path = directory.join("transcript.md");
    let source = format!(
        "[jump](#details) [local](guide.md)\n\n{}## Details\n\nDone",
        "more\n\n".repeat(30)
    );
    fs::write(&path, encoded_transcript(&TranscriptEvent::agent(source))).unwrap();
    fs::write(root.join("guide.md"), "Other").unwrap();
    let guide = directory.join("guide.md");
    fs::write(&guide, "Guide").unwrap();
    let mut app = test_app(root);
    app.open_file_tab(path);
    let id = app.active_tab_id();
    for label in ["local", "guide.md", "jump"] {
        let buffer = render_to_buffer(&mut app, 100, 20);
        let (x, y) = text_position(&buffer, label).unwrap();
        assert!(app.activate_document_link(x, y));
        assert!(app.error_message.is_none(), "{:?}", app.error_message);
        if label != "jump" {
            assert_ne!(app.active_tab_id(), id);
            let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
                panic!()
            };
            assert_same_path(&tab.path, &guide);
            app.close_active_tab();
        }
    }
    assert_eq!(app.active_tab_id(), id);
    assert!(render_to_text(&mut app, 100, 20).contains("Details"));
}

fn prepare_report_links(app: &mut TuiApp) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(app, 92, 32);
    }
    app.runtime_tx = None;
    while let Some(message) = rx.blocking_recv() {
        app.handle_tui_message(message);
    }
    render_to_buffer(app, 92, 32);
}

fn click_report_link(app: &mut TuiApp, label: &str) -> Option<String> {
    prepare_report_links(app);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let (x, y) = {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(app, 92, 32);
        text_position(&buffer, label)
            .unwrap_or_else(|| panic!("{label}: {}", buffer_to_text(&buffer)))
    };
    let (calls, recorded) = std::sync::mpsc::channel();
    let input = std::thread::current().id();
    assert!(app.activate_document_link_with(x, y, move |request| {
        assert_ne!(input, std::thread::current().id());
        calls.send(request.clone()).unwrap();
        Ok(())
    }));
    app.runtime_tx = None;
    while let Some(message) = rx.blocking_recv() {
        app.handle_tui_message(message);
    }
    let calls = recorded.into_iter().collect::<Vec<_>>();
    assert!(calls.len() <= 1);
    calls.into_iter().next().map(|r| match r {
        super::super::markdown::navigation::Request::Html(url) => url,
        other => format!("{other:?}"),
    })
}

#[test]
fn markdown_workspace_generated_outputs_live_and_indexed() {
    let (_temp, root) = temp_root();
    let cwd = root.join("nested/chat");
    fs::create_dir_all(&cwd).unwrap();
    for (folder, name) in [
        ("replan-comparison", "original-six"),
        ("Other results", "Résumé #2"),
    ] {
        let dir = root.join(".forgra").join(folder);
        let report = dir.join(format!("{name}.md"));
        let zip = dir.join(format!(
            "{name}.{}",
            if name == "original-six" { "zip" } else { "ZiP" }
        ));
        let mut table = String::from("| Plan | Contents |\n|---|---|\n");
        for i in 1..=6 {
            let child = dir.join(format!("item-{i}"));
            fs::create_dir_all(&child).unwrap();
            fs::write(child.join("replan.md"), format!("Document {i}")).unwrap();
            table.push_str(&format!("| {i} | [entry{i}](item-{i}/replan.md) |\n"));
        }
        fs::write(&report, &table).unwrap();
        fs::write(&zip, b"PK\0\0").unwrap();
        let absolute = |p: &Utf8Path| p.as_str().replace('\\', "/").replace('#', "%23");
        let source = format!(
            "[Comparison](<{}>)\n\n[Download](<{}>)",
            absolute(&report),
            absolute(&zip)
        );
        let mut messages = crate::codex_semantic::AssistantMessages::default();
        let events = source
            .split_inclusive('/')
            .flat_map(|delta| {
                messages.observe(
                    "item/agentMessage/delta",
                    &serde_json::json!({"itemId":"answer","delta":delta}),
                )
            })
            .collect::<Vec<_>>();
        let bytes = events.iter().map(encoded_transcript).collect::<String>();
        let path = root.join("transcript.md");
        fs::write(&path, &bytes).unwrap();
        let mut app = test_app(root.clone());
        clear_startup_tab(&mut app);
        app.set_side_panel_visible(false);
        let mut chat = codex_session_stub("Chat");
        chat.cwd = cwd.clone();
        for event in events {
            super::super::codex_session::append_codex_session_semantic_event(&mut chat, event);
        }
        push_chat_fold_session(&mut app, chat);
        for reopened in [false, true] {
            if reopened {
                app.interactive_sessions.push(InteractiveSessionRecord::new(
                    InteractiveHarness::Codex,
                    "Chat".into(),
                    cwd.clone(),
                    Some(path.clone()),
                    vec![],
                    vec![],
                    1,
                ));
                app.open_file_tab(path.clone());
            }
            let origin = app.active_tab_id();
            prepare_report_links(&mut app);
            let saved = serde_json::to_value(capture_tui_state(&app).tabs).unwrap();
            let records = serde_json::to_value(&app.interactive_sessions).unwrap();
            for label in ["Comparison", report.file_name().unwrap()] {
                assert!(click_report_link(&mut app, label).is_none());
                assert!(
                    matches!(active_tab_kind(&app),Some(MainTabKind::File(f)) if f.path==report&&f.view_mode==FileViewMode::Preview),
                    "{:?}",
                    app.error_message
                );
                let parent = app.active_tab_id();
                for i in 1..=6 {
                    click_report_link(&mut app, &format!("entry{i}"));
                    assert!(
                        matches!(active_tab_kind(&app),Some(MainTabKind::File(f)) if f.content.lines().unwrap()==[format!("Document {i}")]),
                        "{:?}",
                        app.error_message
                    );
                    app.close_active_tab();
                    assert_eq!(app.active_tab_id(), parent);
                }
                app.close_active_tab();
                assert_eq!(app.active_tab_id(), origin);
            }
            for label in ["Download", zip.file_name().unwrap()] {
                assert_eq!(
                    click_report_link(&mut app, label),
                    Some(format!("Registered({zip:?})"))
                );
                assert_eq!(app.active_tab_id(), origin);
            }
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
            assert_eq!(
                serde_json::to_value(&app.interactive_sessions).unwrap(),
                records
            );
            assert_eq!(
                serde_json::to_value(capture_tui_state(&app).tabs).unwrap(),
                saved
            );
        }
    }
}

#[test]
fn markdown_workspace_reports_live_ask_and_reopened_chat() {
    let (_temp, base) = temp_root();
    let root = base.join("Workspace with spaces");
    let cwd = root.join("nested");
    let reports = root.join(".forgra/reports");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&reports).unwrap();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let mut source = format!("[direct](.forgra/tasks/{task}/task.json)\n\n");
    for name in ["plan-review-aed5857b", "plan-quality-aed5857b"] {
        for ext in ["html", "md"] {
            let file = reports.join(format!("{name}.{ext}"));
            fs::write(&file, "[comparison](plan-quality-aed5857b.md)").unwrap();
            source.push_str(&format!(
                "[Open the interactive report](<{}>)\n\n",
                file.as_str().replace('\\', "/")
            ));
        }
    }
    source.push_str(
        "[Open the report with a long label that wraps onto the next line when the chat is narrow relative](.forgra/reports/plan%2Dreview-aed5857b.md)\n\n[blocked](.forgra/tui.json)",
    );
    let event = TranscriptEvent::agent(source);
    let mut session = codex_session_stub("Chat");
    session.cwd = cwd.clone();
    session.semantic_transcript = vec![event.clone()];
    session.semantic_transcript_version = 1;
    push_chat_fold_session(&mut app, session);
    for reopened in [false, true] {
        if reopened {
            let path = root.join("transcript.md");
            fs::write(&path, encoded_transcript(&event)).unwrap();
            let record = InteractiveSessionRecord::new(
                InteractiveHarness::Codex,
                "Chat".into(),
                cwd.clone(),
                Some(path.clone()),
                vec![],
                vec![],
                1,
            );
            app.interactive_sessions.push(record);
            app.open_file_tab(path);
        }
        let origin = app.active_tab_id();
        let saved = capture_tui_state(&app).tabs.len();
        for name in ["plan-review-aed5857b", "plan-quality-aed5857b"] {
            let html = format!("{name}.html");
            let message = click_report_link(&mut app, &html).unwrap();
            assert!(
                message.contains("file:///")
                    && message.contains("Workspace%20with%20spaces")
                    && message.ends_with(&html),
                "{message}"
            );
            assert_eq!(app.active_tab_id(), origin);
            let md = format!("{name}.md");
            click_report_link(&mut app, &md);
            let Some(MainTabKind::File(file)) = active_tab_kind(&app) else {
                panic!("{:?}", app.error_message)
            };
            assert_eq!(file.path, reports.join(md), "{:?}", app.error_message);
            assert_eq!(file.view_mode, FileViewMode::Preview);
            let report = app.active_tab_id();
            click_report_link(&mut app, "comparison");
            assert_ne!(app.active_tab_id(), report);
            assert_eq!(capture_tui_state(&app).tabs.len(), saved);
            app.close_active_tab();
            assert_eq!(app.active_tab_id(), report);
            app.close_active_tab();
            assert_eq!(app.active_tab_id(), origin);
        }
        click_report_link(&mut app, "direct");
        assert_eq!(app.active_tab_id(), origin);
        assert!(app.error_message.take().is_some());
        if !reopened {
            let MainTabKind::CodexSession(chat) =
                &mut app.tab_mut_by_id(origin.unwrap()).unwrap().kind
            else {
                panic!()
            };
            chat.ask = Some(super::super::ask_chat::AskKey { task, sequence: 1 });
        }
        click_report_link(&mut app, "relative");
        assert_ne!(app.active_tab_id(), origin, "{:?}", app.error_message);
        app.close_active_tab();
        click_report_link(&mut app, "blocked");
        assert_eq!(app.active_tab_id(), origin);
        assert!(app.error_message.take().is_some());
    }
}

#[test]
fn markdown_workspace_report_task_permissions() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (id, dir) = write_completed_markdown_result_task(
        &root,
        "plan_implement_review",
        "plan",
        "question",
        "answer",
    );
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut meta = store.read_metadata().unwrap();
    for name in ["implement", "review", "tests", "replan"] {
        let mut step = meta.steps[0].clone();
        step.id = name.into();
        meta.steps.push(step);
    }
    record_test_step_executions(&mut meta);
    store.replace_metadata(&meta).unwrap();
    let reports = root.join(".forgra/reports");
    fs::create_dir_all(&reports).unwrap();
    let report = reports.join("summary.md");
    let mut source = String::new();
    let allowed = [
        "task.json",
        "01-plan/plan.md",
        "01-plan/transcript.md",
        "02-implement/transcript.md",
        "03-review/output.json",
        "04-tests/output.json",
        "05-replan/replan.md",
        "05-replan/transcript.md",
    ];
    let denied = [
        "02-implement/plan.md",
        "01-plan/output.json",
        "99-plan/plan.md",
        "03-review/secret.md",
        "05-replan/prompt.md",
    ];
    for (idx, name) in allowed.iter().chain(&denied).enumerate() {
        let path = dir.join(name);
        if *name != "task.json" {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let content = if name.ends_with("transcript.md") {
                encoded_transcript(&TranscriptEvent::agent("sample"))
            } else {
                "{}".to_owned()
            };
            fs::write(path, content).unwrap();
        }
        source.push_str(&format!("[item{idx}](../tasks/{id}/{name})  \n"));
    }
    let (_foreign, other) = temp_root();
    let outside = other.join(".forgra/reports/other.md");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    fs::write(&outside, "other").unwrap();
    create_file_symlink_if_supported(&outside, &reports.join("escape.md"));
    source.push_str(&format!(
        "[escape](escape.md) [foreign](<{outside}>) [internal](../tui.json)"
    ));
    fs::write(&report, source).unwrap();
    app.open_file_tab(report);
    let origin = app.active_tab_id();
    for (idx, name) in allowed.iter().enumerate() {
        click_report_link(&mut app, &format!("item{idx}"));
        let Some(MainTabKind::File(file)) = active_tab_kind(&app) else {
            panic!()
        };
        assert_eq!(file.path, dir.join(name), "{:?}", app.error_message);
        assert_eq!(file.link_origin, origin);
        assert_eq!(
            file.transcript_max_scroll.is_some(),
            name.ends_with("transcript.md")
        );
        app.close_active_tab();
        assert_eq!(app.active_tab_id(), origin);
    }
    for label in [
        "item8", "item9", "item10", "item11", "item12", "escape", "foreign", "internal",
    ] {
        click_report_link(&mut app, label);
        assert_eq!(app.active_tab_id(), origin, "{label}");
        assert!(app.error_message.take().is_some());
    }
    fs::write(
        dir.join("05-replan/replan.md"),
        vec![0; FILE_SIZE_LIMIT as usize + 1],
    )
    .unwrap();
    assert!(click_report_link(&mut app, "item6").is_none());
    assert_eq!(app.active_tab_id(), origin);
    assert!(app.error_message.take().is_some());
    let ordinary = root.join(".forgra/replan-comparison/summary.md");
    fs::create_dir_all(ordinary.parent().unwrap()).unwrap();
    fs::write(&ordinary, format!("[denied](../tasks/{id}/task.json)")).unwrap();
    app.open_file_tab(ordinary);
    let other = app.active_tab_id();
    assert!(click_report_link(&mut app, "denied").is_none());
    assert_eq!(app.active_tab_id(), other);
    assert!(app.error_message.take().is_some());
    app.close_active_tab();
    fs::write(store.metadata_path(), "{}").unwrap();
    click_report_link(&mut app, "item0");
    assert_eq!(app.active_tab_id(), origin);
    assert!(app.error_message.is_some());
}

#[test]
fn workflow_transcript_activity_crosses_section_in_both_artifacts_views() {
    let mut text = String::new();
    for method in ["workflow/stdout", "workflow/stdout", "approval"] {
        text.push_str(&encoded_transcript(&TranscriptEvent::tool_output(
            Some(method.into()),
            None,
            format!("intro {method}"),
        )));
    }
    let mut offsets = Vec::new();
    for i in 1..=444 {
        if i == 282 {
            text.push_str(&encoded_transcript(&TranscriptEvent::context_compaction()));
        }
        offsets.push(text.len());
        for status in ["running", "completed"] {
            text.push_str(&encoded_transcript(
                &TranscriptEvent::tool_output(
                    Some("acp/tool".into()),
                    Some(format!("operation-{i}")),
                    if i == 253 && status == "completed" {
                        "x".repeat(64 * 1024) + "last detail page"
                    } else {
                        format!("output-{i}-{status}")
                    },
                )
                .with_item_id(Some(format!("id-{i}")))
                .with_status(Some(status.into())),
            ));
        }
    }
    for live in [true, false] {
        let (_temp, root) = temp_root();
        let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
        write_test_execution_transcript(&store, "plan", &text);
        let path = store.transcript_artifact_path("plan");
        let mut app = test_app(root);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let id = if live {
            let (key, tab) = seed_active_task_tab(&mut app, "test");
            app.runtime_tx = Some(tx);
            let state = &mut app.active_tasks.get_mut(&key).unwrap().semantic_transcript;
            state.bind("plan".into(), Some(path.clone()), None);
            state.boundary = text.len() as u64;
            app.request_step_history(key, Default::default());
            tab
        } else {
            let task = run.metadata.id;
            app.recent_tasks = vec![run];
            app.open_dashboard_task_step_output_tab(task, "plan");
            let tab = app.active_tab_id().unwrap();
            app.set_task_output_focus(tab, TaskOutputFocus::Content);
            app.runtime_tx = Some(tx);
            tab
        };
        let _guard = super::super::guarded_fs::forbid_io();
        let render = |app: &mut TuiApp| render_to_text(app, 140, 32);
        let mut publish = |app: &mut TuiApp| loop {
            let message = rx.blocking_recv().unwrap();
            let loaded = matches!(
                message,
                TuiMessage::StepHistory(..) | TuiMessage::TranscriptLoaded(..)
            );
            app.handle_tui_message(message);
            if loaded {
                break;
            }
            render(app);
        };
        render(&mut app);
        publish(&mut app);
        let collapsed = render(&mut app);
        for needle in [
            "281 other tools",
            "Context compacted",
            "163 other tools",
            "intro workflow",
        ] {
            assert!(collapsed.contains(needle), "{live} {collapsed}");
        }
        app.toggle_transcript_fold(id, FoldId::Group(offsets[0]));
        render(&mut app);
        publish(&mut app);
        render(&mut app);
        let scroll = |app: &mut TuiApp, direction, amount| {
            if live {
                app.scroll_task_transcript_by_id(id, direction, amount);
            } else {
                app.scroll_task_output_content_by_id(id, direction, amount);
            }
        };
        scroll(&mut app, 1, 250);
        let before = render(&mut app);
        assert!(
            before.contains("operation-253") && before.contains("operation-254"),
            "{live} {before}"
        );
        scroll(&mut app, -1, 3);
        let after = render(&mut app);
        let row = |text: &str| {
            text.lines()
                .position(|line| line.contains("operation-254"))
                .unwrap()
        };
        assert_eq!(row(&after), row(&before) + 3);

        // Cross the first output page while its read is still outstanding.
        app.toggle_transcript_fold(id, FoldId::Call(offsets[252]));
        render(&mut app);
        scroll(&mut app, 1, 2000);
        publish(&mut app);
        let edge = render(&mut app);
        assert!(edge.contains("operation-253"), "{live} {edge}");
        assert!(!edge.contains("operation-254"), "{live} {edge}");
        scroll(&mut app, 1, 1);
        render(&mut app);
        // The backward input arrives before the second page is published.
        scroll(&mut app, -1, 1);
        publish(&mut app);
        let last = render(&mut app);
        assert!(last.contains("last detail page"), "{live} {last}");
        let pending = if live {
            app.transcript_fold_states[&id].page_jump
        } else {
            app.task_artifact_views[&id][&path].folds.page_jump
        };
        assert_eq!(pending, Some((offsets[252], false)), "{live}");
        publish(&mut app);
        let returned = render(&mut app);
        assert!(returned.contains("operation-253") && returned.contains("xxxxxxxx"));
        assert!(!returned.contains("operation-254"));
    }
}

#[test]
fn workflow_transcript_new_output_tracks_logical_suffix_and_replacements() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let call = |status: &str| {
        encoded_transcript(
            &TranscriptEvent::tool_output(Some("acp/tool".into()), Some("above".into()), "")
                .with_item_id(Some("call".into()))
                .with_status(Some(status.into())),
        )
    };
    let notice = |s: &str| {
        encoded_transcript(&TranscriptEvent::tool_output(
            Some("warning".into()),
            None,
            s,
        ))
    };
    let mut data = call("running")
        + &notice("middle").repeat(60)
        + &notice("old text")
        + &notice("more").repeat(1200);
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .semantic_transcript
        .bind("plan".into(), Some(path.clone()), None);
    app.transcript_fold_states
        .entry(tab)
        .or_default()
        .workflow_edge(false);
    let mut refresh = |app: &mut TuiApp, data: &str| {
        fs::write(&path, data).unwrap();
        app.active_tasks
            .get_mut(&key)
            .unwrap()
            .semantic_transcript
            .boundary = data.len() as u64;
        let _guard = super::super::guarded_fs::forbid_io();
        app.request_step_history(key, app.transcript_fold_states[&tab].clone());
        while app.active_tasks[&key].semantic_transcript.request.is_some() {
            app.handle_tui_message(rx.blocking_recv().unwrap());
        }
        render_to_text(app, 120, 20)
    };
    refresh(&mut app, &data);
    app.scroll_task_transcript_by_id(tab, 1, 10);
    assert!(!render_to_text(&mut app, 120, 20).contains("New output"));
    data += &call("failed");
    let late = refresh(&mut app, &data);
    assert!(!late.contains("New output"), "{late}");
    data = data.replace("old text", "new text");
    let replaced = refresh(&mut app, &data);
    assert!(replaced.contains("New output"), "{replaced}");
    app.transcript_fold_states
        .get_mut(&tab)
        .unwrap()
        .workflow_edge(true);
    assert!(!refresh(&mut app, &data).contains("New output"));
    app.transcript_fold_states
        .get_mut(&tab)
        .unwrap()
        .workflow_edge(false);
    assert!(!refresh(&mut app, &data).contains("New output"));
    data += &notice("remote");
    assert!(refresh(&mut app, &data).contains("New output"));
}

#[test]
fn workflow_transcript_recovered_history_consumes_home_and_end() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let data = format!(
        "\n{}",
        encoded_transcript(&TranscriptEvent::agent(format!(
            "first recovered\n\n{}last recovered",
            "middle\n\n".repeat(60)
        )))
    );
    fs::write(&path, &data).unwrap();
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let live = &mut app.active_tasks.get_mut(&key).unwrap().semantic_transcript;
    live.bind("plan".into(), Some(path), None);
    live.boundary = data.len() as u64;
    let _guard = super::super::guarded_fs::forbid_io();
    app.request_step_history(key, Default::default());
    app.handle_task_transcript_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    while app.active_tasks[&key].semantic_transcript.request.is_some() {
        app.handle_tui_message(rx.blocking_recv().unwrap());
    }
    assert!(
        app.active_tasks[&key]
            .semantic_transcript
            .history
            .as_ref()
            .unwrap()
            .window
            .is_none()
    );
    let first = render_to_text(&mut app, 120, 20);
    assert!(
        first.contains("first recovered") && !first.contains("last recovered"),
        "{first}"
    );
    for (code, needle) in [
        (KeyCode::End, "last recovered"),
        (KeyCode::Home, "first recovered"),
    ] {
        app.handle_task_transcript_key(KeyEvent::new(code, KeyModifiers::NONE));
        let text = render_to_text(&mut app, 120, 20);
        assert!(text.contains(needle), "{tab} {text}");
        assert!(app.active_tasks[&key].semantic_transcript.request.is_none());
    }
}

#[test]
fn workflow_transcript_mixed_live_calls_translate_only_the_suffix() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let call = |id: &str| {
        TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some(id.into()),
            format!("{id} body"),
        )
        .with_item_id(Some(id.into()))
    };
    let prefix = encoded_transcript(&call("indexed"));
    let suffix = [TranscriptEvent::agent("between"), call("fallback")];
    let saved_id = prefix.len() + encoded_transcript(&suffix[0]).len();
    let live_id = prefix.len() + 1;
    fs::write(
        &path,
        format!(
            "{prefix}{}{}",
            encoded_transcript(&suffix[0]),
            encoded_transcript(&suffix[1])
        ),
    )
    .unwrap();
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let live = &mut app.active_tasks.get_mut(&key).unwrap().semantic_transcript;
    live.bind("plan".into(), Some(path.clone()), None);
    live.boundary = prefix.len() as u64;
    for event in suffix {
        live.append_event(event, path.as_str());
    }
    let _guard = super::super::guarded_fs::forbid_io();
    app.request_step_history(key, Default::default());
    app.handle_tui_message(rx.blocking_recv().unwrap());
    let state = app.transcript_fold_states.entry(tab).or_default();
    for offset in [0, live_id] {
        state.toggle(FoldId::Group(offset));
        state.toggle(FoldId::Call(offset));
    }
    assert!(render_to_text(&mut app, 120, 24).contains("fallback body"));
    let state = app.transcript_fold_states.get_mut(&tab).unwrap();
    state.anchor = Some((FoldId::Call(live_id), 3));
    state.paused_top = Some(4);
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .semantic_transcript
        .boundary = saved_id as u64;
    app.save_live_transcript_view(key);
    let area = Rect::new(0, 0, 120, 24);
    app.task_artifact_preview(tab, &path, area);
    loop {
        let message = rx.blocking_recv().unwrap();
        let loaded = matches!(message, TuiMessage::TranscriptLoaded(..));
        app.handle_tui_message(message);
        if loaded {
            break;
        }
    }
    let text = app.task_artifact_preview(tab, &path, area).text.to_string();
    assert!(
        text.contains("indexed body") && text.contains("fallback body"),
        "{text}"
    );
    let saved = &app.task_artifact_views[&tab][&path].folds;
    assert_eq!(saved.selected, Some(FoldId::Call(saved_id)));
    assert_eq!(saved.anchor, Some((FoldId::Call(saved_id), 3)));
    assert_eq!(saved.pages[&usize::MAX], saved_id);
    assert!(!saved.is_expanded(FoldId::Call(live_id)));
}

#[test]
fn workflow_transcript_live_failed_refresh_retries_and_rejects_retired_result() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let first = encoded_transcript(&TranscriptEvent::agent("retained body"));
    fs::write(&path, &first).unwrap();
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let state = &mut app.active_tasks.get_mut(&key).unwrap().semantic_transcript;
    state.bind("plan".into(), Some(path.clone()), None);
    state.boundary = first.len() as u64;
    app.request_step_history(key, Default::default());
    app.handle_tui_message(rx.blocking_recv().unwrap());
    fs::write(&path, "").unwrap();
    app.request_step_history(key, Default::default());
    app.handle_tui_message(rx.blocking_recv().unwrap());
    assert!(
        app.active_tasks[&key]
            .semantic_transcript
            .retry_history
            .is_some()
    );
    fs::write(&path, &first).unwrap();
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .semantic_transcript
        .retry_history = Some(std::time::Instant::now());
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 130, 26).contains("retained body"));
    assert!(app.active_tasks[&key].semantic_transcript.request.is_some());
    let delayed = rx.blocking_recv().unwrap();
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .semantic_transcript
        .bind("implement".into(), None, None);
    app.handle_tui_message(delayed);
    assert!(app.active_tasks[&key].semantic_transcript.history.is_none());
    assert!(!render_to_text(&mut app, 130, 26).contains("retained body"));
    assert_eq!(app.active_tab_id(), Some(tab));
}

#[test]
fn workflow_steering_inline_editor_is_disk_free_on_cold_and_warm_frames() {
    use crate::tui::composer::steering::Action;
    use crate::workflow_steering::{Turn, fixture, test_request};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let task = uuid::Uuid::new_v4();
    let mut request = test_request(&root, HarnessKind::Codex);
    let (rx, _events) = fixture(&mut request, task, &root);
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.task_id = Some(task);
    active.steering = Some(rx);
    active.append_semantic_transcript_event(
        "ask",
        TranscriptEvent::agent(numbered_lines("line", 80)),
    );
    let mut turn = Turn::open(&request, "session", "turn", None, true).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.focus_pane = FocusPane::Main;
    app.set_task_output_focus(tab, TaskOutputFocus::Content);
    app.composer.set_prompt("separate draft".into());
    let press = |app: &mut TuiApp, key| {
        app.handle_key(key, &tx, &logs).unwrap();
    };
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let hit = |app: &TuiApp, action| {
        app.layout
            .task_output_action_hits
            .iter()
            .find(|h| h.action == TaskOutputAction::Steering(action))
            .copied()
            .unwrap()
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 126, 34);
    let open = app
        .layout
        .task_output_action_hits
        .iter()
        .find(|h| matches!(h.action, TaskOutputAction::Steering(Action::Open(_))))
        .unwrap()
        .area;
    assert_eq!(open.width, 5);
    assert_eq!(buffer[(open.x, open.y)].symbol(), "S");
    assert!(
        buffer[(open.x, open.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    assert!(
        !buffer[(open.x + 1, open.y)]
            .modifier
            .contains(Modifier::UNDERLINED)
    );
    let content = app
        .layout
        .main_content_hits
        .iter()
        .find(|h| matches!(h.kind, MainContentHitKind::TaskOutputContent))
        .unwrap()
        .area;
    assert_eq!(open.y, content.bottom());
    assert_eq!(open.right() + 1, content.right());
    app.handle_task_transcript_key(plain(KeyCode::Up));
    render_to_buffer(&mut app, 126, 34);
    let scroll = active_task_tab_scroll(&app);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        open.right() - 1,
        open.y,
    ));
    render_to_buffer(&mut app, 126, 34);
    let first = hit(&app, Action::Prompt).area;
    assert_eq!(first.height, COMPOSER_PROMPT_ROWS);
    press(&mut app, plain(KeyCode::Char('a')));
    press(&mut app, shift_key(KeyCode::Enter));
    app.handle_paste("second").unwrap();
    press(&mut app, plain(KeyCode::Left));
    press(&mut app, plain(KeyCode::Char('!')));
    turn.pause(true);
    let paused = render_to_text(&mut app, 126, 34);
    assert!(paused.contains("secon!d"), "{paused}");
    assert!(!hit(&app, Action::Send).enabled);
    press(&mut app, plain(KeyCode::Enter));
    assert!(turn.try_recv().is_none());
    turn.pause(false);
    render_to_buffer(&mut app, 126, 34);
    let send = hit(&app, Action::Send).area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        send.x,
        send.y,
    ));
    let sent = turn.try_recv().unwrap();
    assert_eq!(sent.prompt, "a\nsecon!d");
    assert!(turn.dispatch(sent.id));
    turn.finish(sent.id, crate::acp::Delivery::Accepted);
    assert_eq!(active_task_tab_scroll(&app), scroll);
    assert_eq!(active_task_tab_follow_tail(&app), Some(false));
    press(&mut app, shift_key(KeyCode::Char('S')));
    app.handle_paste(&"wrapped ".repeat(65)).unwrap();
    render_to_buffer(&mut app, 126, 34);
    assert!(hit(&app, Action::Prompt).area.height > first.height);
    for (width, height) in [(44, 20), (18, 12), (110, 28)] {
        let _ = render_to_buffer(&mut app, width, height);
    }
    drop(turn);
    let ended = render_to_text(&mut app, 126, 34);
    assert!(ended.contains("Turn ended"), "{ended}");
    press(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().unwrap(), "wrapped ".repeat(65));
    press(&mut app, plain(KeyCode::Esc));
    assert!(!render_to_text(&mut app, 126, 34).contains("Turn ended"));
    assert_eq!(app.composer.prompt, "separate draft");
}

#[test]
fn workflow_steering_recovery_survives_detach_without_crossing_turns() {
    use crate::workflow_steering::{Turn, fixture, test_request};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let (run, store) = active_transcript_recent_task(&root, &[("ask", StepStatus::Running)]);
    store.write_prompt("ask", "original prompt").unwrap();
    write_test_execution_transcript(
        &store,
        "ask",
        &encoded_transcript(&TranscriptEvent::agent("working")),
    );
    let mut req = test_request(&root, HarnessKind::Codex);
    let (rx, _events) = fixture(&mut req, run.metadata.id, &root);
    attach_active_task_tab_to_recent_task(&mut app, key, run);
    app.active_tasks.get_mut(&key).unwrap().steering = Some(rx);
    let mut turn = Turn::open(&req, "session", "first", None, true).unwrap();
    app.focus_pane = FocusPane::Main;
    let (tx, _) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let press = |app: &mut TuiApp, key| {
        app.handle_key(key, &tx, &logs).unwrap();
    };
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let screen = render_to_text(&mut app, 136, 35);
    assert!(screen.contains("Steer"), "{screen}");
    let state = app.task_output_state_for_tab(tab).unwrap();
    let artifact = state
        .entries
        .iter()
        .position(|entry| matches!(entry, TaskOutputEntry::File { .. }))
        .unwrap();
    press(&mut app, shift_key(KeyCode::Char('S')));
    app.handle_paste("discard this").unwrap();
    app.activate_task_output_index(tab, artifact);
    assert!(!app.steering_editor_focused());
    app.activate_task_output_index(tab, state.selected_output);
    press(&mut app, shift_key(KeyCode::Char('S')));
    app.handle_paste("unchanged").unwrap();
    press(&mut app, enter);
    let first = turn.try_recv().unwrap();
    assert!(turn.dispatch(first.id));
    turn.finish(first.id, crate::acp::Delivery::Unconfirmed);
    app.close_tab_by_id(tab);
    app.open_active_task_tab();
    app.focus_pane = FocusPane::Main;
    assert!(render_to_text(&mut app, 136, 35).contains("Recover"));
    press(&mut app, ctrl_key('r'));
    assert!(render_to_text(&mut app, 136, 35).contains("may already"));
    press(&mut app, enter);
    assert!(turn.try_recv().is_none());
    press(&mut app, enter);
    let retry = turn.try_recv().unwrap();
    assert_ne!(first.id, retry.id);
    assert_eq!(retry.prompt, "unchanged");
    turn.finish(retry.id, crate::acp::Delivery::NotSent);
    drop(turn);
    let mut next = Turn::open(&req, "session", "next", None, true).unwrap();
    press(&mut app, ctrl_key('r'));
    press(&mut app, enter);
    press(&mut app, enter);
    assert!(next.try_recv().is_none());
    assert!(render_to_text(&mut app, 136, 35).contains("Turn ended"));
    press(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().unwrap(), "unchanged");
}

#[test]
fn workflow_steering_indexed_replay_and_copy_update_the_original_row() {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let marker = |name: &str, body: &str| {
        TranscriptEvent::tool_output(Some("forgra/steer".into()), Some(name.into()), body)
            .with_item_id(Some("id".into()))
    };
    let mut events = vec![marker("Steering", "Steering - change")];
    events.extend((0..300).map(|i| TranscriptEvent::agent(format!("body {i}\n"))));
    events.push(marker("AcceptedCorrection", "change\ntests [1 image(s)]"));
    let mut log = String::new();
    for event in &events {
        log.push_str(&encoded_transcript(event));
    }
    fs::write(&path, log).unwrap();
    let folds = TranscriptFoldState::default();
    let source = indexed_history(&path, &folds, true, None).unwrap().unwrap();
    let copy = copy_history(&source, &folds, InteractiveHarness::Codex, None).unwrap();
    for text in [copy, fully_expanded_semantic_transcript_text(&events)] {
        assert_eq!(text.matches("change").count(), 1, "{text}");
        assert!(text.contains("↪ change\ntests [1 image(s)]"), "{text}");
        assert!(text.find("change").unwrap() < text.find("body 0").unwrap());
    }
}

#[test]
fn workflow_steering_live_placeholder_tracks_the_exact_execution_after_turn_end() {
    use crate::workflow_steering::{Turn, fixture, test_request};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let task = uuid::Uuid::new_v4();
    let mut request = test_request(&root, HarnessKind::Codex);
    let (rx, _events) = fixture(&mut request, task, &root);
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.task_id = Some(task);
    active.steering = Some(rx);
    let bind = |app: &mut TuiApp, path: &str| {
        app.active_tasks
            .get_mut(&key)
            .unwrap()
            .semantic_transcript
            .bind("ask".into(), Some(root.join(path)), None);
    };
    let mut turn = Turn::open(&request, "s", "t", None, true).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    app.focus_pane = FocusPane::Main;
    app.set_task_output_focus(tab, TaskOutputFocus::Content);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let open = shift_key(KeyCode::Char('S'));
    bind(&mut app, "02-ask/transcript.md");
    assert!(!app.workflow_steering_key(open));
    bind(&mut app, "01-ask/transcript.md");
    assert!(app.workflow_steering_key(open));
    app.handle_paste("keep this").unwrap();
    assert!(app.workflow_steering_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
    let request = turn.try_recv().unwrap();
    assert!(turn.dispatch(request.id));
    drop(turn);
    assert!(render_to_text(&mut app, 124, 32).contains("Recover"));
    assert!(app.workflow_steering_key(ctrl_key('r')));
    assert!(app.workflow_steering_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
    let screen = render_to_text(&mut app, 124, 32);
    assert!(
        screen.contains("Turn ended") && screen.contains("keep this"),
        "{screen}"
    );
    let frame = render_to_buffer(&mut app, 124, 32);
    let (x, y) = text_position(&frame, "keep this").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Right), x, y));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("keep"));
    assert!(app.workflow_steering_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    bind(&mut app, "02-ask/transcript.md");
    assert!(!app.workflow_steering_key(ctrl_key('r')));
}

#[tokio::test]
async fn workflow_steering_image_only_and_unsupported_paste_preserve_the_draft() {
    use crate::workflow_steering::{Turn, fixture, test_request};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (key, tab) = seed_active_task_tab(&mut app, "test");
    let task = uuid::Uuid::new_v4();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.focus_pane = FocusPane::Main;
    let press = |app: &mut TuiApp, key| {
        app.handle_key(key, &tx, &logs).unwrap();
    };
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    for kind in [HarnessKind::Muse, HarnessKind::Codex] {
        let mut request = test_request(&root, kind);
        let (subscription, _events) = fixture(&mut request, task, &root);
        let active = app.active_tasks.get_mut(&key).unwrap();
        active.task_id = Some(task);
        active.steering = Some(subscription);
        let supported = kind == HarnessKind::Codex;
        let mut turn = Turn::open(&request, "session", "turn", None, supported).unwrap();
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.set_task_output_focus(tab, TaskOutputFocus::Content);
        press(&mut app, shift_key(KeyCode::Char('S')));
        set_test_clipboard_image(None);
        set_clipboard_text("unrelated clipboard text").unwrap();
        app.handle_paste("").unwrap();
        let msg = receive_tui_message(&mut rx).await;
        assert!(matches!(&msg, TuiMessage::SteeringPaste(_, Err(_))));
        app.handle_tui_message(msg);
        take_test_clipboard_text();
        if !supported {
            app.handle_paste("keep my text").unwrap();
        }
        set_test_clipboard_image(Some(tiny_clipboard_image()));
        press(&mut app, ctrl_key('v'));
        if !supported {
            app.handle_paste(" while preparing").unwrap();
            press(&mut app, plain(KeyCode::Enter));
            assert!(turn.try_recv().is_none());
        }
        loop {
            let msg = receive_tui_message(&mut rx).await;
            let pasted = matches!(msg, TuiMessage::SteeringPaste(..));
            app.handle_tui_message(msg);
            if pasted {
                break;
            }
        }
        let text = render_to_text(&mut app, 120, 32);
        if supported {
            assert!(text.contains("image-1.png"), "{text}");
        } else {
            assert!(app.error_message.as_deref().unwrap().contains("text only"));
            assert!(text.contains("text only"), "{text}");
            assert!(text.contains("keep my text"));
        }
        press(&mut app, plain(KeyCode::Enter));
        drop(_guard);
        let correction = turn.try_recv().unwrap();
        if supported {
            assert!(correction.prompt.is_empty());
            assert_eq!(correction.images.len(), 1);
            let path = &correction.images[0].path;
            assert!(path.exists());
            set_test_clipboard_image(None);
            copy_png(&fs::read(path).unwrap()).unwrap();
            assert_eq!(
                read_clipboard_image_content().unwrap(),
                Some(ClipboardContent::Image(tiny_clipboard_image()))
            );
            assert!(turn.dispatch(correction.id));
            drop(turn);
            assert!(!path.exists());
        } else {
            assert_eq!(correction.prompt, "keep my text while preparing");
            assert!(correction.images.is_empty());
        }
    }
}
