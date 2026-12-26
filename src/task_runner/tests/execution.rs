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
async fn image_history_exhausted_validation_redacts_retry_and_failure() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let mut step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, vec![])?;
    step.retries.structured_repair_retries = 0;
    let invalid = || {
        FakeAction::json(json!({
            "passed":"data:image/png;base64,privatepayload","summary":"test"
        }))
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![invalid(), invalid()],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake);
    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: vec![],
            },
            1,
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let retries = store.failure_retries_for_step("plan")?;
    assert_eq!(retries.len(), 1);
    let metadata = store.read_metadata()?;
    for error in [
        &retries[0].error,
        metadata.step("plan").unwrap().error.as_ref().unwrap(),
    ] {
        assert!(
            error.contains("passed") && !error.contains("privatepayload"),
            "{error}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn image_history_validates_original_handoff_before_capture() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (_temp, target) = temp_git_repo();
    let mut step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])?;
    step.retries.structured_repair_retries = 1;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 2).write_to(&mut out, image::ImageFormat::Png)?;
    let payload = STANDARD.encode(out.get_ref());
    let local = out.get_ref().clone();
    let prose = format!("Diagram ![result](data:image/png;base64,{payload})");
    let invalid = prose.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action(move |_| {
                scripted_json_response(json!({"summary":invalid,"changed_files":[]}))
            }),
            scripted_action(move |request| {
                fs::write(request.cwd.join("diagram.png"), &local)?;
                scripted_json_response(
                    json!({"summary":prose,"changed_files":[],"validation_summary":"verified ![local](diagram.png)"}),
                )
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step }), adapter);
    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "implement".into(),
                target: target.clone(),
                input: None,
                image_attachments: vec![],
            },
            1,
        )
        .await?;
    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id)?;
    let meta = store.read_metadata()?;
    assert!(
        !store
            .execution(meta.step_execution("implement", 1).unwrap().sequence)?
            .root()
            .join("images")
            .exists()
    );
    let artifact = store.read_artifact("implement")?;
    let id = artifact["summary"]
        .as_str()
        .unwrap()
        .strip_prefix("Diagram ![result](forgra:image/")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .parse()?;
    let sequence = meta.step_execution("implement", 2).unwrap().sequence;
    let images = crate::tui::image_history::ImageStore::execution(&store, "implement", sequence)?;
    assert_eq!(images.resolve(id)?.bytes, *out.get_ref());
    let transcript = fs::read_to_string(store.execution(sequence)?.transcript_path())?;
    let events = crate::artifacts::decode_transcript_events(&transcript)?.unwrap();
    let refs: Vec<_> = events
        .iter()
        .filter_map(crate::tui::image_history::reference)
        .collect();
    assert_eq!(refs.len(), 2);
    let messages = events
        .windows(2)
        .filter(|pair| crate::tui::image_history::reference(&pair[1]).is_some())
        .map(|pair| &pair[0])
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 2);
    assert_ne!(messages[0].item_id(), messages[1].item_id());
    assert!(
        messages
            .iter()
            .any(|event| event.body().contains(&id.to_string()))
    );
    assert!(
        messages
            .iter()
            .any(|event| event.body().contains("diagram.png"))
    );
    assert_eq!(images.resolve(refs[1])?.bytes, out.into_inner());
    for attempt in [1, 2] {
        let dir = store
            .execution(meta.step_execution("implement", attempt).unwrap().sequence)?
            .root();
        for file in fs::read_dir(dir)? {
            let file = file?;
            if file.file_type()?.is_file() {
                assert!(
                    !fs::read_to_string(file.path())?.contains(&payload),
                    "{:?}",
                    file.path()
                );
            }
        }
    }
    Ok(())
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn step_execution_records_follow_step_start_order() {
    let (_temp, target) = temp_git_repo();
    let steps = vec![
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        mutating_step::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            vec!["plan".into()],
        )
        .unwrap(),
        Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap(),
        read_only_step::<GateResult>("review", HarnessKind::FakeAntigravity, vec!["tests".into()])
            .unwrap(),
    ];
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
                    "implementation\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(plan_value("review ok"))],
        ),
    ]));
    let runner = fake_runner(Box::new(StepsWorkflow { steps }), fake);

    let outcome = runner
        .start("steps", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let executions = metadata.step_executions;
    assert_eq!(
        executions
            .iter()
            .map(|record| (record.sequence, record.step_id.as_str(), record.attempt))
            .collect::<Vec<_>>(),
        vec![
            (1, "plan", 1),
            (2, "implement", 1),
            (3, "tests", 1),
            (4, "review", 1),
        ]
    );
    assert!(
        executions
            .iter()
            .all(|record| record.completed_at.is_some())
    );
}

fn refactor_fixture(
    implement: Vec<FakeAction>,
    refactor: Vec<FakeAction>,
) -> (TaskRunner, Arc<FakeHarnessAdapter>) {
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Update README".into())],
        ),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "high",
                "Complex change. Verify recovery.",
            ))],
        ),
        ("implement".into(), implement),
        ("refactor".into(), refactor),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Update README"))],
        ),
    ]));
    (fake_builtin_runner(fake.clone()), fake)
}

#[tokio::test]
async fn refactor_requires_an_accepted_implementation() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let (runner, _) = refactor_fixture(vec![FakeAction::fail("failed".into())], vec![]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Manual),
                ("tests".into(), StepAutomationMode::Manual),
            ]),
        )
        .await?;
    accept_plan_approval(&target, task.task_id, "implement")?;
    runner.resume(&target, task.task_id).await?;
    let saved = ArtifactStore::open(&target, task.task_id)?.read_metadata()?;
    assert_eq!(saved.step("refactor").unwrap().status, StepStatus::Skipped);
    assert!(saved.latest_step_execution("refactor").is_none());
    assert!(saved.latest_step_execution("tests").is_some());
    Ok(())
}

#[tokio::test]
async fn refactor_image_validation_at_approval_and_execution() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let source = forgra_root(&target).join("tmp/composer-attachments/test/source.png");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::write(&source, b"png-bytes")?;
    let mut input = workflow_input(&target, "inspect");
    input.image_attachments.push(HarnessImageAttachment {
        name: "source.png".into(),
        path: source,
        mime_type: "image/png".into(),
        width: 10,
        height: 12,
        size_bytes: 9,
    });
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"vision","is_default":true,"input_modalities":["text","image"]},
        {"value":"limited","input_modalities":["text"],"efforts":["high"]}
    ]}}}))?;
    crate::harness_catalog::save_tui_model_catalog(&target, &catalog)?;
    let (runner, _) = refactor_fixture(vec![implementation_edit("README.md", "accepted")], vec![]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            input,
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([(
                "implement".into(),
                StepAutomationMode::Automatic,
            )]),
        )
        .await?;
    let id = task.task_id;
    let store = ArtifactStore::open(&target, id)?;
    let saved = store.read_metadata()?;
    let plan = saved.latest_step_execution("plan").unwrap();
    let mut selection = plan
        .forecast
        .iter()
        .find(|s| s.step == "refactor")
        .unwrap()
        .clone();
    selection.model = Some("limited".into());
    selection.effort = Some("high".into());
    let err = accept_with_models(
        &target,
        id,
        "plan",
        CheckpointSource::Command,
        Some(plan_models::Submission {
            revision: None,
            sequence: plan.sequence,
            markdown: "Update README",
            refactor: None,
            changes: &[plan_models::Change {
                selection,
                pinned: true,
            }],
        }),
    )
    .unwrap_err();
    assert!(
        format!("{err:#}").contains("refactor: Codex model 'limited'"),
        "{err:#}"
    );
    accept_plan_approval(&target, id, "plan")?;
    crate::harness_config::update_role_profile(&target, HarnessRole::Refactor, |p| {
        p.model = Some("limited".into());
    })?;
    assert_eq!(
        runner.resume(&target, id).await?.status,
        TaskStatus::WaitingForUser
    );
    let saved = store.read_metadata()?;
    let step = saved.step("refactor").unwrap();
    assert!(step.error.as_deref().unwrap().contains("limited"));
    assert!(step.pending_question.is_some());
    accept_plan_approval(&target, id, "refactor")?;
    assert!(fs::read_to_string(store.final_patch_path())?.contains("+accepted"));
    Ok(())
}

#[tokio::test]
async fn refactor_keeps_accepted_head_and_publishes_manual_decision() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    write_test_skill(&target, "source-skill");
    let (runner, fake) = refactor_fixture(
        vec![implementation_edit("README.md", "accepted")],
        vec![implementation_edit("README.md", "improved")],
    );
    let options = TaskOptions::default()
        .with_step_harness_override(
            "refactor".into(),
            StepHarnessOverride {
                skill: Some(StepSkillOverride::Skill("source-skill".into())),
                ..Default::default()
            },
        )
        .with_step_automation_overrides([
            ("plan".into(), StepAutomationMode::Automatic),
            ("implement".into(), StepAutomationMode::Manual),
            ("refactor".into(), StepAutomationMode::Manual),
        ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    let id = task.task_id;
    let store = ArtifactStore::open(&target, id)?;
    let head = GitRepo::head_sha_at(&target)?;
    fs::write(target.join("other"), "other")?;
    commit_path(&target, "other", "Advance target");
    accept_plan_approval(&target, id, "implement")?;
    let _guard = set_before_persist_fault_hook(|path| {
        if path.ends_with("task.json") {
            let saved: TaskMetadata = serde_json::from_slice(&fs::read(path)?)?;
            assert_ne!(
                saved.step("refactor").unwrap().status,
                StepStatus::Completed
            );
        }
        Ok(())
    });
    assert_eq!(
        runner.resume(&target, id).await?.status,
        TaskStatus::WaitingForUser
    );
    let saved = store.read_metadata()?;
    let step = saved.step("refactor").unwrap();
    assert!(step.pending_question.is_some());
    assert_eq!(GitRepo::head_sha_at(step.worktree.as_ref().unwrap())?, head);
    let delta = fs::read_to_string(store.root().join(step.patch.as_ref().unwrap()))?;
    assert!(
        delta.contains("-accepted") && delta.contains("+improved"),
        "{delta}"
    );
    assert!(!fs::read_to_string(store.final_patch_path())?.contains("-accepted"));
    let requests = fake.requests();
    let request = requests.iter().find(|r| r.step_id == "refactor").unwrap();
    assert_eq!(request.skill_source.as_ref().unwrap().name, "source-skill");
    Ok(())
}

#[tokio::test]
async fn refactor_erasure_and_failure_require_a_decision() -> Result<()> {
    for action in ["accept", "restore", "failure", "replace"] {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_replan_minimum(
            &target,
            crate::harness_config::RefactorMinimum::Disabled,
        )?;
        let baseline = fs::read_to_string(target.join("README.md"))?;
        let result = if action == "failure" {
            FakeAction::fail("refactor failed".into())
        } else {
            implementation_edit("README.md", &baseline)
        };
        let (runner, fake) = refactor_fixture(
            vec![
                implementation_edit("README.md", "accepted"),
                implementation_edit("README.md", "replacement"),
            ],
            vec![
                result,
                if action == "replace" {
                    FakeAction::fail("refactor failed".into())
                } else {
                    implementation_edit("README.md", "retried")
                },
            ],
        );
        let task = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "edit"),
                1,
                TaskControl::default(),
                TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
            )
            .await?;
        let store = ArtifactStore::open(&target, task.task_id)?;
        assert_eq!(task.status, TaskStatus::WaitingForUser);
        assert_eq!(
            fake.calls(),
            ["plan", "plan_difficulty", "implement", "refactor"]
        );
        let saved = store.read_metadata()?;
        assert!(saved.step("refactor").unwrap().pending_question.is_some());
        assert!(saved.latest_step_execution("tests").is_none());
        if action == "failure" {
            dismiss_plan_approval(&target, task.task_id, "refactor")?;
            assert!(store.read_metadata()?.worktree_recovery.is_some());
            accept_plan_approval(&target, task.task_id, "refactor")?;
        } else {
            assert!(saved.pending_no_change_approval("refactor").is_some());
            assert!(!store.final_patch_path().exists());
            let cwd = single_retained_worktree(&saved).unwrap();
            fs::write(cwd.join("extra"), "user")?;
            assert!(accept_plan_approval(&target, task.task_id, "refactor").is_err());
            assert!(reject_plan_approval(&target, task.task_id, "refactor", "").is_err());
            assert_eq!(fs::read_to_string(cwd.join("extra"))?, "user");
            fs::remove_file(cwd.join("extra"))?;
            if matches!(action, "accept" | "replace") {
                accept_plan_approval(&target, task.task_id, "refactor")?;
                assert_eq!(
                    runner.resume(&target, task.task_id).await?.status,
                    TaskStatus::Completed
                );
                assert!(!store.final_patch_path().exists());
                if action == "replace" {
                    let retry = runner
                        .retry_step(&target, task.task_id, "implement")
                        .await?;
                    assert_eq!(retry.status, TaskStatus::WaitingForUser);
                    accept_plan_approval(&target, task.task_id, "refactor")?;
                    assert!(fs::read_to_string(store.final_patch_path())?.contains("+replacement"));
                    continue;
                }
                let original = store.patch_path("refactor");
                let reversal = fs::read_to_string(&original)?;
                let output = original.with_file_name("output.json");
                let original_result = fs::read(&output)?;
                let retry = runner.retry_step(&target, task.task_id, "refactor").await?;
                assert_eq!(retry.status, TaskStatus::Completed);
                assert!(fs::read_to_string(store.final_patch_path())?.contains("+retried"));
                assert_eq!(fs::read_to_string(original)?, reversal);
                assert_eq!(fs::read(output)?, original_result);
                let delta = fs::read_to_string(store.patch_path("refactor"))?;
                assert!(delta.contains("-accepted") && delta.contains("+retried"));
                assert_eq!(
                    store.read_artifact("refactor")?["file_line_stats"],
                    json!([{"path": "README.md", "deleted": 0, "added": 0, "modified": 1}])
                );
                let saved = store.read_metadata()?;
                for id in ["tests", "review", "git"] {
                    assert!(saved.latest_step_execution(id).is_some(), "{id}");
                }
                assert!(
                    runner
                        .retry_step(&target, task.task_id, "refactor")
                        .await
                        .is_err()
                );
                continue;
            }
            dismiss_plan_approval(&target, task.task_id, "refactor")?;
            assert!(store.read_metadata()?.worktree_recovery.is_some());
            {
                let _fault = set_before_persist_fault_hook(|path| {
                    if path.ends_with("final.patch") {
                        anyhow::bail!("interrupted after reversal");
                    }
                    Ok(())
                });
                let err = reject_plan_approval(&target, task.task_id, "refactor", "").unwrap_err();
                assert!(
                    format!("{err:#}").contains("interrupted after reversal"),
                    "{err:#}"
                );
            }
            reject_plan_approval(&target, task.task_id, "refactor", "")?;
        }
        assert!(fs::read_to_string(store.final_patch_path())?.contains("+accepted"));
        let saved = store.read_metadata()?;
        assert!(saved.no_change().is_none());
        assert_eq!(saved.step("tests").unwrap().status, StepStatus::Pending);
    }
    Ok(())
}

#[tokio::test]
async fn refactor_captures_delta_line_stats_and_preserves_cumulative_patch() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    fs::write(target.join("README.md"), "base\n")?;
    crate::test_support::commit_all(&target, "base readme");
    let (runner, _) = refactor_fixture(
        vec![implementation_edit("README.md", "accepted\nkeep\n")],
        vec![implementation_edit("README.md", "changed\nkeep\nadded\n")],
    );
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Automatic),
                ("refactor".into(), StepAutomationMode::Manual),
            ]),
        )
        .await?;
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, task.task_id)?;
    let saved = store.read_metadata()?;
    let step = saved.step("refactor").unwrap();
    assert!(step.patch.is_some());
    let artifact = store.read_artifact("refactor")?;
    assert_eq!(artifact["changed_files"], json!(["README.md"]));
    assert_eq!(
        artifact["file_line_stats"],
        json!([{"path": "README.md", "deleted": 0, "added": 1, "modified": 1}])
    );
    let delta = fs::read_to_string(store.root().join(step.patch.as_deref().unwrap()))?;
    assert!(
        delta.contains("-accepted") && delta.contains("+changed") && delta.contains("+added"),
        "{delta}"
    );
    assert!(!delta.contains("-base"), "{delta}");
    let cumulative = fs::read_to_string(store.final_patch_path())?;
    assert!(cumulative.contains("-base"), "{cumulative}");
    assert!(cumulative.contains("+changed"), "{cumulative}");
    assert_ne!(cumulative, delta);
    Ok(())
}

#[tokio::test]
async fn refactor_unchanged_keeps_cumulative_patch_and_records_empty_stats() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let (runner, _) = refactor_fixture(
        vec![implementation_edit("README.md", "accepted\nkeep\n")],
        vec![implementation_edit("README.md", "accepted\nkeep\n")],
    );
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Automatic),
                ("refactor".into(), StepAutomationMode::Manual),
            ]),
        )
        .await?;
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, task.task_id)?;
    let saved = store.read_metadata()?;
    let step = saved.step("refactor").unwrap();
    assert!(step.patch.is_none());
    assert!(!store.patch_path("refactor").exists());
    assert!(saved.pending_no_change_approval("refactor").is_none());
    let artifact = store.read_artifact("refactor")?;
    assert_eq!(artifact["changed_files"], json!([]));
    assert_eq!(artifact["file_line_stats"], json!([]));
    assert!(artifact["patch_artifact"].is_null());
    let cumulative = fs::read_to_string(store.final_patch_path())?;
    assert!(cumulative.contains("+accepted") && cumulative.contains("+keep"));
    Ok(())
}

#[tokio::test]
async fn refactor_reversal_records_delta_stats_and_confirms_in_auto() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    fs::write(target.join("README.md"), "base\n")?;
    crate::test_support::commit_all(&target, "base readme");
    let (runner, _) = refactor_fixture(
        vec![implementation_edit("README.md", "accepted\n")],
        vec![implementation_edit("README.md", "base\n")],
    );
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Automatic),
                ("refactor".into(), StepAutomationMode::Automatic),
            ]),
        )
        .await?;
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, task.task_id)?;
    let saved = store.read_metadata()?;
    let step = saved.step("refactor").unwrap();
    assert!(saved.pending_no_change_approval("refactor").is_some());
    assert!(!store.final_patch_path().exists());
    let delta = fs::read_to_string(store.root().join(step.patch.as_deref().unwrap()))?;
    assert!(
        delta.contains("-accepted") && delta.contains("+base"),
        "{delta}"
    );
    let artifact = store.read_artifact("refactor")?;
    assert_eq!(artifact["changed_files"], json!(["README.md"]));
    assert_eq!(
        artifact["file_line_stats"],
        json!([{"path": "README.md", "deleted": 0, "added": 0, "modified": 1}])
    );
    Ok(())
}

#[tokio::test]
async fn refactor_rework_baseline_uses_accepted_numbered_rework() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Update README".into())],
        ),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "high",
                "Complex change. Verify recovery.",
            ))],
        ),
        (
            "implement".into(),
            vec![implementation_edit("README.md", "rejected\n")],
        ),
        (
            "rework-1".into(),
            vec![implementation_edit("README.md", "accepted\nkeep\n")],
        ),
        (
            "refactor".into(),
            vec![implementation_edit("README.md", "refactored\nkeep\n")],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Update README"))],
        ),
    ]));
    let runner = fake_builtin_runner(fake);
    let options = TaskOptions::default().with_step_automation_overrides([
        ("plan".into(), StepAutomationMode::Automatic),
        ("implement".into(), StepAutomationMode::Manual),
        ("refactor".into(), StepAutomationMode::Manual),
    ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, task.task_id)?;
    let mut saved = store.read_metadata()?;
    assert_eq!(
        saved.step("implement").unwrap().status,
        StepStatus::WaitingForUser
    );
    reject_plan_approval(&target, task.task_id, "implement", "")?;
    saved = store.read_metadata()?;
    assert_eq!(saved.active_implementation(), "rework-1");
    assert_eq!(
        runner.resume(&target, task.task_id).await?.status,
        TaskStatus::WaitingForUser
    );
    saved = store.read_metadata()?;
    assert_eq!(
        saved.step("rework-1").unwrap().status,
        StepStatus::WaitingForUser
    );
    accept_plan_approval(&target, task.task_id, "rework-1")?;
    assert_eq!(
        runner.resume(&target, task.task_id).await?.status,
        TaskStatus::WaitingForUser
    );
    saved = store.read_metadata()?;
    let refactor = saved.latest_step_execution("refactor").unwrap();
    let rework = saved.latest_step_execution("rework-1").unwrap();
    assert!(saved.step("refactor").unwrap().pending_question.is_some());
    let baseline_dir = store.root().join(&rework.execution_dir);
    assert!(baseline_dir.join("accepted.patch").is_file());
    assert!(
        !store
            .root()
            .join(
                &saved
                    .latest_step_execution("implement")
                    .unwrap()
                    .execution_dir
            )
            .join("accepted.patch")
            .exists()
    );
    let artifact = store.read_artifact("refactor")?;
    assert_eq!(
        artifact["file_line_stats"],
        json!([{"path": "README.md", "deleted": 0, "added": 0, "modified": 1}])
    );
    let delta = fs::read_to_string(store.patch_path("refactor"))?;
    assert!(
        delta.contains("-accepted") && delta.contains("+refactored"),
        "{delta}"
    );
    assert!(!delta.contains("-rejected"), "{delta}");
    assert!(refactor.sequence > rework.sequence);
    Ok(())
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

#[tokio::test]
async fn verified_no_change_completion() -> Result<()> {
    for mode in [StepAutomationMode::Manual, StepAutomationMode::Automatic] {
        let (_temp, target) = temp_git_repo();
        let (runner, fake) =
            builtin_with_edits(vec![empty_implementation(), empty_implementation()]);
        let options = TaskOptions::default().with_step_automation_overrides([
            ("plan".into(), StepAutomationMode::Automatic),
            ("implement".into(), mode),
        ]);
        let mut task = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "check"),
                1,
                TaskControl::default(),
                options.clone(),
            )
            .await?;
        let store = ArtifactStore::open(&target, task.task_id)?;
        let report = store.read_artifact("implement")?;
        assert_eq!(report["file_line_stats"], json!([]));
        assert!(report["patch_artifact"].is_null());
        if mode == StepAutomationMode::Manual {
            assert_eq!(task.status, TaskStatus::WaitingForUser);
            // Restart between saving the report and publishing the question.
            let mut interrupted = store.read_metadata()?;
            interrupted.set_status(TaskStatus::Stopped);
            let step = interrupted.step_mut("implement")?;
            step.status = StepStatus::Completed;
            step.pending_question = None;
            store.replace_metadata(&interrupted)?;
            assert_eq!(
                runner.resume(&target, task.task_id).await?.status,
                TaskStatus::WaitingForUser
            );
            let path = single_retained_worktree(&store.read_metadata()?)
                .unwrap()
                .join("later.txt");
            fs::write(&path, "later")?;
            let status =
                || crate::git::run_git_at(path.parent().unwrap(), ["status", "--porcelain"]);
            let before = status()?;
            assert!(before.contains("?? later.txt"));
            assert!(accept_plan_approval(&target, task.task_id, "implement").is_err());
            assert_eq!(status()?, before);
            assert_eq!(fs::read_to_string(&path)?, "later");
            fs::remove_file(path)?;
            task = continue_checkpoint(&runner, &target, task.task_id, "implement", &options).await;
        }
        assert_eq!(task.status, TaskStatus::Completed);
        let m = store.read_metadata()?;
        assert!(m.no_change().is_some());
        assert!(m.step("implement").unwrap().pending_question.is_none());
        assert_eq!(
            m.step("implement")
                .unwrap()
                .retry_state
                .structured_repair_retries_used,
            0
        );
        for id in ["tests", "review", "git"] {
            assert_eq!(m.step(id).unwrap().status, StepStatus::Skipped);
            assert!(m.latest_step_execution(id).is_none());
            assert!(runner.retry_step(&target, task.task_id, id).await.is_err());
        }
        assert!(!store.final_patch_path().exists());
        assert_eq!(fake.calls().iter().filter(|s| *s == "implement").count(), 1);
        runner
            .retry_step(&target, task.task_id, "implement")
            .await?;
        assert_eq!(
            store
                .read_metadata()?
                .latest_step_execution("implement")
                .unwrap()
                .retry_cause,
            Some(crate::artifacts::RetryCause::Manual)
        );
    }
    Ok(())
}

#[tokio::test]
async fn verified_no_change_rejection_stop_and_repair() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let (runner, fake) = builtin_with_edits(vec![
        FakeAction::json(json!({"changed_files":[],"summary":" ","validation_summary":"checked"})),
        empty_implementation(),
        FakeAction::json(
            json!({"changed_files":["README.md"],"summary":"changed","validation_summary":"checked"}),
        ),
        empty_implementation(),
    ]);
    let options = TaskOptions::default().with_step_automation_overrides([
        ("plan".into(), StepAutomationMode::Automatic),
        ("implement".into(), StepAutomationMode::Manual),
    ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "check"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    let id = task.task_id;
    let store = ArtifactStore::open(&target, id)?;
    let saved = store.read_metadata()?;
    assert_eq!(
        saved
            .latest_step_execution("implement")
            .unwrap()
            .retry_cause,
        Some(crate::artifacts::RetryCause::Validation)
    );
    reject_plan_approval(&target, id, "implement", "check again")?;
    assert_eq!(
        runner.resume(&target, id).await?.status,
        TaskStatus::WaitingForUser
    );
    let m = store.read_metadata()?;
    assert!(m.no_change().is_some(), "{:?}", fake.calls());
    assert_eq!(
        m.step_execution("rework-1", 1).unwrap().retry_cause,
        Some(crate::artifacts::RetryCause::Rework(
            crate::artifacts::ReworkTrigger::Checkpoint
        ))
    );
    assert_eq!(
        m.latest_step_execution("rework-1").unwrap().retry_cause,
        Some(crate::artifacts::RetryCause::Validation)
    );
    dismiss_plan_approval(&target, id, "rework-1")?;
    assert_eq!(store.read_metadata()?.status, TaskStatus::Blocked);
    accept_plan_approval(&target, id, "rework-1")?;
    assert_eq!(
        runner.resume(&target, id).await?.status,
        TaskStatus::Completed
    );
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

#[tokio::test]
async fn mutating_step_rejects_changes_outside_allowed_paths() {
    let (_temp, target) = temp_git_repo();
    let mut implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_allow_no_changes(true)
            .with_allowed_changed_paths([
                "AGENTS.md".to_owned(),
                "CLAUDE.md".to_owned(),
                "docs/**/*.md".to_owned(),
            ])
            .with_automation(StepAutomationMode::Manual);
    implement.retries.structured_repair_retries = 0;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            fs::write(request.cwd.join("src.rs"), "source change\n")?;
            scripted_json_response(json!({
                "summary": "Changed source",
                "changed_files": [],
                "patch_artifact": null,
                "validation_summary":"verified"
            }))
        })],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "update docs".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::WaitingForUser);
    assert!(
        implement
            .error
            .as_deref()
            .is_some_and(|error| error.contains("edited paths outside its allowed scope: src.rs")),
        "{implement:?}"
    );
}

#[tokio::test]
async fn implement_captures_unformatted_rust_before_tests() {
    let (_temp, target, options) = crate_with_format_check();
    let edit = implementation_edit("src/lib.rs", UNFORMATTED_RUST);
    let (runner, _) = builtin_with_edits(vec![edit]);
    let plan = ("plan".into(), StepAutomationMode::Automatic);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "add function"),
            1,
            TaskControl::default(),
            options.with_step_automation_overrides([plan]),
        )
        .await
        .unwrap();
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
    assert!(patch.contains(&format!("+{UNFORMATTED_RUST}")), "{patch}");
    let output = store.read_artifact("implement").unwrap();
    assert_eq!(output["changed_files"], json!(["src/lib.rs"]));
    assert_eq!(
        output["file_line_stats"],
        json!([{"path": "src/lib.rs", "added": 1, "deleted": 0, "modified": 0}])
    );
    let transcript = fs::read_to_string(store.step_transcript_path("implement")).unwrap();
    assert!(!transcript.contains("forgra/rust-format"));
}

#[tokio::test]
async fn implementation_result_uses_null_line_stats_when_exact_binary_coverage_is_impossible() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            fs::write(request.cwd.join("asset.bin"), [0_u8, 1, 2, 3])?;
            scripted_json_response(json!({
                "changed_files": [],
                "file_line_stats": [],
                "patch_artifact": null,
                "summary": "binary asset added",
                "validation_summary": "binary fixture written"
            }))
        })],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "add binary asset".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let artifact = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_artifact("implement")
        .unwrap();
    assert_eq!(artifact["changed_files"], json!(["asset.bin"]));
    assert_eq!(artifact["file_line_stats"], Value::Null);
}

#[tokio::test]
async fn mutating_step_transcript_records_invalid_attempts_before_success() {
    let (_temp, target) = temp_git_repo();
    let mut implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    implement.retries.structured_repair_retries = 2;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action(|_| Ok(scripted_invalid_json_response("first invalid output"))),
            scripted_action(|_| Ok(scripted_invalid_json_response("second invalid output"))),
            scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "final implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let completed = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "implement".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(
        implement.artifact.as_deref(),
        Some("03-implement/output.json")
    );
    for attempt in 1..=3 {
        let execution = metadata.step_execution("implement", attempt).unwrap();
        let path = format!("{}/transcript.md", execution.execution_dir);
        assert!(implement.auxiliary_artifacts.iter().any(|artifact| {
            artifact.label == format!("attempt-{attempt:02}/transcript.md")
                && artifact.path == path
                && artifact.kind == StepAuxiliaryArtifactKind::Transcript
        }));
    }
    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(artifact["validation_summary"], "not run");
    let attempt_1 =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    let attempt_2 =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 2)).unwrap();
    let attempt_3 = store.attempt_transcript_artifact_path("implement", 3);
    assert!(attempt_1.contains("first invalid output"));
    assert!(attempt_2.contains("second invalid output"));
    assert!(!attempt_3.exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn mutating_step_transcript_strips_prefixed_structured_stdout() {
    let output = json!({
        "changed_files": [],
        "summary": "implementation complete",
        "validation_summary": "not run"
    });
    let plain_json = serde_json::to_string(&output).unwrap();
    let codex_stderr = format!(
        "Codex app-server initialized: codex-test\n{}\nhuman stderr\n",
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": "turn/completed",
            "params": {
                "turn": {
                    "items": [{
                        "type": "agentMessage",
                        "text": plain_json.clone()
                    }]
                }
            }
        }))
        .unwrap()
    );
    let codex_jsonl = format!(
        "{{\"type\":\"thread.started\",\"thread_id\":\"abc\"}}\n\
         human codex progress\n\
         {{\"type\":\"agent_message\",\"text\":{}}}\n\
         {{\"type\":\"turn.completed\"}}\n",
        serde_json::to_string(&plain_json).unwrap()
    );

    for (stdout, expected_log) in [
        (
            format!("human plain progress\n{plain_json}\n"),
            "human plain progress",
        ),
        (codex_jsonl, "human codex progress"),
    ] {
        let (_temp, target) = temp_git_repo();
        let implement =
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
                .unwrap();
        let output = output.clone();
        let codex_stderr = codex_stderr.clone();
        let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
            "implement".into(),
            vec![scripted_action(move |request| {
                fs::write(request.cwd.join("README.md"), "final implementation\n")?;
                Ok(HarnessResponse {
                    stdout: stdout.clone(),
                    stderr: codex_stderr.clone(),
                    final_prompt: Some(request.prompt.clone()),
                    output: Some(HarnessOutput::Json(output.clone())),
                    user_question: None,
                    actual_invocation: None,
                    usage: crate::artifacts::StepUsageMetrics::default(),
                    request_usage: Vec::new(),
                })
            })],
        )]));
        let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

        let completed = runner
            .start(
                "single",
                WorkflowInput {
                    user_prompt: "implement".into(),
                    target: target.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
            )
            .await
            .unwrap();

        assert_eq!(completed.status, TaskStatus::Completed);
        let store = ArtifactStore::open(&target, completed.task_id).unwrap();
        let transcript =
            fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
        assert!(transcript.contains(expected_log));
        assert!(transcript.contains("human stderr"));
        assert!(!transcript.contains("\"validation_summary\":\"not run\""));
        assert!(!transcript.contains("\"type\":\"agent_message\""));
        assert!(!transcript.contains("\"type\":\"turn.completed\""));
        assert!(!transcript.contains("\"jsonrpc\":\"2.0\""));
        let stderr = fs::read_to_string(store.stderr_path("implement")).unwrap();
        assert!(stderr.contains("\"jsonrpc\":\"2.0\""));
        let artifact: serde_json::Value = read_json(store.artifact_path("implement")).unwrap();
        assert_eq!(artifact["validation_summary"], "not run");
    }
}

#[tokio::test]
async fn workflow_transcript_records_raw_stream_events_only() {
    let (_temp, target) = temp_git_repo();
    let response = plan_value("raw stream response");
    let response_json = serde_json::to_string(&response).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::stream(
            vec!["first\x1b[31m\n".into(), "second\rDone\x1b[K\n".into()],
            vec!["warn\n".into()],
            response.clone(),
        )],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);

    let outcome = runner
        .start(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let transcript = fs::read_to_string(store.step_transcript_path("plan")).unwrap();
    assert_eq!(
        crate::artifacts::visible_transcript_text(&transcript),
        format!("first\x1b[31m\nsecond\rDone\x1b[K\nwarn\n{response_json}")
    );
    assert!(!transcript.contains("Harness attempt"));
    assert!(!transcript.contains("Forgra input"));
    assert_eq!(
        fs::read_to_string(store.stdout_path("plan")).unwrap(),
        format!("first\x1b[31m\nsecond\rDone\x1b[K\n{response_json}")
    );
    assert_eq!(
        fs::read_to_string(store.stderr_path("plan")).unwrap(),
        "warn\n"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn lifecycle_refresh_reconstructs_modify_delete() {
    check_lifecycle_conflict(true).await;
}

#[tokio::test]
async fn conflict_scope_stale_dialog_cannot_decide_a_new_proposal() {
    let (_tmp, target, runner, store, _) = scope_refresh_fixture("tests", true).await;
    let id = store.task_id();
    let displayed = DisplayedConflictReview {
        review: store
            .read_metadata()
            .unwrap()
            .step("tests")
            .unwrap()
            .retry_state
            .conflict_review
            .unwrap(),
        verified: true,
    };
    let source = || CheckpointSource::Dashboard(Some(displayed), None, None);
    accept_checkpoint(&target, id, "tests", source()).unwrap();
    advance_target(&target, "other", "moved\n", "advance HEAD").unwrap();
    let next = runner.resume(&target, id).await.unwrap();
    assert_eq!(next.status, TaskStatus::WaitingForUser);
    let path = store.question_path("tests");
    assert!(accept_checkpoint(&target, id, "tests", source()).is_err());
    assert!(reject_checkpoint(&target, id, "tests", "retry", source()).is_err());
    assert!(dismiss_checkpoint_for_dashboard(&target, id, "tests", Some(displayed), None).is_err());
    assert_eq!(store.question_path("tests"), path);
    assert!(conflict_scope::pending(
        &store.read_metadata().unwrap(),
        "tests"
    ));
    dismiss_plan_approval(&target, id, "tests").unwrap();
    assert!(accept_checkpoint(&target, id, "tests", source()).is_err());
}

#[tokio::test]
async fn conflict_scope_damaged_proposal_can_only_replay_verified_input() {
    for dismissed in [false, true] {
        let (_tmp, target, runner, store, fake) = scope_refresh_fixture("tests", false).await;
        let id = store.task_id();
        let proposal =
            latest_step_execution_file(&store, "tests_conflict_resolution", "conflict-scope.json");
        let input = proposal.with_file_name("scope-input.patch");
        let original = fs::read(&input).unwrap();
        if dismissed {
            fs::write(&proposal, "damaged").unwrap();
        } else {
            fs::remove_file(&proposal).unwrap();
        }
        assert!(accept_plan_approval(&target, id, "tests").is_err());
        fs::write(&input, "untrusted replacement").unwrap();
        assert!(reject_plan_approval(&target, id, "tests", "").is_err());
        assert!(store.question_path("tests").exists());
        fs::write(&input, original).unwrap();
        let done = if dismissed {
            dismiss_plan_approval(&target, id, "tests").unwrap();
            runner.retry_step(&target, id, "tests").await.unwrap()
        } else {
            reject_plan_approval(&target, id, "tests", "stay in scope").unwrap();
            runner.resume(&target, id).await.unwrap()
        };
        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(fake.calls().len(), 4);
        let patch = fs::read_to_string(store.final_patch_path()).unwrap();
        assert!(patch.contains("+resolved") && !patch.contains("updated"));
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_lifecycle_refresh_blocks_non_conflict_apply_failure() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("new.txt"), "implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );

    let waiting = runner
        .start(
            "steps",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();
    fs::create_dir_all(target.join("new.txt")).unwrap();
    fs::write(target.join("new.txt").join("nested.txt"), "target dir\n").unwrap();
    commit_all(&target, "add directory at patch path");
    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let blocked = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert_eq!(adapter.calls(), ["plan", "implement"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let review = store
        .read_metadata()
        .unwrap()
        .step("review")
        .unwrap()
        .clone();
    assert_eq!(review.status, StepStatus::Blocked);
    assert!(
        review
            .error
            .as_deref()
            .is_some_and(|error| error.contains("workflow lifecycle refresh patch replay failed")),
        "{review:?}"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_lifecycle_refresh_survives_two_target_changes_during_resolution() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                scripted_json_response(plan_value("## Plan\n- one"))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review_worktree_refresh_conflict_resolution".into(),
            vec![
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved first\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during resolution\n",
                            "advance during lifecycle resolution",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved while target advanced"
                            }))
                    }
                }),
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved second\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during second resolution\n",
                            "advance during second lifecycle resolution",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved while target advanced again"
                            }))
                    }
                }),
                scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "resolved second\n")?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved after stale retries"
                    }))
                }),
            ],
        ),
        (
            "review".into(),
            vec![scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "resolved second\n"
                );
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );

    let waiting = runner
        .start(
            "steps",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();
    advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review_worktree_refresh_conflict_resolution",
            "review_worktree_refresh_conflict_resolution",
            "review_worktree_refresh_conflict_resolution",
            "review"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("review")
            .unwrap()
            .retry_state
            .lifecycle_refresh_stale_head_retries_used,
        2
    );
    let resolver_executions = metadata
        .step_executions
        .iter()
        .filter(|execution| {
            execution.role == Some(HarnessRole::ConflictResolution)
                && execution.display_label.as_deref() == Some("review-conflict-resolution")
        })
        .collect::<Vec<_>>();
    assert_eq!(resolver_executions.len(), 3);
    for (execution, summary) in [
        (resolver_executions[0], "resolved while target advanced"),
        (
            resolver_executions[1],
            "resolved while target advanced again",
        ),
        (resolver_executions[2], "resolved after stale retries"),
    ] {
        for file_name in [
            WORKTREE_REFRESH_GIT_APPLY_LOG,
            CONFLICT_RESOLUTION_PROMPT_FILE,
            CONFLICT_RESOLUTION_OUTPUT_FILE,
        ] {
            assert_execution_artifact(&store, execution, file_name);
        }
        let output: ConflictResolutionResult = read_json(
            store
                .root()
                .join(&execution.execution_dir)
                .join(CONFLICT_RESOLUTION_OUTPUT_FILE),
        )
        .unwrap();
        assert_eq!(output.summary, summary);
    }
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("resolved second"));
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_reconstructs_mixed_conflicts() {
    check_implement_preflight_retry(false, true).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn mutating_run_retains_idle_pool_slots_independent_of_tui_max_active() {
    let (_temp, target) = temp_git_repo();
    seed_idle_pooled_worktrees(&target, 2);
    assert_eq!(pooled_worktree_dir_count(&target), 2);
    write_tui_config(&target, r#"{"tasks":{"max_active":1}}"#);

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

    let outcome = runner
        .start(
            "mutating",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(pooled_worktree_dir_count(&target), 2);
}

#[tokio::test]
async fn readonly_tests_mutation_stops_without_queueing_apply() {
    let (_temp, target) = temp_git_repo();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: vec![worktree_mutating_test_command(&target)],
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![
            Box::new(SingleStepWorkflow { step: tests }) as Box<dyn Workflow>
        ])
        .unwrap(),
        HarnessAdapterMap::new(),
    );

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("tests").unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(step.warnings.is_empty());
    assert_read_only_violation_path(
        &store,
        &metadata,
        "tests",
        1,
        "created",
        "readonly-check-mutated.txt",
    );
    let worktree = step.worktree.as_ref().expect("retained worktree");
    assert!(!worktree.join("readonly-check-mutated.txt").exists());
    let (_stdout, stderr) = store.read_logs("tests").unwrap();
    assert!(stderr.contains("read-only mutation policy violation"));
    assert!(
        QueueStore::new(target.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn cancellation_stops_active_fake_step_and_keeps_resumable_run() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::wait_until_cancelled()],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());
    let token = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: token.clone(),
        event_sender: None,
        ..TaskControl::default()
    };
    let target_for_run = target.clone();

    let handle = tokio::spawn(async move {
        runner
            .start_controlled(
                "readonly",
                WorkflowInput {
                    user_prompt: "test".into(),
                    target: target_for_run,
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
                control,
            )
            .await
            .unwrap()
    });

    for _ in 0..50 {
        if fake.calls() == ["plan"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    token.cancel();

    let outcome = handle.await.unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("aborted by user"))
    );
}
