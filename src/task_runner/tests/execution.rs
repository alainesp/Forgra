use super::*;

#[test]
fn image_history_validation_rejects_payloads_without_echoing_them() -> Result<()> {
    let step = mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])?;
    for path in [
        json!("data:image/png;base64,privatepayload"),
        json!({"nested":{"type":"image","bytes":[241,242],"data":"privatepayload"}}),
        json!("../ordinary"),
    ] {
        let mut value = json!({"summary":"ok","validation_summary":"ok","changed_files":[path]});
        let error = validate_step_json(&step, &mut value, &WorkflowOutputSemanticContext::empty())
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed_files"), "{error}");
        assert!(!error.contains("241") && !error.contains("privatepayload"));
        assert_eq!(error.contains("ordinary"), path == "../ordinary");
    }
    Ok(())
}

#[tokio::test]
async fn graph_execution_emits_running_event_before_step_started() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);
    let (event_sender, mut events) = mpsc::unbounded_channel();
    let outcome = runner
        .start_controlled(
            "readonly",
            workflow_input(&target, "test"),
            1,
            TaskControl {
                event_sender: Some(event_sender),
                ..TaskControl::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    let mut collected = Vec::new();
    while let Ok(event) = events.try_recv() {
        collected.push(event);
    }
    let running_index = collected
        .iter()
        .position(
            |event| matches!(event, TaskEvent::Running { task_id } if *task_id == outcome.task_id),
        )
        .expect("running event");
    let step_started_index = collected
        .iter()
        .position(
            |event| matches!(event, TaskEvent::StepStarted { task_id, .. } if *task_id == outcome.task_id),
        )
        .expect("step started event");
    assert!(running_index < step_started_index, "{collected:?}");
}

#[test]
fn step_started_transcript_boundary_is_stable_across_later_appends() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .append_attempt_transcript_event("plan", 1, &TranscriptEvent::agent("persisted "))
        .unwrap();

    let path = store.attempt_transcript_artifact_path("plan", 1);
    let boundary = fs::metadata(&path).unwrap().len() as usize;
    store
        .append_attempt_transcript_event("plan", 1, &TranscriptEvent::agent("live"))
        .unwrap();

    assert_eq!(
        crate::artifacts::decode_transcript_events(&fs::read_to_string(&path).unwrap()[..boundary])
            .unwrap(),
        Some(vec![TranscriptEvent::agent("persisted ")])
    );
    let source = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1)).unwrap();
    assert_eq!(
        crate::artifacts::decode_transcript_events(&source).unwrap(),
        Some(vec![TranscriptEvent::agent("persisted live")])
    );
}

#[tokio::test]
async fn workflow_test_commands_apply_project_environment() {
    let (_temp, root) = temp_utf8_dir();
    let environment =
        crate::project_environment::ProjectCommandEnvironment::for_test_fingerprint("runner-env");
    let result = run_test_commands(
        &root,
        &[environment_assert_command("runner-env")],
        &CancellationToken::new(),
        &environment,
        TestRunOptions::workflow(DEFAULT_TEST_TIMEOUT),
        |_| Ok(()),
    )
    .await
    .unwrap();

    assert!(result.passed, "{result:?}");
}

#[test]
fn repeated_test_batches_in_one_attempt_keep_distinct_items_and_raw_output() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let control = TaskControl::default();
    let command = vec!["example".to_owned()];
    let output = "\x1b[32mgreen\x1b[0m\rprogress";
    for _ in 0..2 {
        let mut record = test_progress_recorder(&store, &control, "tests", 1).unwrap();
        record(TestCommandProgress::Started {
            index: 0,
            command: command.clone(),
        })
        .unwrap();
        record(TestCommandProgress::Finished {
            index: 0,
            result: TestCommandResult {
                command: command.clone(),
                status_code: Some(0),
                success: true,
                stdout: output.to_owned(),
                stderr: String::new(),
            },
        })
        .unwrap();
    }
    let source = fs::read_to_string(store.attempt_transcript_artifact_path("tests", 1)).unwrap();
    let events = crate::artifacts::decode_transcript_events(&source)
        .unwrap()
        .unwrap();
    assert_eq!(events.len(), 4);
    assert_ne!(events[0].item_id(), events[2].item_id());
    for event in &events {
        assert_eq!(
            event.metadata().method.as_deref(),
            Some("forgra/test-command")
        );
        assert!(event.item_id().unwrap().starts_with("test:"));
    }
    for pair in events.as_chunks::<2>().0 {
        assert_eq!(pair[0].item_id(), pair[1].item_id());
        assert_eq!(pair[1].body(), output);
    }
}

#[test]
fn step_log_buffer_keeps_command_logs_and_adds_only_the_summary_to_transcript_segments() {
    let mut logs = StepLogBuffer::default();

    logs.push_tests(&RunTestsResult {
        passed: false,
        summary: "tests failed".to_owned(),
        commands: vec![TestCommandResult {
            command: vec!["cargo".to_owned(), "test".to_owned()],
            status_code: Some(1),
            success: false,
            stdout: "stdout chunk".to_owned(),
            stderr: "stderr chunk".to_owned(),
        }],
    });

    assert_eq!(
        logs.stdout,
        "tests failed\ntest: cargo test\nstdout chunk\n"
    );
    assert_eq!(logs.stderr, "stderr chunk\n");
    assert_eq!(logs.segments.len(), 1);
    assert_eq!(logs.segments[0].kind, TranscriptStreamKind::Stdout);
    assert_eq!(logs.segments[0].text, "tests failed\n");
}

#[test]
fn final_response_transcript_dedup_uses_current_stream_capture_only() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let response = HarnessResponse {
        stdout: "repeated output\n".to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: None,
        user_question: None,
        actual_invocation: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
    };

    store
        .append_attempt_transcript_segment(
            "implement",
            1,
            TranscriptStreamKind::Stdout,
            "repeated output\n",
        )
        .unwrap();
    append_response_transcript_segments_if_not_streamed(
        &store,
        "implement",
        1,
        &TranscriptStreamCapture::default(),
        &response,
    )
    .unwrap();
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(transcript.matches("repeated output\n").count(), 2);

    let mut current_invocation_stream = TranscriptStreamCapture::default();
    current_invocation_stream.push(TranscriptStreamKind::Stdout, "repeated output\n");
    append_response_transcript_segments_if_not_streamed(
        &store,
        "implement",
        1,
        &current_invocation_stream,
        &response,
    )
    .unwrap();
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(transcript.matches("repeated output\n").count(), 2);
}

#[test]
fn markdown_validation_requires_typed_markdown_output() {
    let step = Step::harness_markdown(
        "notes",
        HarnessKind::FakeCodex,
        "notes",
        Vec::new(),
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let response = HarnessResponse {
        stdout: "# Plan\n- stdout only\n".to_owned(),
        stderr: String::new(),
        final_prompt: None,
        output: None,
        user_question: None,
        actual_invocation: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
    };

    let error =
        validate_response(&step, &response, &WorkflowOutputSemanticContext::empty()).unwrap_err();

    assert!(format!("{error:#}").contains("harness did not return markdown output"));
}

#[test]
fn unstreamed_transcript_fallback_uses_bounded_log_tail() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .ensure_attempt_transcript_artifact("implement", 1)
        .unwrap();

    let stdout = format!(
        "log-start\n{}\nlog-tail\n",
        "x".repeat(HARNESS_OUTPUT_TAIL_CAP + 8192)
    );
    store.write_logs("implement", &stdout, "").unwrap();

    append_harness_log_transcript_segments_if_not_streamed(
        &store,
        "implement",
        1,
        &TranscriptStreamCapture::default(),
    )
    .unwrap();

    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert!(transcript.contains("log-tail"));
    assert!(!transcript.contains("log-start"));
    assert!(transcript.len() < HARNESS_OUTPUT_TAIL_CAP + 16 * 1024);
    assert_eq!(
        fs::read_to_string(store.stdout_path("implement")).unwrap(),
        stdout
    );
}

#[test]
fn workflow_image_attachment_retention_rejects_untrusted_absolute_sources() {
    let (_temp, root) = temp_utf8_dir();
    let source = root.join("source.png");
    fs::write(&source, b"png-bytes").unwrap();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "inspect".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: vec![HarnessImageAttachment {
                name: "source.png".to_owned(),
                path: source,
                mime_type: "image/png".to_owned(),
                width: 10,
                height: 12,
                size_bytes: 9,
            }],
        }),
        TaskKind::Workflow,
        1,
    );
    let store = ArtifactStore::create(&root, &metadata).unwrap();

    let error = retain_workflow_input_image_attachments(&store, &mut metadata)
        .expect_err("untrusted absolute image source should be rejected");

    assert!(
        error.to_string().contains("escapes allowed root"),
        "{error:#}"
    );
}

#[test]
fn workflow_image_attachments_for_request_rejects_forged_retained_metadata() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "inspect".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: vec![HarnessImageAttachment {
                name: "source.png".to_owned(),
                path: Utf8PathBuf::from("source.png"),
                mime_type: "image/png".to_owned(),
                width: 10,
                height: 12,
                size_bytes: 9,
            }],
        }),
        TaskKind::Workflow,
        1,
    );
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.attachments_dir()).unwrap();
    fs::write(store.root().join("source.png"), b"png-bytes").unwrap();

    let error = workflow_image_attachments_for_request(&store, &metadata)
        .expect_err("forged retained image path should be rejected");

    assert!(
        error.to_string().contains("escapes allowed root"),
        "{error:#}"
    );
}

#[test]
fn empty_command_lifecycle_semantic_event_is_recorded_and_forwarded() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(event_sender),
        ..TaskControl::default()
    };
    let mut stream_capture = TranscriptStreamCapture::default();
    let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Codex);
    let mut batcher = HarnessStreamBatcher::default();
    let semantic = TranscriptEvent::tool_output(
        Some("item/completed".to_owned()),
        Some("command".to_owned()),
        String::new(),
    )
    .with_item_id(Some("cmd-1".to_owned()))
    .with_command(Some("cargo test".to_owned()))
    .with_status(Some("exit 0".to_owned()));

    record_and_forward_harness_event(
        &store,
        &control,
        "plan",
        1,
        HarnessStreamEvent::SemanticTranscript {
            step_id: "plan".to_owned(),
            event: semantic.clone(),
        },
        &mut stream_capture,
        &mut formatter,
        &mut batcher,
    )
    .unwrap();
    assert!(event_receiver.try_recv().is_err());

    flush_harness_event_batcher(
        &store,
        &control,
        "plan",
        1,
        &mut stream_capture,
        &mut batcher,
    )
    .unwrap();

    assert_eq!(
        event_receiver.try_recv().unwrap(),
        TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript {
            step_id: "plan".to_owned(),
            event: semantic.clone(),
        })
    );
    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1))
        .expect("read transcript");
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert_eq!(events, vec![semantic]);
}

#[test]
fn context_compaction_semantic_event_is_recorded_in_attempt_transcript() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(event_sender),
        ..TaskControl::default()
    };
    let mut stream_capture = TranscriptStreamCapture::default();
    let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Codex);
    let mut batcher = HarnessStreamBatcher::default();
    let semantic = crate::artifacts::TranscriptEvent::context_compaction();

    record_and_forward_harness_event(
        &store,
        &control,
        "plan",
        1,
        HarnessStreamEvent::SemanticTranscript {
            step_id: "plan".to_owned(),
            event: semantic.clone(),
        },
        &mut stream_capture,
        &mut formatter,
        &mut batcher,
    )
    .unwrap();
    flush_harness_event_batcher(
        &store,
        &control,
        "plan",
        1,
        &mut stream_capture,
        &mut batcher,
    )
    .unwrap();

    assert_eq!(
        event_receiver.try_recv().unwrap(),
        TaskEvent::Harness(HarnessStreamEvent::SemanticTranscript {
            step_id: "plan".to_owned(),
            event: semantic.clone(),
        })
    );
    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1))
        .expect("read transcript");
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert_eq!(events, vec![semantic]);
    assert!(transcript.contains("forgra:transcript-v3"));
    assert!(transcript.contains("Context compacted"));
    assert!(!transcript.contains("436f6e7465787420636f6d7061637465640a"));
}

#[test]
fn rate_limit_transitions_flush_pending_output_and_follow_the_workflow_step() {
    let (_temp, root) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (sender, mut events) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(sender),
        ..TaskControl::default()
    };
    let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Codex);
    let mut batcher = HarnessStreamBatcher::default();
    let mut capture = TranscriptStreamCapture::default();
    let mut send = |event| {
        record_harness_invocation_event(
            &store,
            &mut metadata,
            "git",
            "git_conflict_resolution",
            1,
            "git",
            1,
            &control,
            None,
            event,
            &mut capture,
            &mut formatter,
            &mut batcher,
            None,
        )
        .unwrap();
    };
    for started_at in [Some(std::time::Instant::now()), None] {
        let output = HarnessStreamEvent::Stderr {
            step_id: "git_conflict_resolution".into(),
            chunk: "pending\n".into(),
        };
        send(output.clone());
        send(HarnessStreamEvent::RateLimit {
            step_id: "git_conflict_resolution".into(),
            started_at,
        });
        assert_eq!(events.try_recv().unwrap(), TaskEvent::Harness(output));
        assert_eq!(
            events.try_recv().unwrap(),
            TaskEvent::Harness(HarnessStreamEvent::RateLimit {
                step_id: "git".into(),
                started_at,
            })
        );
    }
    assert_eq!(
        crate::artifacts::visible_transcript_text(
            &fs::read_to_string(store.transcript_path()).unwrap()
        ),
        "pending\npending\n"
    );
}

#[test]
fn implementation_result_line_stats_validation_allows_refactor_subset_only() -> Result<()> {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::WorkflowImplement);
    let refactor =
        mutating_step::<ImplementationResult>("refactor", HarnessKind::FakeCodex, Vec::new())?
            .with_harness_role(HarnessRole::Refactor);
    let mut rework = implement.clone();
    rework.id = "rework-1".into();
    let partial = json!({
        "summary": "done",
        "validation_summary": "checked",
        "changed_files": ["a.rs", "b.rs"],
        "file_line_stats": [{"path": "a.rs", "deleted": 1, "added": 2, "modified": 3}],
        "patch_artifact": null
    });
    assert!(validate_implementation_result_semantics(&refactor, &partial).is_ok());
    assert!(validate_implementation_result_semantics(&implement, &partial).is_err());
    assert!(validate_implementation_result_semantics(&rework, &partial).is_err());

    let mut complete = partial.clone();
    complete["file_line_stats"] = json!([
        {"path": "a.rs", "deleted": 1, "added": 2, "modified": 3},
        {"path": "b.rs", "deleted": 0, "added": 0, "modified": 0}
    ]);
    assert!(validate_implementation_result_semantics(&refactor, &complete).is_ok());
    assert!(validate_implementation_result_semantics(&implement, &complete).is_ok());
    assert!(validate_implementation_result_semantics(&rework, &complete).is_ok());

    for stats in [
        json!([
            {"path": "a.rs", "deleted": 1, "added": 2, "modified": 3},
            {"path": "a.rs", "deleted": 0, "added": 0, "modified": 0}
        ]),
        json!([{"path": "../a.rs", "deleted": 1, "added": 2, "modified": 3}]),
        json!([{"path": "outside.rs", "deleted": 1, "added": 2, "modified": 3}]),
    ] {
        let mut invalid = partial.clone();
        invalid["file_line_stats"] = stats;
        assert!(validate_implementation_result_semantics(&refactor, &invalid).is_err());
    }
    let mut null_stats = partial.clone();
    null_stats["file_line_stats"] = Value::Null;
    assert!(validate_implementation_result_semantics(&refactor, &null_stats).is_ok());

    let mut harness_value = partial.clone();
    harness_value["file_line_stats"] = json!([
        {"path": "duplicate.rs", "deleted": 1, "added": 2, "modified": 3},
        {"path": "duplicate.rs", "deleted": 0, "added": 0, "modified": 0}
    ]);
    harness_value["patch_artifact"] = json!("harness-supplied.patch");
    let response = HarnessResponse {
        stdout: String::new(),
        stderr: String::new(),
        final_prompt: None,
        output: Some(HarnessOutput::Json(harness_value)),
        user_question: None,
        actual_invocation: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
    };
    let output = validate_response(
        &refactor,
        &response,
        &WorkflowOutputSemanticContext::empty(),
    )?;
    let value = output.as_json()?;
    assert!(value["file_line_stats"].is_null());
    assert!(value["patch_artifact"].is_null());
    Ok(())
}

#[test]
fn run_options_constructors_share_storage_rules() {
    let step_override = StepHarnessOverride {
        role_selection: None,
        follow_opencode_role: false,
        harness: None,
        model: Some("step-model".to_owned()),
        effort: Some("high".to_owned()),
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
        skill: None,
    };
    let role_profile = HarnessProfile {
        opencode_agent: None,
        harness: HarnessKind::FakeAntigravity,
        model: Some("role-model".to_owned()),
        effort: Some("max".to_owned()),
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
    };

    let step_only =
        TaskOptions::with_step_harness_overrides([("plan".to_owned(), step_override.clone())]);
    assert_eq!(
        step_only.harness_override_for_step("plan"),
        Some(&step_override)
    );
    assert!(step_only.role_override(HarnessRole::WorkflowPlan).is_none());

    let role_only =
        TaskOptions::with_role_overrides([(HarnessRole::WorkflowPlan, role_profile.clone())]);
    assert_eq!(
        role_only.role_override(HarnessRole::WorkflowPlan),
        Some(&role_profile)
    );
    assert!(role_only.harness_override_for_step("plan").is_none());

    let combined = TaskOptions::with_runtime_overrides(
        [("plan".to_owned(), step_override.clone())],
        [],
        [(HarnessRole::WorkflowPlan, role_profile.clone())],
    );
    assert_eq!(
        combined.harness_override_for_step("plan"),
        Some(&step_override)
    );
    assert_eq!(
        combined.role_override(HarnessRole::WorkflowPlan),
        Some(&role_profile)
    );
}

#[test]
fn repair_validation_rejects_empty_items_and_duplicate_features() {
    let context = WorkflowOutputSemanticContext::empty();
    for (items, message) in [(json!([]), "no items"), (json!([" "]), "blank text")] {
        let error =
            validate_for_each_items_semantics(&json!({"items": items}), &context).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    let mut suggestions = feature_suggestions_value(10);
    suggestions["features"][1]["title"] = json!("  Feature   0  ");
    assert!(
        validate_feature_suggestions_semantics(&suggestions)
            .unwrap_err()
            .to_string()
            .contains("duplicate feature title")
    );
}

#[test]
fn skipped_required_artifact_renders_marker_but_completed_missing_artifact_fails() {
    let (_temp, target) = temp_git_repo();
    let required =
        read_only_step::<ReviewResultV3>("review", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let dependent =
        read_only_step::<GateResult>("after", HarnessKind::FakeCodex, vec!["review".into()])
            .unwrap();
    let graph = WorkflowGraph::new(vec![required.clone(), dependent]).unwrap();
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&required)];
    metadata.set_test_graph(graph);
    let store = ArtifactStore::create(&target, &metadata).unwrap();

    metadata
        .update_step("review", StepTaskMetadata::mark_skipped)
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    assert_eq!(
        render_required_artifact(&store, &metadata, &required).unwrap(),
        "Step skipped; no artifact produced."
    );

    metadata.step_mut("review").unwrap().status = StepStatus::Completed;
    store.replace_metadata(&metadata).unwrap();
    assert!(render_required_artifact(&store, &metadata, &required).is_err());
}

#[tokio::test]
async fn mutating_start_defers_when_queue_is_unreadable() {
    let (_temp, target) = temp_git_repo();
    let queue_items_path = forgra_root(&target).join("queue").join("items");
    fs::create_dir_all(queue_items_path.parent().unwrap()).unwrap();
    fs::write(&queue_items_path, "not a directory").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "changed\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);

    let error = runner
        .start("mutating", workflow_input(&target, "test"), 1)
        .await
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("launch deferred"), "{message}");
    assert!(
        message.contains("reading queue for checkout admission"),
        "{message}"
    );
    assert_eq!(
        fs::read_to_string(&queue_items_path).unwrap(),
        "not a directory"
    );
}
