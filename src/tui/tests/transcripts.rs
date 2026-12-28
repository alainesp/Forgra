use super::*;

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
