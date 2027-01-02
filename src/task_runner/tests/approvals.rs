use super::*;

#[test]
fn harness_answer_text_quotes_all_multi_selected_choices_and_notes() {
    let answer = json!({
        "index": 1,
        "answer": "A",
        "indices": [1, 2],
        "answers": ["A", "B"],
        "notes": "custom"
    });
    assert_eq!(
        harness_answer_text(HarnessAnswerQuoteSource {
            answer: &answer,
            notes: Some("custom"),
            selected_index: Some(0),
            options: &[],
        }),
        "A, B\ncustom"
    );
    let answer = json!({"index": 1, "answer": "A", "indices": [1, 2], "answers": ["A", "B"]});
    assert_eq!(
        harness_answer_text(HarnessAnswerQuoteSource {
            answer: &answer,
            notes: None,
            selected_index: Some(0),
            options: &[],
        }),
        "A, B"
    );
    let legacy = json!({"index": 1, "answer": "A", "indices": [1, 2]});
    let options = ["A", "B"]
        .map(|label| UserQuestionOption {
            label: label.into(),
            ..Default::default()
        })
        .to_vec();
    assert_eq!(
        harness_answer_text(HarnessAnswerQuoteSource {
            answer: &legacy,
            notes: None,
            selected_index: Some(0),
            options: &options,
        }),
        "A, B"
    );
}

#[test]
fn completing_non_checkpoint_markdown_preserves_task_title() {
    let (_temp, root) = temp_utf8_dir();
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
    let mut metadata = TaskMetadata::new("single", root.clone(), None, TaskKind::Workflow, 1);
    metadata.title = "Original prompt title".to_owned();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let markdown = "# **Not** _Canonical_";

    complete_step(
        &store,
        &mut metadata,
        &step,
        &HarnessOutput::Markdown(markdown.to_owned()),
    )
    .unwrap();

    assert_eq!(metadata.title, "Original prompt title");
    assert_eq!(
        store.read_metadata().unwrap().title,
        "Original prompt title"
    );
    assert_eq!(store.read_markdown_artifact("notes").unwrap(), markdown);
}

#[test]
fn harness_stream_batcher_flushes_before_user_question() {
    let (_temp, root) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(event_sender),
        ..TaskControl::default()
    };
    let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Antigravity);
    let mut batcher = HarnessStreamBatcher::default();
    let mut stream_capture = TranscriptStreamCapture::default();

    record_and_forward_harness_event(
        &store,
        &control,
        "plan",
        1,
        HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "pending output\n".to_owned(),
        },
        &mut stream_capture,
        &mut formatter,
        &mut batcher,
    )
    .unwrap();
    record_and_forward_harness_event(
        &store,
        &control,
        "plan",
        1,
        HarnessStreamEvent::UserQuestion {
            step_id: "plan".to_owned(),
            batch: HarnessUserQuestion {
                explain: None,
                question: "Continue?".to_owned(),
                options: Vec::new(),
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }
            .into(),
        },
        &mut stream_capture,
        &mut formatter,
        &mut batcher,
    )
    .unwrap();

    assert_eq!(
        event_receiver.try_recv().unwrap(),
        TaskEvent::Harness(HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "pending output\n".to_owned(),
        })
    );
    assert_eq!(
        event_receiver.try_recv().unwrap(),
        TaskEvent::Harness(HarnessStreamEvent::UserQuestion {
            step_id: "plan".to_owned(),
            batch: HarnessUserQuestion {
                explain: None,
                question: "Continue?".to_owned(),
                options: Vec::new(),
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }
            .into(),
        })
    );
    assert_eq!(
        crate::artifacts::visible_transcript_text(
            &fs::read_to_string(store.transcript_path()).unwrap()
        ),
        "pending output\n"
    );
}

#[test]
fn auto_answered_question_follows_pending_output_and_records_step_answer() {
    let (_temp, root) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let control = TaskControl {
        event_sender: Some(event_sender),
        ..TaskControl::default()
    };
    let mut formatter = CodexJsonlDisplayFormatter::for_harness(HarnessKind::Antigravity);
    let mut batcher = HarnessStreamBatcher::default();
    let mut stream_capture = TranscriptStreamCapture::default();
    let question = HarnessUserQuestion {
        explain: Some(crate::user_questions::ExplainIdentity::new(false)),
        question: "Pick a mode".to_owned(),
        options: vec![
            UserQuestionOption {
                label: "Alpha".into(),
                recommended: true,
                ..Default::default()
            },
            UserQuestionOption {
                label: "Beta".into(),
                ..Default::default()
            },
        ],
        kind: HarnessQuestionKind::Clarification,
        restored_indices: Vec::new(),
    };
    let answer = crate::user_questions::resolve_recommended_auto_answer(&question, false, None)
        .unwrap()
        .to_live_answer(None);

    for event in [
        HarnessStreamEvent::Stdout {
            step_id: "plan".to_owned(),
            chunk: "pending output\n".to_owned(),
        },
        HarnessStreamEvent::AutoAnsweredQuestion {
            step_id: "plan".to_owned(),
            question: Box::new(question),
            answer,
        },
    ] {
        record_harness_invocation_event(
            &store,
            &mut metadata,
            "plan",
            "plan",
            0,
            "plan",
            1,
            &control,
            None,
            event,
            &mut stream_capture,
            &mut formatter,
            &mut batcher,
            None,
        )
        .unwrap();
    }

    let mut forwarded = Vec::new();
    while let Ok(TaskEvent::Harness(event)) = event_receiver.try_recv() {
        forwarded.push(event);
    }
    let stdout = forwarded
        .iter()
        .position(|event| matches!(event, HarnessStreamEvent::Stdout { .. }))
        .unwrap();
    let auto = forwarded
        .iter()
        .position(|event| matches!(event, HarnessStreamEvent::AutoAnsweredQuestion { .. }))
        .unwrap();
    assert!(stdout < auto, "{forwarded:?}");
    let transcript = fs::read_to_string(store.transcript_path()).unwrap();
    let output = transcript.find("pending output").unwrap();
    let exchange = transcript.find("**Auto (recommended)** Alpha").unwrap();
    assert!(output < exchange, "{transcript}");
    assert!(!transcript.contains("**You**"), "{transcript}");
    let answers = store.step_user_answers("plan").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].kind, StepUserAnswerKind::Clarification);
    assert_eq!(answers[0].answer["answer"], "Alpha");
    assert_ne!(metadata.status, TaskStatus::WaitingForUser);
}

#[test]
fn live_answer_channel_closed_blocked_task_is_actionable_and_preserves_answers() {
    let (_temp, target) = temp_git_repo();
    let store = create_live_answer_channel_closed_blocked_task(&target);
    let mut metadata = store.read_metadata().unwrap();

    assert_eq!(
        actionable_blocked_task_recovery(&store, &metadata),
        Some(ActionableBlockedTaskRecovery::LiveAnswerChannelClosed {
            step_id: "plan".to_owned()
        })
    );
    assert_eq!(store.step_user_answers("plan").unwrap().len(), 1);

    let graph = metadata.graph.clone().unwrap();
    prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();

    assert_eq!(metadata.status, TaskStatus::Queued);
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Pending);
    assert!(plan.error.is_none());
    assert!(plan.artifact.is_none());
    assert!(!store.question_path("plan").exists());
    let answers = store.step_user_answers("plan").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].answer["answer"], "Behavior-preserving");
}

#[test]
fn ordinary_blocked_failure_keeps_checkpoint_behavior_and_is_not_reset() {
    let (_temp, target) = temp_git_repo();
    let store = create_ordinary_blocked_failure_task(&target);
    let mut metadata = store.read_metadata().unwrap();

    assert_eq!(
        actionable_blocked_task_recovery(&store, &metadata),
        Some(ActionableBlockedTaskRecovery::Checkpoint {
            step_id: "plan".to_owned(),
            presentation: UserQuestionPresentation::Failure {
                step: "plan".to_owned()
            }
        })
    );

    let graph = metadata.graph.clone().unwrap();
    prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();

    assert_eq!(metadata.status, TaskStatus::Blocked);
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Failed);
    assert_eq!(
        plan.error.as_deref(),
        Some("harness headless pty timed out after 30s")
    );
}

fn failed_waiting_checkpoint_task(
    target: &Utf8Path,
    step: &Step,
    workflow_id: &str,
) -> ArtifactStore {
    let graph = WorkflowGraph::new(vec![step.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        workflow_id,
        target.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.set_test_graph(graph);
    let mut step_meta = StepTaskMetadata::pending(step);
    step_meta.attempts = 1;
    metadata.steps = vec![step_meta];
    let store = ArtifactStore::create(target, &metadata).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    queue_failure_checkpoint(&store, &mut metadata, step, "planning exploded").unwrap();
    store
}

#[test]
fn failed_plan_checkpoint_refuses_accept_without_mutation() {
    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &plan, "failed_plan");
    let task_id = store.task_id();
    let before = store.read_metadata().unwrap();
    let question_before = fs::read(store.question_path("plan")).unwrap();

    let error = accept_plan_approval(&target, task_id, "plan").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("A failed Plan cannot be skipped"),
        "{error:#}"
    );

    let after = store.read_metadata().unwrap();
    assert_eq!(after.status, before.status);
    assert_eq!(
        after.step("plan").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(
        after.step("plan").unwrap().pending_question,
        before.step("plan").unwrap().pending_question
    );
    assert_eq!(after.step("plan").unwrap().attempts, 1);
    assert_eq!(
        fs::read(store.question_path("plan")).unwrap(),
        question_before
    );
    assert!(store.failure_retries_for_step("plan").unwrap().is_empty());
}

#[test]
fn failed_plan_checkpoint_retry_resets_and_dismiss_blocks() {
    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &plan, "failed_plan_retry");
    let task_id = store.task_id();

    reject_plan_approval(&target, task_id, "plan", "try again").unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Pending);
    let retries = store.failure_retries_for_step("plan").unwrap();
    assert_eq!(retries.len(), 1);
    assert_eq!(retries[0].feedback, "try again");

    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &plan, "failed_plan_dismiss");
    let task_id = store.task_id();
    let outcome = dismiss_plan_approval(&target, task_id, "plan").unwrap();
    assert_eq!(outcome.status, TaskStatus::Blocked);
    assert_eq!(
        store.read_metadata().unwrap().step("plan").unwrap().status,
        StepStatus::Blocked
    );
}

#[test]
fn generic_failed_steps_still_accept_and_skip_including_id_plan() {
    let (_temp, target) = temp_git_repo();
    let gate = read_only_step::<GateResult>("gate", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &gate, "failed_generic");
    accept_plan_approval(&target, store.task_id(), "gate").unwrap();
    assert_eq!(
        store.read_metadata().unwrap().step("gate").unwrap().status,
        StepStatus::Skipped
    );

    let (_temp, target) = temp_git_repo();
    let generic_plan =
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &generic_plan, "failed_generic_plan");
    accept_plan_approval(&target, store.task_id(), "plan").unwrap();
    assert_eq!(
        store.read_metadata().unwrap().step("plan").unwrap().status,
        StepStatus::Skipped
    );
}

#[test]
fn queued_failure_questions_use_retry_stop_only_for_workflow_plan() {
    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &plan, "queued_plan_failure");
    let queued: QueuedUserQuestion = read_json(store.question_path("plan")).unwrap();
    assert_eq!(
        queued.question,
        "Step 'plan' failed. Retry it or stop the workflow."
    );

    let (_temp, target) = temp_git_repo();
    let replan = Step::harness_markdown(
        "replan",
        HarnessKind::FakeCodex,
        "replan",
        Vec::new(),
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::Replan);
    let store = failed_waiting_checkpoint_task(&target, &replan, "queued_replan_failure");
    let queued: QueuedUserQuestion = read_json(store.question_path("replan")).unwrap();
    assert_eq!(
        queued.question,
        "Replan failed. Retry, Use original plan, or Stop."
    );

    let (_temp, target) = temp_git_repo();
    let gate = read_only_step::<GateResult>("gate", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let store = failed_waiting_checkpoint_task(&target, &gate, "queued_generic_failure");
    let queued: QueuedUserQuestion = read_json(store.question_path("gate")).unwrap();
    assert_eq!(
        queued.question,
        "Step 'gate' failed. Continue to skip this step, retry it, or stop the workflow."
    );
}

#[test]
fn failed_replan_still_accepts_original_plan_fallback() {
    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Automatic);
    let replan = Step::harness_markdown(
        "replan",
        HarnessKind::FakeCodex,
        "replan",
        vec!["plan".to_owned()],
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::Replan)
    .with_automation(StepAutomationMode::Automatic);
    let graph = WorkflowGraph::new(vec![plan.clone(), replan.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "failed_replan_fallback",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.set_test_graph(graph);
    let mut plan_meta = StepTaskMetadata::pending(&plan);
    plan_meta.attempts = 1;
    let mut replan_meta = StepTaskMetadata::pending(&replan);
    replan_meta.attempts = 1;
    metadata.steps = vec![plan_meta, replan_meta];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "## Plan\n- original")
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let original = metadata.latest_step_execution("plan").unwrap().sequence;
    metadata
        .update_step("plan", |step| {
            step.status = StepStatus::Completed;
        })
        .unwrap();
    metadata
        .step_mut("replan")
        .unwrap()
        .retry_state
        .original_plan = Some(original);
    queue_failure_checkpoint(&store, &mut metadata, &replan, "replan offline").unwrap();

    accept_plan_approval(&target, store.task_id(), "replan").unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("replan").unwrap().status, StepStatus::Skipped);
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Completed);
}

#[test]
fn blocked_checkpoint_dismiss_keeps_existing_block_reason() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);

    let before = store
        .read_metadata()
        .unwrap()
        .step("review")
        .unwrap()
        .error
        .clone();
    let outcome = dismiss_plan_approval(&target, store.task_id(), "review").unwrap();
    let metadata = store.read_metadata().unwrap();

    assert_eq!(outcome.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Blocked);
    assert_eq!(metadata.step("review").unwrap().error, before);
}

#[test]
fn difficulty_manual_codex_switch_preserves_inherited_full_access() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_role_profile(&target, HarnessRole::ImplementMedium, |p| {
        p.harness = HarnessKind::Antigravity;
        p.approval_policy = Some(ApprovalPolicy::FullAccess);
    })
    .unwrap();
    let settings = load_graph_execution_settings(&target, &target).unwrap();
    let graph = crate::workflows::built_in_registry()
        .unwrap()
        .require("plan_implement_review")
        .unwrap()
        .graph(&workflow_input(&target, "test"))
        .unwrap();
    let resolve = |harness, approval_policy| {
        let options = TaskOptions::with_step_harness_overrides([(
            "implement".into(),
            StepHarnessOverride {
                harness: Some(harness),
                approval_policy,
                ..Default::default()
            },
        )]);
        resolved_step_harness_profile(
            graph.step("implement").unwrap(),
            Some(HarnessRole::ImplementMedium),
            &options,
            &settings.harness_config,
            &settings.model_catalog,
        )
        .approval_policy
    };
    let full = Some(ApprovalPolicy::FullAccess);
    assert_eq!(resolve(HarnessKind::Codex, None), full);
    assert_eq!(resolve(HarnessKind::Antigravity, None), full);
    assert_eq!(resolve(HarnessKind::Codex, full), full);
}

#[test]
fn saved_full_access_snapshot_is_preserved_and_missing_snapshot_uses_role_policy() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_role_profile(&target, HarnessRole::ImplementMedium, |p| {
        p.harness = HarnessKind::Codex;
        p.approval_policy = Some(ApprovalPolicy::Auto);
    })
    .unwrap();
    let settings = load_graph_execution_settings(&target, &target).unwrap();
    let graph = crate::workflows::built_in_registry()
        .unwrap()
        .require("plan_implement_review")
        .unwrap()
        .graph(&workflow_input(&target, "test"))
        .unwrap();
    let step = graph.step("implement").unwrap();
    let mut options = TaskOptions::default();
    options.profile_approvals.insert(
        HarnessRole::ImplementMedium,
        Some(ApprovalPolicy::FullAccess),
    );
    let (profile, _) = explained_profile(
        step,
        Some(HarnessRole::ImplementMedium),
        &options,
        &settings.harness_config,
        &settings.model_catalog,
    );
    assert_eq!(profile.approval_policy, Some(ApprovalPolicy::FullAccess));

    let mut options = TaskOptions::default();
    options
        .profile_approvals
        .insert(HarnessRole::WorkflowPlan, None);
    let (profile, _) = explained_profile(
        step,
        Some(HarnessRole::ImplementHigh),
        &options,
        &settings.harness_config,
        &settings.model_catalog,
    );
    assert_eq!(profile.approval_policy, None);
}

#[test]
fn completed_checkpoint_question_file_is_recovered_and_removed_on_accept() {
    let (_temp, target) = temp_git_repo();
    let step = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step.clone()])
        .final_step("plan")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new("single", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    metadata.set_test_graph(graph);
    let mut step_meta = StepTaskMetadata::pending(&step);
    step_meta.attempts = 1;
    step_meta.mark_completed("artifacts/plan.md".to_owned());
    metadata.steps = vec![step_meta];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "## Plan\n- approve")
        .unwrap();
    store
        .write_question(
            "plan",
            &QueuedUserQuestion {
                explain: None,
                task_id: metadata.id,
                step_id: "plan".to_owned(),
                question: "Approve the plan?".to_owned(),
                presentation: UserQuestionPresentation::PlanApproval {
                    plan_step: "plan".to_owned(),
                },
                question_kind: None,
                resolver_invocation: None,
                options: Vec::new(),
                remaining: Default::default(),
                output_schema: step.output_schema.clone(),
                restored_indices: Vec::new(),
            },
        )
        .unwrap();

    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        reconcile_queued_user_question(&store, &mut metadata).unwrap(),
        Some("plan".to_owned())
    );
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("plan").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(
        metadata.step("plan").unwrap().artifact.as_deref(),
        Some("01-plan/plan.md")
    );

    let accepted = accept_plan_approval(&target, metadata.id, "plan").unwrap();
    assert_eq!(accepted.status, TaskStatus::Stopped);
    assert!(!store.question_path("plan").exists());
}

#[test]
fn completed_checkpoint_question_file_without_artifact_is_ignored() {
    let (_temp, target) = temp_git_repo();
    let step = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step.clone()])
        .final_step("plan")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new("single", target.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    metadata.set_test_graph(graph);
    let mut step_meta = StepTaskMetadata::pending(&step);
    step_meta.attempts = 1;
    step_meta.mark_completed("artifacts/missing-plan.md".to_owned());
    metadata.steps = vec![step_meta];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_question(
            "plan",
            &QueuedUserQuestion {
                explain: None,
                task_id: metadata.id,
                step_id: "plan".to_owned(),
                question: "Approve the plan?".to_owned(),
                presentation: UserQuestionPresentation::PlanApproval {
                    plan_step: "plan".to_owned(),
                },
                question_kind: None,
                resolver_invocation: None,
                options: Vec::new(),
                remaining: Default::default(),
                output_schema: step.output_schema.clone(),
                restored_indices: Vec::new(),
            },
        )
        .unwrap();

    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        reconcile_queued_user_question(&store, &mut metadata).unwrap(),
        None
    );
    assert_eq!(metadata.status, TaskStatus::Running);
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Completed);
    assert!(store.question_path("plan").exists());
}

#[test]
fn answer_rejects_other_saved_step_before_reconciling_stopped_task() {
    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, vec![]).unwrap();
    let tests = command_step("tests");
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Stopped;
    metadata.steps = vec![
        StepTaskMetadata::pending(&plan),
        StepTaskMetadata::pending(&tests),
    ];
    metadata.set_test_graph(WorkflowGraph::new(vec![plan, tests]).unwrap());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_question(
            "plan",
            &QueuedUserQuestion {
                explain: None,
                task_id: metadata.id,
                step_id: "plan".into(),
                question: "Proceed?".into(),
                presentation: UserQuestionPresentation::Question,
                question_kind: Some(HarnessQuestionKind::Clarification),
                resolver_invocation: None,
                options: vec![],
                remaining: Default::default(),
                output_schema: json!({}),
                restored_indices: Vec::new(),
            },
        )
        .unwrap();
    let before = fs::read(store.metadata_path()).unwrap();
    let error = answer_user_step(&target, metadata.id, "tests", json!({})).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("pending question is for step 'plan'")
    );
    assert_eq!(fs::read(store.metadata_path()).unwrap(), before);
    assert!(store.question_path("plan").is_file());
}

#[test]
fn render_prompt_replays_clarification_answers_only() {
    let (_temp, target) = temp_git_repo();
    let step = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![step.clone()]).unwrap();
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
    metadata.steps.push(StepTaskMetadata::pending(&step));
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .append_step_user_answer(
            "plan",
            "Which action?",
            json!({"answer": "Discard changes"}),
        )
        .unwrap();
    store
        .append_step_user_answer_with_kind(
            "plan",
            "Update Codex?",
            json!({"answer": "Skip"}),
            StepUserAnswerKind::TerminalControl,
        )
        .unwrap();

    let prompt = render_prompt(&step, &graph, &store).unwrap();

    assert!(prompt.contains("Which action?"));
    assert!(prompt.contains("Discard changes"));
    assert!(!prompt.contains("Update Codex?"));
    assert!(!prompt.contains("Skip"));
}

#[test]
fn retrying_tests_checkpoint_includes_failed_test_feedback() {
    let (_temp, target) = temp_utf8_dir();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), tests]).unwrap();
    let mut metadata =
        TaskMetadata::new("tests_prompt", target.clone(), None, TaskKind::Workflow, 1);
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let failed_tests = json!({
        "passed": false,
        "summary": "tests still failed",
        "commands": [{
            "command": ["cargo", "test"],
            "status_code": 1,
            "success": false,
            "stdout": "persistent failed stdout",
            "stderr": "persistent failed stderr"
        }]
    });
    store
        .write_artifact("tests", &failed_tests, &json!({"type": "object"}))
        .unwrap();
    assert!(matches!(
        prepare_task_test_rework(
            &store,
            &mut metadata,
            &graph,
            TaskTestReworkRequest::ManualCheckpointRejection {
                tests_step: "tests",
                feedback: "",
            },
        )
        .unwrap(),
        TaskTestReworkOutcome::Applied(_)
    ));

    let prompt = render_prompt(&implement, &graph, &store).unwrap();
    assert!(prompt.contains("## Rework feedback"));
    assert!(prompt.contains("persistent failed stdout"));
    assert!(prompt.contains("persistent failed stderr"));
}

#[test]
fn diagnostic_task_why_strips_explain_full_access_sandbox_and_opencode_agent() {
    let (_temp, target) = temp_utf8_dir();
    let config: crate::harness_config::ForgraConfig = crate::harness_config::parse_forgra_config(
        r#"{
            "roles": {"explain": "explain_custom"},
            "harness_profiles": {
                "explain_custom": {
                    "harness": "opencode",
                    "model": "opencode-go/deepseek-v4.1-flash",
                    "opencode_agent": "custom-agent",
                    "approval_policy": "full_access"
                }
            }
        }"#,
    )
    .unwrap();
    let catalog = crate::harness_catalog::HarnessCatalog::default();
    let registry = crate::workflows::built_in_registry().unwrap();
    let ask_graph = registry
        .require(crate::workflows::ASK_WORKFLOW_ID)
        .unwrap()
        .graph(&crate::workflows::types::WorkflowInput {
            user_prompt: "Why did this fail?".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        })
        .unwrap();
    let ask_step = ask_graph.steps()[0].clone();

    let mut source_meta = TaskMetadata::new("plan", target.clone(), None, TaskKind::Workflow, 1);
    source_meta.status = TaskStatus::Failed;
    let diag_origin = crate::diagnostic::Origin::workflow(&source_meta).unwrap();
    let mut diag_options = TaskOptions::default();
    diag_options.diagnostic = Some(diag_origin);

    let resolved = resolved_step_harness_profile(
        &ask_step,
        Some(HarnessRole::Explain),
        &diag_options,
        &config,
        &catalog,
    );
    assert_eq!(resolved.approval_policy, Some(ApprovalPolicy::Auto));
    assert!(resolved.codex_sandbox.is_none());
    assert!(resolved.opencode_agent.is_none());

    // Also verify Codex Explain with DangerFullAccess + FullAccess stays read-only on diagnostic.
    let codex_config: crate::harness_config::ForgraConfig =
        crate::harness_config::parse_forgra_config(
            r#"{
                "roles": {"explain": "explain_codex"},
                "harness_profiles": {
                    "explain_codex": {
                        "harness": "codex",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    }
                }
            }"#,
        )
        .unwrap();
    let codex_resolved = resolved_step_harness_profile(
        &ask_step,
        Some(HarnessRole::Explain),
        &diag_options,
        &codex_config,
        &catalog,
    );
    assert_eq!(codex_resolved.approval_policy, Some(ApprovalPolicy::Auto));
    assert!(codex_resolved.codex_sandbox.is_none());
    assert!(codex_resolved.opencode_agent.is_none());
}
