use super::*;

#[tokio::test]
async fn harness_stream_batcher_flushes_on_window_boundary() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "first".to_owned(),
            )
            .is_empty()
    );
    tokio::time::sleep(HARNESS_STREAM_BATCH_WINDOW + Duration::from_millis(10)).await;

    assert_eq!(
        batcher.flush_due(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "first".to_owned(),
        }]
    );
}

#[test]
fn harness_stream_batcher_flushes_at_byte_cap() {
    let mut batcher = HarnessStreamBatcher::default();
    let chunk = "x".repeat(HARNESS_STREAM_BATCH_BYTE_CAP);

    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stdout,
            "plan".to_owned(),
            chunk.clone()
        ),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk,
        }]
    );
    assert!(!batcher.has_pending());
}

#[test]
fn harness_stream_batcher_preserves_acp_snapshots() {
    let mut batcher = HarnessStreamBatcher::default();
    let event = |body: &str| {
        TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), body)
            .with_item_id(Some("same".into()))
    };
    assert!(batcher.push_semantic("plan".into(), event("a")).is_empty());
    assert_eq!(batcher.push_semantic("plan".into(), event("ab")).len(), 1);
    assert_eq!(batcher.pending_semantic.unwrap().event.body(), "ab");
}

#[test]
fn harness_stream_batcher_flushes_semantic_before_paired_raw_stream() {
    let mut batcher = HarnessStreamBatcher::default();
    let semantic = TranscriptEvent::agent("hello");

    assert!(
        batcher
            .push_semantic("plan".to_owned(), semantic.clone())
            .is_empty()
    );
    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "hello".to_owned(),
            )
            .is_empty()
    );

    assert_eq!(
        batcher.flush(),
        vec![
            HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: semantic,
            },
            HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "hello".to_owned(),
            },
        ]
    );
}

#[test]
fn raw_harness_stream_after_existing_semantic_transcript_is_recorded_as_tool_output() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let control = TaskControl::default();
    store
        .append_attempt_transcript_event(
            "plan",
            1,
            &TranscriptEvent::tool_output(
                Some("workflow/stdout".to_owned()),
                Some("workflow".to_owned()),
                "preflight\n",
            ),
        )
        .unwrap();
    let mut stream_capture = transcript_stream_capture_for_attempt(&store, "plan", 1).unwrap();

    let mut event_batcher = HarnessStreamBatcher::default();
    record_and_forward_batched_harness_events(
        &store,
        &control,
        "plan",
        1,
        &mut stream_capture,
        &mut event_batcher,
        vec![
            HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "raw stdout\n".to_owned(),
            },
            HarnessStreamEvent::Stderr {
                step_id: "plan".to_owned(),
                chunk: "raw stderr\n".to_owned(),
            },
        ],
    )
    .unwrap();

    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1))
        .expect("read transcript");
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[1].body(), "raw stdout\n");
    assert_eq!(events[2].body(), "raw stderr\n");
    assert!(matches!(
        events[1],
        TranscriptEvent::ToolOutput {
            method: Some(ref method),
            name: Some(ref name),
            ..
        } if method == "harness/stdout" && name == "harness"
    ));
    assert!(matches!(
        events[2],
        TranscriptEvent::ToolOutput {
            method: Some(ref method),
            name: Some(ref name),
            ..
        } if method == "harness/stderr" && name == "harness"
    ));
}

#[test]
fn harness_stream_batcher_preserves_order_across_stream_switches() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "out1".to_owned(),
            )
            .is_empty()
    );
    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stderr,
            "plan".to_owned(),
            "err1".to_owned(),
        ),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "out1".to_owned(),
        }]
    );
    assert_eq!(
        batcher.push(
            BatchedHarnessStreamKind::Stdout,
            "review".to_owned(),
            "out2".to_owned(),
        ),
        vec![HarnessStreamEvent::Stderr {
            step_id: "plan".to_owned(),
            chunk: "err1".to_owned(),
        }]
    );
    assert_eq!(
        batcher.flush(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "review".to_owned(),
            chunk: "out2".to_owned(),
        }]
    );
}

#[test]
fn harness_stream_batcher_combines_same_stream_until_completion_flush() {
    let mut batcher = HarnessStreamBatcher::default();

    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "one".to_owned(),
            )
            .is_empty()
    );
    assert!(
        batcher
            .push(
                BatchedHarnessStreamKind::Stdout,
                "plan".to_owned(),
                "two".to_owned(),
            )
            .is_empty()
    );

    assert_eq!(
        batcher.flush(),
        vec![HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "onetwo".to_owned(),
        }]
    );
}

#[tokio::test]
async fn missing_selected_skill_rejects_run_start() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("source"))],
    )]));
    let runner = fake_runner(Box::new(SkillWorkflow), fake.clone());

    let error = runner
        .start_controlled(
            "skill_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
        )
        .await
        .unwrap_err();
    let error = format!("{error:#}");

    assert!(error.contains("pinning skill selected for step 'plan'"));
    assert!(error.contains("skill 'source-skill' was not discovered"));
    assert!(fake.requests().is_empty());
}
