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

#[tokio::test]
async fn blocked_worktree_failed_final_release_preserves_checkpoint_decision() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let store = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata().unwrap();
    let graph = task.graph.clone().unwrap();
    capture_prompt_snapshot(&mut task, &graph).unwrap();
    let source = repo.create_worktree(task.id, "run").unwrap();
    task.steps[0].worktree = Some(source.clone());
    crate::git::run_git_status_at(&target, ["worktree", "lock", source.as_str()]).unwrap();
    blocked_worktree::block(&store, &mut task, None).unwrap();
    accept_plan_approval(&target, task.id, "plan").unwrap();
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::new()));
    assert_eq!(
        runner.resume(&target, task.id).await.unwrap().status,
        TaskStatus::Blocked
    );
    task = store.read_metadata().unwrap();
    assert!(
        task.worktree_recovery_error
            .as_deref()
            .unwrap()
            .contains("locked")
    );
    assert!(task.worktree_recovery.as_ref().unwrap().folder.is_dir());
    assert_eq!(task.steps[0].status, StepStatus::Completed);
    crate::git::run_git_status_at(&target, ["worktree", "unlock", source.as_str()]).unwrap();
    assert_eq!(
        runner.resume(&target, task.id).await.unwrap().status,
        TaskStatus::Completed
    );
    assert!(!source.exists());
    assert!(store.read_metadata().unwrap().worktree_recovery.is_none());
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
fn blocked_checkpoint_acceptance_reopens_all_actionable_checkpoint_types() {
    let (_temp, target) = temp_git_repo();

    let plan = create_blocked_plan_checkpoint(&target);
    let outcome = accept_plan_approval(&target, plan.task_id(), "plan").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        plan.read_metadata().unwrap().step("plan").unwrap().status,
        StepStatus::Completed
    );

    let review = create_blocked_review_checkpoint(&target);
    assert!(accept_plan_approval(&target, review.task_id(), "review").is_err());
    let outcome = override_blocking_review_approval(&target, review.task_id(), "review").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        review
            .read_metadata()
            .unwrap()
            .step("review")
            .unwrap()
            .status,
        StepStatus::Completed
    );
    assert!(
        review
            .read_metadata()
            .unwrap()
            .step("review")
            .unwrap()
            .warnings
            .iter()
            .any(|warning| warning.contains("blocking review override accepted"))
    );

    let tests = create_blocked_tests_checkpoint(&target);
    let outcome = accept_plan_approval(&target, tests.task_id(), "tests").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        tests.read_metadata().unwrap().step("tests").unwrap().status,
        StepStatus::Completed
    );

    let generic = create_blocked_generic_checkpoint(&target);
    let outcome = accept_plan_approval(&target, generic.task_id(), "gate").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        generic
            .read_metadata()
            .unwrap()
            .step("gate")
            .unwrap()
            .status,
        StepStatus::Completed
    );

    let failure = create_blocked_failure_checkpoint(&target);
    let outcome = accept_plan_approval(&target, failure.task_id(), "gate").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        failure
            .read_metadata()
            .unwrap()
            .step("gate")
            .unwrap()
            .status,
        StepStatus::Skipped
    );

    let git = create_blocked_git_conflict_checkpoint(&target);
    let outcome = accept_plan_approval(&target, git.task_id(), "git").unwrap();
    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(
        git.read_metadata().unwrap().step("git").unwrap().status,
        StepStatus::Running
    );
    assert!(latest_step_execution_file(&git, "git", GIT_CONFLICT_CONTINUATION_FILE).exists());
}

#[test]
fn blocked_checkpoint_rejection_resets_the_right_step_range() {
    let (_temp, target) = temp_git_repo();

    let plan = create_blocked_plan_checkpoint(&target);
    reject_plan_approval(&target, plan.task_id(), "plan", "revise").unwrap();
    let metadata = plan.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Pending);
    assert!(plan.plan_revision_path(1).exists());

    let review = create_blocked_review_checkpoint(&target);
    reject_plan_approval(&target, review.task_id(), "review", "fix it").unwrap();
    let metadata = review.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
    );
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Pending);
    assert!(review.review_rework_path(1).exists());
    let record = review.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.selected_indices, Some(vec![0]));
    let graph = metadata.graph.as_ref().unwrap();
    let prompt = render_prompt(graph.step("implement").unwrap(), graph, &review).unwrap();
    assert!(prompt.contains("blocked fixture issue"));
    assert!(prompt.contains("fix it"));

    let tests = create_blocked_tests_checkpoint(&target);
    reject_plan_approval(&target, tests.task_id(), "tests", "fix tests").unwrap();
    let metadata = tests.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
    );
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Pending);
    assert!(tests.test_rework_path(1).unwrap().exists());

    let generic = create_blocked_generic_checkpoint(&target);
    reject_plan_approval(&target, generic.task_id(), "gate", "try again").unwrap();
    let metadata = generic.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(metadata.step("gate").unwrap().status, StepStatus::Pending);
    assert!(generic.step_retry_feedback_path(1).exists());

    let failure = create_blocked_failure_checkpoint(&target);
    reject_plan_approval(&target, failure.task_id(), "gate", "retry failure").unwrap();
    let metadata = failure.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(metadata.step("gate").unwrap().status, StepStatus::Pending);
    assert!(failure.failure_retry_path(1).exists());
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
fn blocked_checkpoint_with_pending_release_keeps_its_decision() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_plan_checkpoint(&target);
    let repo = GitRepo::require(&target).unwrap();
    let mut task = store.read_metadata().unwrap();
    let config = WorktreeConfig { reuse: true };
    let source = run_worktree(&task, &repo, &config).unwrap();
    task.steps[0].worktree = Some(source.clone());
    blocked_worktree::block(&store, &mut task, None).unwrap();
    assert_eq!(run_worktree(&task, &repo, &config).unwrap(), source);
    task.steps[0].worktree = Some(source.clone());
    task.worktree_recovery.as_mut().unwrap().pending_release = Some(source);
    task.worktree_recovery_error = Some("release interrupted".into());
    store
        .write_runtime_metadata_preserving_user_fields(&mut task)
        .unwrap();
    assert!(matches!(
        actionable_blocked_task_recovery(&store, &task),
        Some(ActionableBlockedTaskRecovery::Checkpoint { .. })
    ));
    accept_plan_approval(&target, task.id, "plan").unwrap();
    task = store.read_metadata().unwrap();
    let graph = task.graph.clone().unwrap();
    blocked_worktree::finish_without_execution(&store, &mut task, &repo, &graph).unwrap();
    assert!(task.worktree_recovery.is_none());
    assert_eq!(repo.worktree_inventory(false).unwrap().counts.idle, 1);
}

#[tokio::test]
async fn live_automation_no_change_recovery_and_pending_approval() -> Result<()> {
    use StepAutomationMode::{Automatic, Manual};
    let (_temp, target) = temp_git_repo();
    let (runner, _) = builtin_with_edits(vec![empty_implementation()]);
    let options = TaskOptions::default().with_step_automation_overrides([
        ("plan".into(), Manual),
        ("replan".into(), Manual),
        ("implement".into(), Automatic),
    ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "check"),
            1,
            live_control(&[("plan", Automatic), ("implement", Manual)]),
            options,
        )
        .await?;
    let store = ArtifactStore::open(&target, task.task_id)?;
    let mut m = store.read_metadata()?;
    let auto = live_control(&[("implement", Automatic)]);
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let question = m
        .step("implement")
        .unwrap()
        .pending_question
        .clone()
        .unwrap();
    let pending = runner
        .resume_controlled(&target, task.task_id, auto.clone())
        .await?;
    assert_eq!(pending.status, TaskStatus::WaitingForUser);
    let pending = store.read_metadata()?;
    assert_eq!(
        pending.step("implement").unwrap().pending_question.as_ref(),
        Some(&question)
    );

    // Recreate an interruption before the question was published.
    store.remove_question("implement")?;
    m.set_status(TaskStatus::Stopped);
    let step = m.step_mut("implement")?;
    step.status = StepStatus::Completed;
    step.pending_question = None;
    store.replace_metadata(&m)?;
    let result = runner
        .resume_controlled(&target, task.task_id, auto)
        .await?;
    assert_eq!(result.status, TaskStatus::Completed);
    assert_eq!(store.read_metadata()?.runtime_options, m.runtime_options);
    Ok(())
}

#[tokio::test]
async fn difficulty_usage_and_elapsed_include_each_request_once_even_on_question() {
    let (_temp, target) = temp_git_repo();
    let plan = || {
        scripted_action(|_| {
            let mut response = scripted_markdown_response("Edit the cache");
            response.usage.tokens_read = 10;
            Ok(response)
        })
    };
    let classify = || {
        scripted_action(|request| {
            assert!(
                request.output_schema["properties"]
                    .get("subtasks")
                    .is_some()
            );
            let policy = request.execution.idle_recovery.policy;
            assert!(policy.enabled());
            assert_eq!(policy.max_recoveries, 0);
            assert_eq!(std::fs::read_dir(&request.cwd)?.count(), 0);
            let mut response = if request
                .prompt
                .contains("The previous response failed validation")
            {
                let mut value = difficulty_response("low", "Change one key. Verify the cache.");
                value["subtasks"] = json!([]);
                value["no_split_reason"] = json!("One cache key.");
                scripted_json_response(value)?
            } else {
                scripted_user_question_response("Need details?")
            };
            response.usage.tokens_read = 4;
            Ok(response)
        })
    };
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        ("plan".into(), vec![plan(), plan()]),
        (
            "plan_difficulty".into(),
            vec![classify(), classify(), classify(), classify()],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters)
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let task = runner
        .start(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
        )
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    for revision in 1..=2 {
        if revision == 2 {
            reject_plan_approval(&target, task.task_id, "plan", "revise").unwrap();
            runner.resume(&target, task.task_id).await.unwrap();
        }
        let metadata = store.read_metadata().unwrap();
        let step = metadata.step("plan").unwrap();
        assert_eq!(step.usage.tokens_read, revision * 18);
        assert!(step.warnings.is_empty());
        let audits = store.read_harness_invocations("plan").unwrap();
        assert_eq!(audits.len() as u64, revision * 3);
        for (execution, triple) in metadata
            .step_executions
            .iter()
            .zip(audits.as_chunks::<3>().0)
        {
            assert!(
                matches!(&execution.difficulty,Some(crate::artifacts::PlanClassification::Scored(a)) if matches!(a.breakdown,Some(crate::artifacts::Breakdown::Indivisible{..})))
            );
            assert_eq!(execution.transcripts.len(), 1);
            assert_eq!(
                execution.transcripts[0].request,
                crate::artifacts::TranscriptRequest::classification(triple[1].invocation_index)
            );
            assert_eq!(
                execution.transcripts[0].status,
                crate::artifacts::TranscriptStatus::Completed
            );
            assert_eq!(triple[1].step_id, "plan_difficulty");
            assert_eq!(triple[2].step_id, "plan_difficulty");
            assert_ne!(triple[1].invocation_index, triple[2].invocation_index);
            assert_eq!(triple[1].usage.tokens_read, 4);
            assert_eq!(triple[2].usage.tokens_read, 4);
            assert!(execution.started_at <= triple[0].started_at);
            assert!(triple[0].completed_at.unwrap() <= triple[1].started_at);
            assert!(triple[1].completed_at.unwrap() <= triple[2].started_at);
            assert!(triple[2].completed_at.unwrap() <= execution.completed_at.unwrap());
        }
        let total: u64 = metadata
            .step_executions
            .iter()
            .map(|execution| {
                (execution.completed_at.unwrap() - execution.started_at).whole_milliseconds() as u64
            })
            .sum();
        assert!(
            step.total_elapsed_ms(OffsetDateTime::now_utc())
                .abs_diff(total)
                < 100
        );
    }
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "plan_difficulty",
            "plan_difficulty",
            "plan",
            "plan_difficulty",
            "plan_difficulty"
        ]
    );
}

#[test]
fn difficulty_manual_codex_switch_requires_explicit_full_access() {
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
    assert_eq!(
        resolve(HarnessKind::Codex, None),
        Some(ApprovalPolicy::AskUser)
    );
    let full = Some(ApprovalPolicy::FullAccess);
    assert_eq!(resolve(HarnessKind::Antigravity, None), full);
    assert_eq!(resolve(HarnessKind::Codex, full), full);
}

#[tokio::test]
async fn plan_approval_models_respect_opencode_discovery_and_managed_effort() -> Result<()> {
    use plan_models::{Change, Submission};
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response("low", "Edit a file."))],
        ),
    ]));
    let runner = fake_builtin_runner(fake)
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let options = TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            role_selection: Some(crate::task_options::RoleSelection::ByDifficulty),
            harness: Some(HarnessKind::OpenCode),
            model: Some("provider/saved".into()),
            effort: Some("low".into()),
            ..Default::default()
        },
    )]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    let store = ArtifactStore::open(&target, task.task_id)?;
    let before = store.read_metadata()?;
    let plan = before.latest_step_execution("plan").unwrap();
    let mut choices = plan_models::preview(&target, &before).unwrap();
    let default = |harness| {
        choices
            .defaults
            .iter()
            .find(|s| s.step == "implement" && s.harness == harness)
            .unwrap()
            .clone()
    };
    let saved = default(HarnessKind::OpenCode);
    let antigravity = default(HarnessKind::Antigravity);
    assert_eq!(saved.model.as_deref(), Some("provider/saved"));
    assert_eq!(saved.effort.as_deref(), Some("low"));
    choices.validate(&saved)?;
    let mut catalog: HarnessCatalog = serde_json::from_value(json!({"harnesses":{"opencode":{
        "models":[{"value":"provider/saved"}],
        "discovered_effort_models":["provider/saved"]
    }}}))?;
    choices.catalog = catalog.clone();
    assert!(choices.validate(&saved).is_err());
    crate::harness_catalog::save_tui_model_catalog(&target, &catalog)?;
    let apply = |selection, pinned| {
        let mut meta = before.clone();
        plan_models::finalize(
            &target,
            &mut meta,
            Some(Submission {
                revision: None,
                refactor: None,
                sequence: plan.sequence,
                markdown: "Edit file",
                changes: &[Change { selection, pinned }],
            }),
        )?;
        Ok::<_, anyhow::Error>(meta)
    };
    assert!(apply(saved.clone(), false).is_err());
    let refreshed = plan_models::preview(&target, &before).unwrap();
    let managed = refreshed
        .defaults
        .iter()
        .find(|s| s.model == saved.model)
        .unwrap();
    // Keep the unavailable saved choice visible until the operator selects Default.
    assert_eq!(managed.effort, saved.effort);
    assert!(refreshed.validate(managed).is_err());
    let mut provider_default = managed.clone();
    provider_default.effort = None;
    refreshed.validate(&provider_default)?;

    let entry = catalog.harnesses.get_mut(&HarnessKind::OpenCode).unwrap();
    entry.models[0].efforts = vec!["low".into(), "high".into()];
    crate::harness_catalog::save_tui_model_catalog(&target, &catalog)?;
    let review = serde_json::from_value(json!({"blockers":[]}))?;
    for mut selection in [saved, antigravity] {
        selection.effort = None;
        for pinned in [false, true] {
            let mut meta = apply(selection.clone(), pinned)?;
            let opts = meta.runtime_options.as_mut().unwrap();
            opts.review_rework_effort = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
            meta.runtime_options = Some(serde_json::from_value(json!(opts))?);
            let mut invocation = before
                .step("plan")
                .unwrap()
                .latest_harness_invocation
                .clone()
                .unwrap();
            invocation.step_id = "implement".into();
            invocation.mode = StepMode::Mutating;
            invocation.harness = selection.harness;
            invocation.role = selection.role;
            invocation.requested_model.clone_from(&selection.model);
            invocation.requested_effort = None;
            invocation.actual_effort = Some("low".into());
            meta.step_mut("implement")?.latest_harness_invocation = Some(invocation);
            let preview =
                review_effort::preview(&meta, "review", ForgraConfig::default(), catalog.clone())
                    .unwrap();
            let decision = preview.current.resolve(&review, &[], None);
            assert_eq!(decision.increased, !pinned, "{decision:?}");
            assert_eq!(decision.requested.is_none(), pinned, "{decision:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn difficulty_recovery_applies_manual_rule_to_pending_and_submitted_state() {
    use crate::artifacts::PlanClassification;
    for submitted in [false, true] {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_replan_minimum(
            &target,
            crate::harness_config::RefactorMinimum::Disabled,
        )
        .unwrap();
        crate::harness_config::update_refactor_minimum(
            &target,
            crate::harness_config::RefactorMinimum::Disabled,
        )
        .unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![FakeAction::text("Preserve this plan".into()).with_usage(1, 10)],
            ),
            (
                "plan_difficulty".into(),
                vec![FakeAction::json(difficulty_response(
                    "medium",
                    "The saved plan should not be classified. Verify recovery.",
                ))],
            ),
            (
                "implement".into(),
                vec![implementation_edit("new.txt", "added")],
            ),
            (
                "review".into(),
                vec![FakeAction::json(json!({"blockers": []}))],
            ),
            (
                "git".into(),
                vec![FakeAction::json(commit_message_value("Apply edits"))],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone()).with_rate_limit_reader(Arc::new(
            ScriptedRateLimitReader::with_checks([
                unknown_rate_limit(HarnessKind::Codex),
                unknown_rate_limit(HarnessKind::Codex),
                reached_rate_limit(HarnessKind::Codex),
            ]),
        ));
        let task = runner
            .start(
                "plan_implement_review",
                workflow_input(&target, "request"),
                1,
            )
            .await
            .unwrap();
        assert_eq!(task.status, TaskStatus::Stopped);
        assert_eq!(fake.calls(), ["plan"]);
        let store = ArtifactStore::open(&target, task.task_id).unwrap();
        let mut stopped = store.read_metadata().unwrap();
        assert_eq!(
            stopped.step_executions[0].difficulty,
            Some(PlanClassification::Pending)
        );
        stopped.runtime_options = Some(
            TaskOptions::with_step_harness_overrides([
                (
                    "implement".into(),
                    StepHarnessOverride {
                        role_selection: Some(crate::task_options::RoleSelection::Manual),
                        ..Default::default()
                    },
                ),
                (
                    "review".into(),
                    StepHarnessOverride {
                        role_selection: Some(crate::task_options::RoleSelection::Manual),
                        ..Default::default()
                    },
                ),
            ])
            .with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), StepAutomationMode::Automatic),
                ("review".into(), StepAutomationMode::Automatic),
            ]),
        );
        stopped.runtime_options.as_mut().unwrap().replan_minimum =
            crate::harness_config::RefactorMinimum::Disabled;
        stopped.runtime_options.as_mut().unwrap().refactor_minimum =
            crate::harness_config::RefactorMinimum::Disabled;
        if submitted {
            stopped.step_executions[0].difficulty = Some(PlanClassification::Submitted);
        }
        store.replace_metadata(&stopped).unwrap();
        let resumed = runner.resume(&target, task.task_id).await.unwrap();
        assert_eq!(resumed.status, TaskStatus::Completed);
        assert_eq!(fake.calls(), ["plan", "implement", "review", "git"]);
        let after = store.read_metadata().unwrap();
        let plan_execution = after.latest_step_execution("plan").unwrap();
        assert_eq!(
            store.read_markdown_artifact("plan").unwrap(),
            "Preserve this plan"
        );
        assert_eq!(plan_execution.transcripts.len(), 0);
        assert_eq!(store.read_harness_invocations("plan").unwrap().len(), 1);
        assert_eq!(after.step("plan").unwrap().usage.tokens_written, 10);
        assert_eq!(plan_execution.forecast.len(), 2);
        assert!(
            plan_execution
                .forecast
                .iter()
                .all(|selection| selection.manual)
        );
        let requests = fake.requests();
        assert_eq!(
            requests
                .iter()
                .find(|request| request.step_id == "implement")
                .unwrap()
                .harness_role,
            Some(HarnessRole::ImplementMedium)
        );
        assert_eq!(
            requests
                .iter()
                .find(|request| request.step_id == "review")
                .unwrap()
                .harness_role,
            Some(HarnessRole::ReviewHigh)
        );
        let warnings = &after.step("plan").unwrap().warnings;
        if submitted {
            assert!(matches!(
                plan_execution.difficulty,
                Some(PlanClassification::Skipped { .. })
            ));
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.contains("submission was interrupted"))
            );
        } else {
            assert!(plan_execution.difficulty.is_none());
            assert!(warnings.is_empty());
        }
    }
}

#[tokio::test]
async fn interactive_import_manual_profiles_reuse_plan_without_classification() {
    use crate::artifacts::PlanClassification;
    use crate::task_options::RoleSelection::Manual;
    for automatic in [false, true] {
        for legacy_pending in [false, true] {
            let (_temp, target) = temp_git_repo();
            crate::harness_config::update_replan_minimum(
                &target,
                crate::harness_config::RefactorMinimum::Disabled,
            )
            .unwrap();
            crate::harness_config::update_refactor_minimum(
                &target,
                crate::harness_config::RefactorMinimum::Disabled,
            )
            .unwrap();
            let fake = Arc::new(FakeHarnessAdapter::with_actions([
                (
                    "plan_difficulty".into(),
                    vec![FakeAction::json(difficulty_response(
                        "low",
                        "One local edit is needed. Check the file directly.",
                    ))],
                ),
                (
                    "implement".into(),
                    vec![implementation_edit("new.txt", "added")],
                ),
                (
                    "review".into(),
                    vec![FakeAction::json(json!({"blockers": []}))],
                ),
                (
                    "git".into(),
                    vec![FakeAction::json(commit_message_value("Apply edits"))],
                ),
            ]));
            let runner = fake_builtin_runner(fake.clone())
                .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
            let options = TaskOptions::with_step_harness_overrides([
                (
                    "implement".into(),
                    StepHarnessOverride {
                        role_selection: Some(Manual),
                        ..Default::default()
                    },
                ),
                (
                    "review".into(),
                    StepHarnessOverride {
                        role_selection: Some(Manual),
                        ..Default::default()
                    },
                ),
            ])
            .with_step_automation_overrides([
                (
                    "plan".into(),
                    if automatic {
                        StepAutomationMode::Automatic
                    } else {
                        StepAutomationMode::Manual
                    },
                ),
                ("implement".into(), StepAutomationMode::Automatic),
                ("review".into(), StepAutomationMode::Automatic),
            ]);
            let import = InteractivePlan {
                plan: "Imported plan body".into(),
                transcript: crate::artifacts::encode_transcript_event(
                    &crate::artifacts::TranscriptEvent::agent("private chat"),
                )
                .unwrap(),
                source: json!({"turns":[]}),
                attachments: Vec::new(),
            };
            let id = runner
                .prepare_interactive_plan(
                    &target,
                    workflow_input(&target, "private interview"),
                    options,
                    import,
                )
                .unwrap();
            let store = ArtifactStore::open(&target, id).unwrap();
            let mut prepared = store.read_metadata().unwrap();
            let work = expected_plan_work(
                &prepared,
                prepared.graph.as_ref().unwrap(),
                &crate::task_options::restore_task_options(&prepared),
            );
            assert!(!work.planning && !work.classification);
            if legacy_pending {
                prepared.step_executions[0].difficulty = Some(PlanClassification::Pending);
                store.replace_metadata(&prepared).unwrap();
            } else {
                assert!(prepared.step_executions[0].difficulty.is_none());
            }
            let outcome = runner
                .start_prepared(&target, id, TaskControl::default())
                .await
                .unwrap();
            if automatic {
                assert_eq!(outcome.status, TaskStatus::Completed);
                assert_eq!(fake.calls(), ["implement", "review", "git"]);
            } else {
                assert_eq!(outcome.status, TaskStatus::WaitingForUser);
                assert!(fake.calls().is_empty());
                accept_plan_approval(&target, id, "plan").unwrap();
                let resumed = runner.resume(&target, id).await.unwrap();
                assert_eq!(resumed.status, TaskStatus::Completed);
                assert_eq!(fake.calls(), ["implement", "review", "git"]);
            }
            let metadata = store.read_metadata().unwrap();
            let plan_execution = metadata.latest_step_execution("plan").unwrap();
            assert!(plan_execution.difficulty.is_none());
            assert!(plan_execution.transcripts.is_empty());
            assert_eq!(
                store.read_markdown_artifact("plan").unwrap(),
                "Imported plan body"
            );
            assert!(store.read_harness_invocations("plan").unwrap().is_empty());
            assert!(metadata.step("plan").unwrap().warnings.is_empty());
            assert_eq!(
                metadata.step("plan").unwrap().usage,
                StepUsageMetrics::default()
            );
            assert_eq!(plan_execution.forecast.len(), 2);
            assert!(
                plan_execution
                    .forecast
                    .iter()
                    .all(|selection| selection.manual)
            );
            let requests = fake.requests();
            assert!(
                requests
                    .iter()
                    .all(|request| request.step_id != "plan_difficulty")
            );
            assert_eq!(
                requests
                    .iter()
                    .find(|request| request.step_id == "implement")
                    .unwrap()
                    .harness_role,
                Some(HarnessRole::ImplementMedium)
            );
            assert_eq!(
                requests
                    .iter()
                    .find(|request| request.step_id == "review")
                    .unwrap()
                    .harness_role,
                Some(HarnessRole::ReviewHigh)
            );
        }
    }
}

#[tokio::test]
async fn manual_plan_revisions_skip_classification() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )
    .unwrap();
    crate::harness_config::update_refactor_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                FakeAction::text("Plan v1".into()),
                FakeAction::text("Plan v2".into()),
            ],
        ),
        (
            "plan_difficulty".into(),
            vec![
                FakeAction::json(difficulty_response(
                    "low",
                    "One local edit is needed. Check the file directly.",
                )),
                FakeAction::json(difficulty_response(
                    "low",
                    "One local edit is needed. Check the file directly.",
                )),
            ],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let options = TaskOptions::with_step_harness_overrides([
        (
            "implement".into(),
            StepHarnessOverride {
                role_selection: Some(crate::task_options::RoleSelection::Manual),
                ..Default::default()
            },
        ),
        (
            "review".into(),
            StepHarnessOverride {
                role_selection: Some(crate::task_options::RoleSelection::Manual),
                ..Default::default()
            },
        ),
    ]);
    let outcome = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    reject_plan_approval(&target, outcome.task_id, "plan", "change it").unwrap();
    let revised = runner.resume(&target, outcome.task_id).await.unwrap();
    assert_eq!(revised.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step_executions.len(), 2);
    for execution in &metadata.step_executions {
        assert!(execution.difficulty.is_none());
        assert!(execution.transcripts.is_empty());
        assert_eq!(execution.forecast.len(), 2);
        assert!(execution.forecast.iter().all(|selection| selection.manual));
    }
    assert_eq!(store.read_markdown_artifact("plan").unwrap(), "Plan v2");
    assert!(metadata.step("plan").unwrap().warnings.is_empty());
    assert_eq!(store.read_harness_invocations("plan").unwrap().len(), 2);
}

#[tokio::test]
async fn fix_reproduces_tests_without_consuming_the_checkpoint_or_snapshot() -> Result<()> {
    for mutates in [false, true] {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target)?;
        let store = create_blocked_tests_checkpoint(&target);
        let mut task = store.read_metadata()?;
        let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
        fs::write(path.join("saved.txt"), "preserve me")?;
        task.step_mut("implement")?.worktree = Some(path);
        let command = if mutates {
            worktree_mutating_test_command(&target)
        } else {
            passing_test_command(&target)
        };
        task.runtime_options = Some(TaskOptions::with_run_test_commands([(
            "tests".to_owned(),
            vec![command.clone()],
        )]));
        store.replace_metadata(&task)?;
        let mut artifact = store.read_artifact("tests")?;
        artifact["commands"][0]["command"] = json!(command);
        store.write_artifact("tests", &artifact, &json!({"type": "object"}))?;
        blocked_worktree::reconcile(&store)?;
        let task = store.read_metadata()?;
        let snapshot = task.worktree_recovery.as_ref().unwrap();
        let result = fix::verify_saved_tests(
            &target,
            &store,
            &task,
            "tests",
            &TaskControl::default(),
            None,
            &|_| {},
        )
        .await;
        if mutates {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Verification changed")
            );
        } else {
            assert!(result?.contains("passed"));
        }
        assert_eq!(
            fs::read_to_string(snapshot.folder.join("saved.txt"))?,
            "preserve me"
        );
        assert_eq!(store.read_artifact("tests")?, artifact);
        assert_eq!(store.read_metadata()?.status, TaskStatus::Blocked);
    }
    Ok(())
}

#[tokio::test]
async fn fix_missing_manifest_preserves_blocked_task_until_manual_resume() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("resumed"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);
    let outcome = runner
        .prepare_start_with_options(
            "readonly",
            workflow_input(&target, "plan"),
            1,
            TaskOptions::default().with_labels(["saved".to_owned()]),
        )
        .unwrap();
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let mut m = store.read_metadata().unwrap();
    store.set_task_status(&mut m, TaskStatus::Blocked).unwrap();
    let m = store.read_metadata().unwrap();
    assert!(actionable_blocked_task_recovery(&store, &m).is_none());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(fix::restore_manifest(&store, &m, &cancelled).is_err());
    let mut ambiguous = m.clone();
    ambiguous.runtime_options = None;
    assert!(fix::restore_manifest(&store, &ambiguous, &CancellationToken::new()).is_err());
    fix::restore_manifest(&store, &m, &CancellationToken::new()).unwrap();
    let reopened = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let saved = reopened.read_metadata().unwrap();
    assert_eq!(
        serde_json::to_value(&saved).unwrap(),
        serde_json::to_value(&m).unwrap()
    );
    assert!(actionable_blocked_task_recovery(&reopened, &saved).is_some());
    let manifest = crate::launch_manifest::read_tui_launch_manifest(reopened.root()).unwrap();
    assert_eq!(manifest.workflow_options(), saved.runtime_options.as_ref());
    let result = runner.resume(&target, saved.id).await.unwrap();
    assert_eq!(result.task_id, saved.id);
    assert_eq!(result.status, TaskStatus::Completed);
    assert_eq!(reopened.read_metadata().unwrap().labels, saved.labels);
}

#[tokio::test]
async fn resume_keeps_profile_approval_across_provider_changes() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::text("## Plan\n- restored".to_owned())],
    )]));
    let runner = fake_runner(Box::new(AskThenPlanWorkflow), fake.clone());
    let configure = |harness, policy| {
        crate::harness_config::update_role_profile(&target, HarnessRole::WorkflowPlan, |p| {
            p.harness = harness;
            p.approval_policy = Some(policy);
        })
        .unwrap();
    };
    configure(HarnessKind::Codex, ApprovalPolicy::AskUser);
    let waiting = runner
        .start("ask_then_plan", workflow_input(&target, "test"), 1)
        .await
        .unwrap();
    configure(HarnessKind::Antigravity, ApprovalPolicy::ProviderAuto);
    answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "continue"}),
    )
    .unwrap();
    runner.resume(&target, waiting.task_id).await.unwrap();
    let request = fake.requests().pop().unwrap();
    assert_eq!(request.harness, HarnessKind::Antigravity);
    assert_eq!(
        request.options.approval_policy,
        Some(ApprovalPolicy::AskUser)
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_retry_archives_previous_attempt_before_rerun() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::json(plan_value("first result")),
            FakeAction::json(plan_value("second result")),
        ],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());

    let completed = runner
        .start_controlled_with_options(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_step_harness_overrides([(
                "plan".to_owned(),
                StepHarnessOverride {
                    codex_service_tier: Some(crate::harness_adapters::CodexServiceTier::UltraFast),
                    ..Default::default()
                },
            )]),
        )
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);

    let retried = runner
        .retry_step(&target, completed.task_id, "plan")
        .await
        .unwrap();

    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_eq!(
        store.read_artifact("plan").unwrap()["summary"],
        "second result"
    );
    let audit = store.read_harness_invocations("plan").unwrap();
    assert_eq!(audit.len(), 2);
    for invocation in audit {
        assert_eq!(
            invocation.requested_service_tier.as_deref(),
            Some("ultrafast")
        );
    }
    assert_archived_attempt_contains(&store, "plan", 1, "output.json", "first result");
    assert_archived_attempt_contains(&store, "plan", 1, "prompt.md", "test");
    assert_archived_attempt_label(&store, "plan", 1, "output.json");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn frozen_implementation_repair_resumes_with_answer_and_process_error_once() {
    let (_temp, target) = temp_git_repo();
    let harness = HarnessKind::FakeCodex;
    let mut step = mutating_step::<ImplementationResult>("implement", harness, Vec::new())
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowImplement);
    step.retries.structured_repair_retries = 1;
    step.retries.process_retries = 1;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            FakeAction::invalid_json("malformed".into()),
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Which file?".into(),
                options: vec![],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::fail("subprocess interrupted".into()),
            FakeAction::json_with_effects(
                json!({"changed_files": [], "summary": "updated readme", "validation_summary": "checked"}),
                [FakeEffect::write_file("README.md".into(), "updated".into())],
            ),
        ],
    )]));
    let reader = ScriptedRateLimitReader::with_checks([
        unknown_rate_limit(harness),
        unknown_rate_limit(harness),
        reached_rate_limit(harness),
        unknown_rate_limit(harness),
        unknown_rate_limit(harness),
        unknown_rate_limit(harness),
        unknown_rate_limit(harness),
        reached_rate_limit(harness),
    ]);
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone())
        .with_rate_limit_reader(Arc::new(reader));
    let prepared = runner
        .prepare_start_with_options(
            "single",
            workflow_input(&target, "test"),
            1,
            TaskOptions::default(),
        )
        .unwrap();
    let id = prepared.task_id;
    let store = ArtifactStore::open(&target, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let snapshot = metadata.prompt_snapshot.as_mut().unwrap();
    snapshot
        .templates
        .get_mut("callsite.task.implementation_retry")
        .unwrap()
        .template =
        "Binding prompt: {{prompt}}\n{{failure_summary}}\nFrozen retry output contract".into();
    store.replace_metadata(&metadata).unwrap();

    let stopped = runner
        .start_prepared(&target, id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(fake.calls().len(), 1);
    let waiting = runner.resume(&target, id).await.unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    answer_user_step(
        &target,
        id,
        "implement",
        json!({"answer": "Update the readme"}),
    )
    .unwrap();
    let stopped = runner.resume(&target, id).await.unwrap();
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let completed = runner.resume(&target, id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    let requests = fake.requests();
    assert_eq!(requests.len(), 4);
    for (index, request) in requests.iter().enumerate().skip(1) {
        assert_eq!(
            request
                .prompt
                .matches("Frozen retry output contract")
                .count(),
            1
        );
        assert_eq!(
            request
                .prompt
                .matches("previous response failed validation")
                .count(),
            1
        );
        assert_eq!(
            request.prompt.matches("Update the readme").count(),
            usize::from(index >= 2)
        );
        assert_eq!(
            request.prompt.matches("subprocess interrupted").count(),
            usize::from(index == 3)
        );
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_retry_does_not_refresh_structured_repair_budget() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::invalid_json("first invalid output".into()),
            FakeAction::invalid_json("second invalid output".into()),
            FakeAction::invalid_json("manual retry invalid output".into()),
        ],
    )]));
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());
    let options = TaskOptions::default()
        .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Manual)]);

    let waiting = runner
        .start_controlled_with_options(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("plan")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );

    reject_plan_approval(&target, waiting.task_id, "plan", "try again").unwrap();
    let waiting = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan", "plan"]);
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("plan")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[tokio::test]
async fn manual_generic_step_failure_waits_immediately() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Manual);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::fail("manual harness failure".into())],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let waiting = runner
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

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("plan")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "plan"
    ));
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::WaitingForUser);
    assert_eq!(
        metadata.latest_step_execution("plan").unwrap().outcome,
        Some(StepStatus::Failed)
    );
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("manual harness failure"))
    );
    assert!(store.failure_retries_for_step("plan").unwrap().is_empty());
}

#[tokio::test]
async fn manual_user_abort_stops_without_failure_checkpoint() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Manual);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::fail("aborted by user".into())],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let stopped = runner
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

    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(fake.calls(), ["plan"]);
    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    assert!(!store.question_path("plan").exists());
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("aborted by user"))
    );
    assert!(store.failure_retries_for_step("plan").unwrap().is_empty());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn user_retry_after_failure_checkpoint_does_not_reset_auto_budget() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail("first harness failure".into()),
            FakeAction::fail("second harness failure".into()),
            FakeAction::fail("third harness failure".into()),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let waiting = runner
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    reject_plan_approval(&target, waiting.task_id, "plan", "try once more").unwrap();
    let waiting_again = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(waiting_again.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan", "plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let retries = store.failure_retries_for_step("plan").unwrap();
    assert_eq!(retries.len(), 2);
    assert!(retries[0].automatic);
    assert!(!retries[1].automatic);
    assert_eq!(retries[1].feedback, "try once more");
}

#[tokio::test]
async fn continuing_failure_checkpoint_skips_only_failed_step() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                FakeAction::fail("first harness failure".into()),
                FakeAction::fail("second harness failure".into()),
            ],
        ),
        (
            "implement".into(),
            vec![FakeAction::json(json!({
                "changed_files": [],
                "summary": "implementation complete",
                "validation_summary": "not run"
            }))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake,
    );
    let waiting = runner
        .start(
            "review_approval",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    accept_plan_approval(&target, waiting.task_id, "plan").unwrap();
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Skipped);
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
    );
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Pending);
}

#[tokio::test]
async fn ask_user_step_waits_for_answer_and_resume_uses_graph_snapshot() {
    let (_temp, target) = temp_git_repo();
    let use_original_graph = Arc::new(AtomicBool::new(true));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "after".into(),
        vec![FakeAction::json(plan_value("## Plan\n- done"))],
    )]));
    let workflow = AskThenAgentWorkflow {
        use_original_graph: use_original_graph.clone(),
    };
    let runner = fake_runner(Box::new(workflow), fake.clone());

    let waiting = runner
        .start(
            "ask_then_harness",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.question_path("confirm").exists());

    use_original_graph.store(false, Ordering::SeqCst);
    let answered = answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "approved"}),
    )
    .unwrap();
    assert_eq!(answered.status, TaskStatus::Stopped);

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["after"]);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn harness_user_question_waits_and_resume_replays_answer() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Which staged action should be used?".to_owned(),
                options: vec![UserQuestionOption {
                    label: "Delete/discard".to_owned(),
                    description: "Use a real discard action.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::text("## Plan\n- use delete/discard".into()),
        ],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_automation(StepAutomationMode::Manual),
        }),
        fake.clone(),
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));

    let waiting = runner
        .start_controlled_with_options(
            "single",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::default().diagram(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let queued_question: Value = read_json(store.question_path("plan")).unwrap();
    assert_eq!(queued_question["question_kind"], "clarification");

    fs::write(
        target.join(".forgra/tui.json"),
        json!({"workflow_overrides":{"single":{"plan":{
            "harness":"opencode","model":"provider/new-model"
        }}}})
        .to_string(),
    )
    .unwrap();
    answer_user_step(
        &target,
        waiting.task_id,
        "plan",
        json!({"answer": "Delete/discard"}),
    )
    .unwrap();
    let attempt_transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1)).unwrap();
    assert!(
        transcript_contains_harness_answer_quote(
            &attempt_transcript,
            "> **Model** Which staged action should be used?\n>\n> **You** Delete/discard\n"
        ),
        "{attempt_transcript}"
    );
    assert_archived_attempt_contains(&store, "plan", 1, "prompt.md", "test");
    assert_archived_attempt_contains(
        &store,
        "plan",
        1,
        "stdout.log",
        "Which staged action should be used?",
    );
    assert_archived_attempt_label(&store, "plan", 1, "stdout.log");
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::WaitingForUser);
    accept_plan_approval(&target, waiting.task_id, "plan").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);

    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].harness, requests[1].harness);
    assert_eq!(requests[0].options.model, requests[1].options.model);
    assert!(
        requests[1]
            .prompt
            .contains("User answers to harness questions")
    );
    assert!(
        requests[1]
            .prompt
            .contains("Which staged action should be used?")
    );
    assert!(requests[1].prompt.contains("Delete/discard"));
}

#[tokio::test]
async fn queued_question_without_metadata_pointer_is_not_recovered_after_persist_fault() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Choose a recovery path.".to_owned(),
                options: vec![UserQuestionOption {
                    label: "Continue".to_owned(),
                    description: "Resume the step.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::text("## Plan\n- recovered".into()),
        ],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_automation(StepAutomationMode::Automatic),
        }),
        fake,
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));

    let target_for_fault = target.clone();
    let error = {
        let _fault = set_before_persist_fault_hook(move |path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("task.json")
                && any_question_file_exists(&target_for_fault, "plan")
            {
                anyhow::bail!("injected waiting metadata persist failure");
            }
            Ok(())
        });
        runner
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
            .unwrap_err()
    };
    let error = format!("{error:#}");
    assert!(
        error.contains("injected waiting metadata persist failure"),
        "{error}"
    );

    let task_id = task_id_for_single_persisted_task(&target);
    let store = ArtifactStore::open(&target, task_id).unwrap();
    assert!(!store.question_path("plan").exists());
    assert!(any_question_file_exists(&target, "plan"));
    let metadata = store.read_metadata().unwrap();
    assert_ne!(metadata.status, TaskStatus::WaitingForUser);
    assert!(answer_user_step(&target, task_id, "plan", json!({"answer": "Continue"})).is_err());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn stopped_task_with_pending_question_preserves_error() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Choose an answer.".to_owned(),
                options: vec![UserQuestionOption {
                    label: "Proceed".to_owned(),
                    description: "Continue.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::text("## Plan\n- proceeded".into()),
        ],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_automation(StepAutomationMode::Automatic),
        }),
        fake,
    );

    let waiting = runner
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
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Stopped;
    metadata
        .update_step("plan", |step| {
            step.error = Some("preserve checkpoint details".to_owned());
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        reconcile_queued_user_question(&store, &mut metadata).unwrap(),
        Some("plan".to_owned())
    );
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("plan").unwrap().error.as_deref(),
        Some("preserve checkpoint details")
    );

    let answered = answer_user_step(
        &target,
        waiting.task_id,
        "plan",
        json!({"answer": "Proceed"}),
    )
    .unwrap();
    assert_eq!(answered.status, TaskStatus::Stopped);
    assert!(!store.question_path("plan").exists());
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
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

#[tokio::test]
async fn answer_user_step_rejects_non_waiting_or_wrong_step_after_reconciliation() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::ask_user(HarnessUserQuestion {
            explain: None,
            question: "Choose an answer.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Proceed".to_owned(),
                description: "Continue.".to_owned(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        })],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        fake,
    );

    let waiting = runner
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
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    store.remove_question("plan").unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::WaitingForUser;
    metadata
        .update_step("plan", |step| {
            step.status = StepStatus::Pending;
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let error = answer_user_step(
        &target,
        waiting.task_id,
        "plan",
        json!({"answer": "Proceed"}),
    )
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("step 'plan' is not waiting for user input"),
        "{error}"
    );

    let error = answer_user_step(
        &target,
        waiting.task_id,
        "missing",
        json!({"answer": "Proceed"}),
    )
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("workflow graph does not contain step 'missing'"),
        "{error}"
    );
}

#[tokio::test]
async fn queued_form_exchange_records_rejections_without_consuming_the_question() {
    let (_temp, target) = temp_git_repo();
    let schema = json!({"type":"object","properties":{
        "mode":{"description":"Mode?","enum":["a","b"],"enumNames":["Alpha","Beta"]}
    },"required":["mode"]});
    let dialog = crate::acp::AcpDialog::new(
        &json!({"id":7,"method":"elicitation/create","params":{
            "sessionId":"s","message":"Configure","requestedSchema":schema
        }}),
        &Default::default(),
        false,
        &target,
    )
    .unwrap()
    .unwrap();
    let mut question = dialog.question.clone();
    question.explain = Some(dialog.queued_form_identity().unwrap());
    let token = crate::acp::tag_question_request(&mut question.question);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::ask_user(question.clone())],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        fake,
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let waiting = runner
        .start("single", workflow_input(&target, "test"), 1)
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    crate::artifacts::write_json(
        crate::harness_adapters::AcpRecovery::path(&store, "plan"),
        &json!({
            "step":"plan","session":"s","workspace":target,"question":question.question,
            "form":schema,"consumed":false
        }),
    )
    .unwrap();
    let submit = |value| answer_user_step(&target, waiting.task_id, "plan", value);
    let notes = |id: &str| {
        crate::acp::encode_dialog_selection(json!({"index":1,"notes":"bad json","acpRequest":id}))
    };
    assert!(submit(notes("stale")).is_err());
    assert!(submit(notes(&token)).is_err());
    assert!(submit(json!({"mode":"unsupported"})).is_err());
    assert!(store.step_user_answers("plan").unwrap().is_empty());
    submit(json!({"mode":"b"})).unwrap();
    assert_eq!(store.step_user_answers("plan").unwrap().len(), 1);
    let log = fs::read_to_string(store.attempt_transcript_artifact_path("plan", 1)).unwrap();
    let text = decoded_transcript_text(&log);
    let parts = text.split("*Validation failed*").collect::<Vec<_>>();
    assert_eq!(parts.len(), 3, "{text}");
    assert!(parts[0].contains("bad json"));
    assert!(parts[1].contains("**You** unsupported"));
    assert!(parts[2].contains("**You** Beta"));
}

#[tokio::test]
async fn live_harness_question_answer_is_transcribed_and_forwarded_as_semantic_event() {
    check_live_question_result(false).await;
}

#[tokio::test]
async fn live_harness_question_closes_when_provider_fails_first() {
    check_live_question_result(true).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_plan_preflight_reruns_before_resumed_plan_question() {
    let (_temp, target) = temp_git_repo();
    let expected_resume_head = Arc::new(Mutex::new(None::<String>));
    let expected_resume_head_for_plan = expected_resume_head.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "initial\n"
                );
                Ok(scripted_user_question_response("Which target state?"))
            }),
            scripted_action(move |request| {
                let expected_head = expected_resume_head_for_plan
                    .lock()
                    .expect("expected resume head lock")
                    .clone()
                    .expect("expected resume head set before resumed plan runs");
                assert_eq!(GitRepo::require(&request.cwd)?.head_sha()?, expected_head);
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "after question\n"
                );
                Ok(scripted_markdown_response("## Plan\n- after question"))
            }),
        ],
    )]));
    let runner = scripted_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        adapter.clone(),
    );

    let waiting = runner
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(adapter.calls(), ["plan"]);

    advance_target(
        &target,
        "README.md",
        "after question\n",
        "advance after question",
    )
    .unwrap();
    let target_head = GitRepo::require(&target).unwrap().head_sha().unwrap();
    *expected_resume_head
        .lock()
        .expect("expected resume head lock") = Some(target_head.clone());

    answer_user_step(
        &target,
        waiting.task_id,
        "plan",
        json!({"answer": "Use latest"}),
    )
    .unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let transcript =
        decoded_transcript_text(&fs::read_to_string(store.step_transcript_path("plan")).unwrap());
    let preflight_message = "workflow plan preflight: resetting worktree to target HEAD";
    assert_eq!(
        transcript.matches(preflight_message).count(),
        2,
        "{transcript:?}"
    );
    assert!(transcript.contains(&format!("{preflight_message} {target_head}")));
}

#[tokio::test]
async fn lifecycle_refresh_resets_readonly_dirty_before_non_checkpoint_step() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "utility".into(),
        vec![scripted_action(|request| {
            assert_eq!(
                fs::read_to_string(request.cwd.join("README.md"))?,
                "initial\n"
            );
            assert!(!request.cwd.join("scratch.txt").exists());
            Ok(scripted_markdown_response("# Utility\n- answer"))
        })],
    )]));
    let utility_step = Step::harness_markdown(
        "utility",
        HarnessKind::FakeCodex,
        "workflow.ask.ask",
        vec!["confirm".into()],
        StepMode::ReadOnly,
        TEST_STEP_TIMEOUT,
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan)
    .without_checkpoint();
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: vec![
                Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new()).unwrap(),
                utility_step,
            ],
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let retained_worktree = recorded_step_worktree(&target, waiting.task_id, "confirm");
    fs::write(retained_worktree.join("README.md"), "dirty utility\n").unwrap();
    fs::write(retained_worktree.join("scratch.txt"), "dirty untracked\n").unwrap();

    answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "continue"}),
    )
    .unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["utility"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let transcript = fs::read_to_string(store.transcript_path()).unwrap_or_default();
    assert!(!transcript.contains("workflow plan preflight"));
    let stdout = fs::read_to_string(store.stdout_path("utility")).unwrap();
    assert!(stdout.contains("workflow lifecycle refresh"));
    assert!(!store.final_patch_path().exists());
}

#[tokio::test]
async fn conflict_scope_rejects_pre_checkpoint_block_without_changes() {
    let (_tmp, target, runner, store, fake) = scope_refresh_fixture("tests", false).await;
    simulate_legacy_scope_block(&target, &store);
    let before = fs::read(store.metadata_path()).unwrap();
    let id = store.task_id();
    assert!(runner.resume(&target, id).await.is_err());
    assert!(prepare_conflict_review_only(&target, id).is_err());
    assert_eq!(fs::read(store.metadata_path()).unwrap(), before);
    assert_eq!(fake.calls().len(), 3);
}

#[tokio::test]
async fn conflict_scope_approval_expires_on_head_change_or_worktree_edit() {
    for moved in [true, false] {
        let (_tmp, target, runner, store, fake) = scope_refresh_fixture("tests", true).await;
        let id = store.task_id();
        accept_plan_approval(&target, id, "tests").unwrap();
        if moved {
            advance_target(&target, "new_file", "another\n", "move").unwrap();
        } else {
            let metadata = store.read_metadata().unwrap();
            let cwd = metadata.step("tests").unwrap().worktree.as_ref().unwrap();
            fs::write(cwd.join("unrelated.rs"), "changed").unwrap();
        }
        let out = runner.resume(&target, id).await.unwrap();
        assert_eq!(
            out.status,
            if moved {
                TaskStatus::WaitingForUser
            } else {
                TaskStatus::Blocked
            }
        );
        assert_eq!(fake.calls().len(), if moved { 4 } else { 3 });
        assert!(
            !fs::read_to_string(store.final_patch_path())
                .unwrap()
                .contains("updated")
        );
    }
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn harness_user_question_resume_preserves_step_automation_override() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Which staged action should be used?".to_owned(),
                options: vec![UserQuestionOption {
                    label: "Delete/discard".to_owned(),
                    description: "Use a real discard action.".to_owned(),
                    recommended: true,
                }],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::text("## Plan\n- use delete/discard".into()),
        ],
    )]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_automation(StepAutomationMode::Manual),
        }),
        fake,
    );

    let waiting = runner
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    answer_user_step(
        &target,
        waiting.task_id,
        "plan",
        json!({"answer": "Delete/discard"}),
    )
    .unwrap();
    let completed = runner
        .resume_controlled_with_options(
            &target,
            waiting.task_id,
            TaskControl::default(),
            TaskOptions::default().with_step_automation_overrides([(
                "plan".to_owned(),
                StepAutomationMode::Automatic,
            )]),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(!store.question_path("plan").exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_implementation_checkpoint_waits_for_default_and_manual_tasks() {
    for (automation, label) in [
        (TaskAutomationMode::Default, "default"),
        (TaskAutomationMode::Manual, "manual"),
    ] {
        let (_temp, target) = temp_git_repo();
        let implement =
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
                .unwrap()
                .with_automation(StepAutomationMode::Manual);
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "cargo test passed"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    format!("implemented in {label} mode\n"),
                )],
            )],
        )]));
        let runner = fake_runner(Box::new(SingleStepWorkflow { step: implement }), fake);

        let waiting = runner
            .start_controlled_with_options(
                "single",
                WorkflowInput {
                    user_prompt: format!("{label} implementation checkpoint"),
                    target: target.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
                TaskControl::default(),
                TaskOptions::default().with_automation(automation),
            )
            .await
            .unwrap();

        assert_eq!(waiting.status, TaskStatus::WaitingForUser, "{label}");
        let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
        assert!(store.question_path("implement").exists(), "{label}");
        let metadata = store.read_metadata().unwrap();
        let implement = metadata.step("implement").unwrap();
        assert_eq!(implement.status, StepStatus::WaitingForUser, "{label}");
        assert_eq!(
            implement.artifact.as_deref(),
            Some("01-implement/output.json"),
            "{label}"
        );
        assert_eq!(
            implement.patch.as_deref(),
            Some("01-implement/patch.patch"),
            "{label}"
        );
        let queued_question: Value = read_json(store.question_path("implement")).unwrap();
        assert_eq!(
            queued_question["presentation"],
            json!({"kind": "checkpoint", "step": "implement"}),
            "{label}"
        );
        assert_eq!(
            queued_question["output_schema"]["title"], "ImplementationResult",
            "{label}"
        );
        let artifact = store.read_artifact("implement").unwrap();
        assert_eq!(artifact["changed_files"], json!(["README.md"]), "{label}");
        assert_eq!(
            artifact["patch_artifact"],
            json!("01-implement/patch.patch"),
            "{label}"
        );

        accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
        let completed = runner.resume(&target, waiting.task_id).await.unwrap();
        assert_eq!(completed.status, TaskStatus::Completed, "{label}");
        assert!(!store.question_path("implement").exists(), "{label}");
    }
}

#[tokio::test]
async fn automatic_run_skips_manual_implementation_checkpoint_question() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_automation(StepAutomationMode::Manual);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "implement".into(),
        vec![FakeAction::json_with_effects(
            json!({
                "changed_files": [],
                "summary": "implementation complete",
                "validation_summary": "cargo test passed"
            }),
            [FakeEffect::write_file(
                "README.md".into(),
                "implemented automatically\n".into(),
            )],
        )],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step: implement }), fake);

    let completed = runner
        .start_controlled_with_options(
            "single",
            WorkflowInput {
                user_prompt: "automatic implementation checkpoint".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert!(!store.question_path("implement").exists());
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Completed
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_harness_checkpoint_can_continue_retry_with_optional_feedback_and_block() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "commit_message".into(),
        vec![
            FakeAction::json(commit_message_value("first")),
            FakeAction::json(commit_message_value("second")),
            FakeAction::json(commit_message_value("third")),
        ],
    )]));
    let runner = fake_runner(Box::new(AgentCheckpointWorkflow), fake.clone());

    let waiting = runner
        .start(
            "harness_checkpoint",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.question_path("commit_message").exists());

    reject_plan_approval(
        &target,
        waiting.task_id,
        "commit_message",
        "make it more specific",
    )
    .unwrap();
    let retried = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(retried.status, TaskStatus::WaitingForUser);
    let prompt = fs::read_to_string(store.prompt_path("commit_message")).unwrap();
    assert!(prompt.contains("Retry request"));
    assert!(prompt.contains("replacement JSON artifact"));
    assert!(prompt.contains("make it more specific"));
    assert_eq!(fake.calls(), ["commit_message", "commit_message"]);

    accept_plan_approval(&target, waiting.task_id, "commit_message").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);

    let waiting_again = runner
        .retry_step(&target, waiting.task_id, "commit_message")
        .await
        .unwrap();
    assert_eq!(waiting_again.status, TaskStatus::WaitingForUser);
    let blocked = dismiss_plan_approval(&target, waiting.task_id, "commit_message").unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_tool_checkpoint_records_retry_feedback_and_continues() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(ToolCheckpointWorkflow), fake);

    let waiting = runner
        .start(
            "tool_checkpoint",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.question_path("gate").exists());

    reject_plan_approval(&target, waiting.task_id, "gate", "").unwrap();
    assert!(!store.step_retry_feedback_path(1).exists());
    let waiting_again = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(waiting_again.status, TaskStatus::WaitingForUser);

    reject_plan_approval(&target, waiting.task_id, "gate", "rerun the gate").unwrap();
    assert!(store.step_retry_feedback_path(1).exists());
    let waiting_again = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(waiting_again.status, TaskStatus::WaitingForUser);

    accept_plan_approval(&target, waiting.task_id, "gate").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
}

#[tokio::test]
async fn manual_artifact_backed_gate_failure_waits_immediately() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(json!({
            "passed": false,
            "summary": "blocked by gate input"
        }))],
    )]));
    let runner = fake_runner(
        Box::new(FailedGateWorkflow {
            automation: StepAutomationMode::Manual,
        }),
        fake,
    );

    let waiting = runner
        .start(
            "failed_gate_manual",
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

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.failure_retries_for_step("gate").unwrap().is_empty());
    let question: QueuedUserQuestion = read_json(store.question_path("gate")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { step } if step == "gate"
    ));

    accept_plan_approval(&target, waiting.task_id, "gate").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(store.read_artifact("gate").unwrap()["passed"], false);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn plan_approval_reject_resets_plan_and_records_revision_history() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::text("## Plan v1\n- one".into()),
            FakeAction::text("## Plan v2\n- revised".into()),
        ],
    )]));
    let runner = fake_runner(Box::new(InlinePlanApprovalWorkflow), fake.clone());

    let waiting = runner
        .start(
            "inline_plan_approval",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let first_start = OffsetDateTime::UNIX_EPOCH;
    let first_end = first_start + time::Duration::seconds(12);
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .update_step("plan", |step| {
            step.started_at = Some(first_start);
            step.completed_at = Some(first_end);
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    assert!(store.question_path("plan").exists());
    assert!(
        store
            .artifact_path_with_format("plan", StepArtifactFormat::Markdown)
            .exists()
    );

    let rejected =
        reject_plan_approval(&target, waiting.task_id, "plan", "include test coverage").unwrap();
    assert_eq!(rejected.status, TaskStatus::Stopped);
    assert!(store.plan_revision_path(1).exists());
    let metadata = store.read_metadata().unwrap();
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Pending);
    assert_eq!(plan.accumulated_elapsed_ms, 12_000);
    assert!(plan.artifact.is_none());
    assert!(plan.started_at.is_none());
    assert!(plan.completed_at.is_none());
    assert!(!store.question_path("plan").exists());
    assert!(
        store
            .artifact_path_with_format("plan", StepArtifactFormat::Markdown)
            .exists()
    );

    let revised = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(revised.status, TaskStatus::WaitingForUser);
    let plan = store.read_markdown_artifact("plan").unwrap();
    assert_eq!(plan, "## Plan v2\n- revised");
    let prompt = fs::read_to_string(store.prompt_path("plan")).unwrap();
    assert!(prompt.contains("include test coverage"));
    assert!(prompt.contains("## Plan v1"));
    assert_eq!(fake.calls(), ["plan", "plan"]);
}

#[tokio::test]
async fn inline_plan_manual_approval_is_owned_by_plan_step() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("## Plan\n- inline".into())],
        ),
        (
            "after".into(),
            vec![FakeAction::json(plan_value("## Done\n- after"))],
        ),
    ]));
    let runner = fake_runner(Box::new(InlinePlanApprovalWorkflow), fake.clone());

    let waiting = runner
        .start(
            "inline_plan_approval",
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.step("plan").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert!(store.question_path("plan").exists());
    assert_eq!(
        store.read_markdown_artifact("plan").unwrap(),
        "## Plan\n- inline"
    );

    accept_plan_approval(&target, waiting.task_id, "plan").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "after"]);
}

#[tokio::test]
async fn inline_plan_automatic_approval_continues_without_question() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("## Plan\n- inline".into())],
        ),
        (
            "after".into(),
            vec![FakeAction::json(plan_value("## Done\n- after"))],
        ),
    ]));
    let runner = fake_runner(Box::new(InlinePlanApprovalWorkflow), fake.clone());

    let completed = runner
        .start_controlled_with_options(
            "inline_plan_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert!(!store.question_path("plan").exists());
    assert_eq!(fake.calls(), ["plan", "after"]);
}

#[test]
fn failed_tests_checkpoint_warns_when_delivery_queue_runs_same_command() {
    let (_temp, target) = temp_git_repo();
    let config_path = crate::harness_config::config_path(&target);
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        &config_path,
        r#"{"queue":{"tests":[["cargo","fmt","--check"],["verify","--api-key","fixture-a"]]}}"#,
    )
    .unwrap();
    let mut metadata = TaskMetadata::new(
        "test_queue_warn",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    let graph = WorkflowGraph::new(vec![
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap(),
        Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests {
                commands: vec![vec!["cargo".into(), "fmt".into(), "--check".into()]],
            },
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap(),
        Step::git_tool(
            "git",
            "tests",
            vec![vec!["cargo".into(), "fmt".into(), "--check".into()]],
            "workflow.plan_implement_review.git",
            vec!["implement".into(), "tests".into()],
            Duration::from_secs(30),
        )
        .unwrap(),
    ])
    .unwrap();
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact(
            "tests",
            &json!({
                "passed": false,
                "summary": "1 of 1 workflow test command(s) failed",
                "commands": [{
                    "command": ["cargo", "fmt", "--check"],
                    "status_code": 1,
                    "success": false,
                    "stdout": "diff",
                    "stderr": ""
                }]
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    let warning = failed_tests_delivery_queue_warning(&store, &metadata, &graph, "tests").unwrap();
    assert!(warning.contains("`cargo fmt --check`"), "{warning}");
    assert!(
        warning.contains("If a test command fails again"),
        "{warning}"
    );
    let prompt = failed_tests_checkpoint_prompt(
        &store,
        &metadata,
        &graph,
        "tests",
        "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task.",
        Some(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE),
    );
    assert_eq!(
        prompt.split("\n\n").collect::<Vec<_>>(),
        [
            "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task.",
            AUTOMATIC_TEST_REWORK_PAUSED_NOTICE,
            warning.as_str()
        ]
    );
    assert_eq!(
        crate::task_tests::tests_checkpoint_notice(&prompt),
        Some(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
    );
    assert_eq!(
        crate::task_tests::tests_checkpoint_notice("Workflow tests failed."),
        None
    );

    let secret_command = ["verify", "--api-key", "fixture-a"]
        .map(str::to_owned)
        .to_vec();
    metadata.runtime_options = Some(TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![secret_command.clone()],
    )]));
    let mut tests = store.read_artifact("tests").unwrap();
    tests["commands"][0]["command"] =
        json!(crate::log_redaction::redact_command_args(&secret_command));
    store
        .write_artifact("tests", &tests, &json!({"type":"object"}))
        .unwrap();
    let warning = failed_tests_delivery_queue_warning(&store, &metadata, &graph, "tests").unwrap();
    assert!(
        warning.contains("[REDACTED]") && !warning.contains("fixture-a"),
        "{warning}"
    );
    metadata.runtime_options = Some(TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![
            ["verify", "--api-key", "fixture-b"]
                .map(str::to_owned)
                .to_vec(),
        ],
    )]));
    assert!(failed_tests_delivery_queue_warning(&store, &metadata, &graph, "tests").is_none());
    metadata.runtime_options = None;

    // Non-overlapping failed command produces no delivery queue warning.
    store
        .write_artifact(
            "tests",
            &json!({
                "passed": false,
                "summary": "1 of 1 workflow test command(s) failed",
                "commands": [{
                    "command": ["cargo", "doc"],
                    "status_code": 1,
                    "success": false,
                    "stdout": "",
                    "stderr": "err"
                }]
            }),
            &json!({"type": "object"}),
        )
        .unwrap();
    assert!(failed_tests_delivery_queue_warning(&store, &metadata, &graph, "tests").is_none());
}

#[tokio::test]
async fn cancelling_workflow_during_live_acp_permission_drains_final_usage() {
    assert_cancelled_live_question_error(USER_ABORT_ERROR).await;
}

#[tokio::test]
async fn cancelling_live_acp_question_preserves_checkpoint_failure() {
    assert_cancelled_live_question_error("failed to persist final ACP checkpoint").await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_tests_failure_checkpoint_waits_for_user_action() {
    resume_tests_failure_checkpoint_waits_for_user_action(false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_queued_tests_failure_checkpoint_waits_for_user_action() {
    resume_tests_failure_checkpoint_waits_for_user_action(true).await;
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

#[tokio::test]
async fn conflict_scope_preflight_approval() {
    exercise_preflight(false, false, true).await
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_stale_head_retry_usage_persists_for_manual_retry() {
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
            vec![
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "implementation\n")?;
                        advance_target(
                            &target,
                            "README.md",
                            "target advanced\n",
                            "advance readme",
                        )?;
                        anyhow::bail!("process failed before JSON response")
                    }
                }),
                scripted_action(|_| anyhow::bail!("interrupted after stale preflight retry")),
                scripted_action(|_| {
                    anyhow::bail!("process failed after second stale preflight retry")
                }),
            ],
        ),
        (
            "implement_preflight_conflict_resolution".into(),
            vec![
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved preflight\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during preflight resolution\n",
                            "advance during preflight resolution",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved and target advanced"
                            }))
                    }
                }),
                scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "resolved after stale\n")?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved after stale head retry"
                    }))
                }),
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved after manual\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during manual retry resolution\n",
                            "advance during manual retry resolution",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved after manual retry"
                            }))
                    }
                }),
                scripted_action(|request| {
                    fs::write(
                        request.cwd.join("README.md"),
                        "resolved after second stale\n",
                    )?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved after second stale head retry"
                    }))
                }),
            ],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(WorkflowImplementPreflightWorkflow {
            process_retries: 1,
            structured_repair_retries: 1,
        }),
        adapter.clone(),
    );
    let options = TaskOptions::default()
        .with_step_automation_overrides([("implement".to_owned(), StepAutomationMode::Manual)]);

    let waiting = runner
        .start_controlled_with_options(
            "implement_preflight",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "implement_preflight_conflict_resolution",
            "implement_preflight_conflict_resolution",
            "implement"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("implement")
            .unwrap()
            .retry_state
            .implement_preflight_stale_head_retries_used,
        1
    );

    reject_plan_approval(&target, waiting.task_id, "implement", "try again").unwrap();
    advance_target(
        &target,
        "README.md",
        "target before manual retry\n",
        "advance before manual retry",
    )
    .unwrap();
    let waiting = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "implement_preflight_conflict_resolution",
            "implement_preflight_conflict_resolution",
            "implement",
            "implement_preflight_conflict_resolution",
            "implement_preflight_conflict_resolution",
            "implement"
        ]
    );
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(
        implement
            .retry_state
            .implement_preflight_stale_head_retries_used,
        2
    );
    assert!(implement.error.as_deref().is_some_and(|error| {
        error.contains("process failed after second stale preflight retry")
    }));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn conflict_scope_interrupted_git_publication_preserves_replay_and_question_history() {
    let f = start_git_resolution(false, true).await;
    let id = f.waiting.task_id;
    let store = ArtifactStore::open(&f.target, id).unwrap();
    let original = latest_step_execution_file(&store, "git", "original.patch");
    let marker = original.with_file_name(PENDING_CONFLICT);
    let patch = fs::read_to_string(&original).unwrap();
    let first_question = store.question_path("git");
    assert!(marker.is_file());
    // Crash after the numbered question was flushed, before task.json
    // published the pointer and proposal. No question is actionable yet.
    store
        .mutate_current_metadata(|metadata| {
            let step = metadata.step_mut("git")?;
            step.retry_state.conflict_review = None;
            step.pending_question = None;
            step.status = StepStatus::Running;
            metadata.set_status(TaskStatus::Stopped);
            Ok(true)
        })
        .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "git_conflict_resolution".into(),
        vec![FakeAction::json(json!({
            "resolved":true,"remaining_paths":[],"blocker":null,"summary":"still resolved"
        }))],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    let waiting = runner.resume(&f.target, id).await.unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["git_conflict_resolution"]);
    assert!(first_question.exists());
    assert_ne!(first_question, store.question_path("git"));
    assert_eq!(fs::read_to_string(&original).unwrap(), patch);
    assert!(!patch.contains("also needed"));
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        pending_conflict_checkpoint(store.root(), &metadata),
        Some("git")
    );
    assert!(
        conflict_review_text(store.root(), &metadata, "git")
            .unwrap()
            .contains("+also needed")
    );
    reject_plan_approval(&f.target, id, "git", "").unwrap();
    assert!(!marker.exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn conflict_scope_git_retry_rejects_missing_checkpoint() {
    let f = start_git_resolution(false, true).await;
    let id = f.waiting.task_id;
    let store = ArtifactStore::open(&f.target, id).unwrap();
    dismiss_plan_approval(&f.target, id, "git").unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let step = metadata.step_mut("git").unwrap();
    step.retry_state.conflict_review = None;
    step.error =
        Some("conflict resolver edited paths outside original patch scope: extra.txt".into());
    store.replace_metadata(&metadata).unwrap();
    let before = fs::read(store.metadata_path()).unwrap();
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::with_actions([])));
    assert!(runner.retry_step(&f.target, id, "git").await.is_err());
    assert_eq!(fs::read(store.metadata_path()).unwrap(), before);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn conflict_scope_approved_git_survives_commit_message_repair() {
    let f = start_git_resolution(false, true).await;
    let id = f.waiting.task_id;
    let store = ArtifactStore::open(&f.target, id).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "git".into(),
        vec![
            FakeAction::invalid_json("invalid".into()),
            FakeAction::json(commit_message_value("Use the approved resolution")),
        ],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    accept_plan_approval(&f.target, id, "git").unwrap();
    let done = runner.resume(&f.target, id).await.unwrap();
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["git", "git"]);
    assert_eq!(fs::read_to_string(&f.marker).unwrap().lines().count(), 2);
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("+also needed")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn conflict_scope_git_combines_manual_checkpoint_and_runs_tests_once() {
    let f = start_git_resolution(false, true).await;
    let id = f.waiting.task_id;
    let store = ArtifactStore::open(&f.target, id).unwrap();
    let q = read_queued_user_question(&store, "git").unwrap();
    assert!(matches!(
        q.presentation,
        UserQuestionPresentation::ConflictScopeApproval { .. }
    ));
    assert!(
        conflict_review_text(store.root(), &store.read_metadata().unwrap(), "git")
            .unwrap()
            .contains("+also needed")
    );
    accept_plan_approval(&f.target, id, "git").unwrap();
    let done = f.runner.resume(&f.target, id).await.unwrap();
    assert_eq!(
        done.status,
        TaskStatus::Completed,
        "{:?}",
        store.read_metadata().unwrap().step("git").unwrap().error
    );
    assert_eq!(
        f.fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git"
        ]
    );
    assert_eq!(fs::read_to_string(&f.marker).unwrap().lines().count(), 2);
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("also needed")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_patch_replay_stale_head_retry_usage_persists_for_manual_retry() {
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
            "review".into(),
            vec![scripted_action(|_| {
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git_conflict_resolution".into(),
            vec![
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved git replay\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during git resolution\n",
                            "advance during git resolution",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved and target advanced"
                            }))
                    }
                }),
                scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "resolved git after stale\n")?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved after stale head retry"
                    }))
                }),
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        fs::write(request.cwd.join("README.md"), "resolved git manual\n")?;
                        crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                        advance_target(
                            &target,
                            "README.md",
                            "target changed during manual git retry\n",
                            "advance during manual git retry",
                        )?;
                        scripted_json_response(json!({
                                "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                                "summary": "resolved after manual retry"
                            }))
                    }
                }),
                scripted_action(|request| {
                    fs::write(
                        request.cwd.join("README.md"),
                        "resolved git after second stale\n",
                    )?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved after second stale head retry"
                    }))
                }),
            ],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                anyhow::bail!("interrupted after stale git replay retry")
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        adapter.clone(),
    );
    let options = TaskOptions::default()
        .with_step_automation_overrides([("git".to_owned(), StepAutomationMode::Manual)]);

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner
        .resume_controlled_with_options(
            &target,
            waiting.task_id,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("git")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::GitConflictResolution { step } if step == "git"
    ));
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("git")
            .unwrap()
            .retry_state
            .git_patch_replay_stale_head_retries_used,
        1
    );

    accept_plan_approval(&target, waiting.task_id, "git").unwrap();
    let waiting = runner
        .resume_controlled_with_options(
            &target,
            waiting.task_id,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git"
        ]
    );

    reject_plan_approval(&target, waiting.task_id, "git", "try again").unwrap();
    advance_target(
        &target,
        "README.md",
        "target before manual git retry\n",
        "advance before manual git retry",
    )
    .unwrap();
    let waiting = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git",
            "git_conflict_resolution",
            "git_conflict_resolution"
        ]
    );
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.retry_state.git_patch_replay_stale_head_retries_used, 2);
    assert!(git.error.is_none());
    let question: QueuedUserQuestion = read_json(store.question_path("git")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::GitConflictResolution { step } if step == "git"
    ));
}

#[tokio::test]
async fn ask_user_and_checkpoint_steps_record_the_run_worktree() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::text("## Plan\n- one".into())],
    )]));
    let runner = fake_runner(Box::new(AskThenCheckpointWorkflow), fake);

    let waiting_for_ask = runner
        .start(
            "ask_then_checkpoint",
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
    assert_eq!(waiting_for_ask.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting_for_ask.task_id).unwrap();
    let ask_worktree = store
        .read_metadata()
        .unwrap()
        .step("confirm")
        .and_then(|step| step.worktree.clone())
        .expect("ask-user step records task worktree");

    answer_user_step(
        &target,
        waiting_for_ask.task_id,
        "confirm",
        json!({"passed": true, "summary": "approved"}),
    )
    .unwrap();
    let waiting_for_checkpoint = runner
        .resume(&target, waiting_for_ask.task_id)
        .await
        .unwrap();
    assert_eq!(waiting_for_checkpoint.status, TaskStatus::WaitingForUser);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("plan")
            .and_then(|step| step.worktree.as_ref()),
        Some(&ask_worktree)
    );
}

#[tokio::test]
async fn failing_readonly_tests_mutation_stops_without_retry_or_checkpoint() {
    let (_temp, target) = temp_git_repo();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: vec![failing_worktree_mutating_test_command(&target)],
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
    assert!(!store.question_path("tests").exists());
    let retries = store.failure_retries_for_step("tests").unwrap();
    assert!(retries.is_empty());
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Failed);
    assert_read_only_violation_path(
        &store,
        &metadata,
        "tests",
        1,
        "created",
        "readonly-check-failed-mutated.txt",
    );
}

#[tokio::test]
async fn ask_manual_checkpoint_and_questions_keep_frozen_prompt_and_images() {
    let (_temp, target) = temp_git_repo();
    let mut catalog = PromptCatalog::load_for_target(&target).unwrap();
    catalog
        .save_override("workflow.ask.ask", "Answer {{user_prompt}}".into(), vec![])
        .unwrap();
    let mut input = workflow_input(&target, "original-request");
    let staging = forgra_root(&target).join("tmp/composer-attachments/test");
    fs::create_dir_all(&staging).unwrap();
    let path = staging.join("source.png");
    fs::write(&path, b"png-bytes").unwrap();
    input.image_attachments.push(HarnessImageAttachment {
        name: "source.png".into(),
        path,
        mime_type: "image/png".into(),
        width: 10,
        height: 12,
        size_bytes: 9,
    });
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "ask".into(),
        vec![
            FakeAction::ask_user(HarnessUserQuestion {
                explain: None,
                question: "Which module?".into(),
                options: vec![],
                kind: HarnessQuestionKind::Clarification,
                restored_indices: Vec::new(),
            }),
            FakeAction::text("# Draft".into()),
            FakeAction::text("# Answer".into()),
        ],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    let options = TaskOptions::default()
        .with_step_automation_overrides([("ask".into(), StepAutomationMode::Manual)]);
    let id = runner
        .prepare_start_with_options("ask", input, 1, options)
        .unwrap()
        .task_id;
    catalog.reset("workflow.ask.ask").unwrap();
    let store = ArtifactStore::open(&target, id).unwrap();
    let resume = || runner.resume(&target, id);
    assert_eq!(resume().await.unwrap().status, TaskStatus::WaitingForUser);
    answer_user_step(&target, id, "ask", json!({"answer":"queue"})).unwrap();
    assert_eq!(resume().await.unwrap().status, TaskStatus::WaitingForUser);
    assert_eq!(store.read_markdown_artifact("ask").unwrap(), "# Draft");
    reject_plan_approval(&target, id, "ask", "clarify scope").unwrap();
    assert_eq!(resume().await.unwrap().status, TaskStatus::WaitingForUser);
    accept_plan_approval(&target, id, "ask").unwrap();
    assert_eq!(resume().await.unwrap().status, TaskStatus::Completed);
    assert_eq!(store.read_markdown_artifact("ask").unwrap(), "# Answer");
    assert_eq!(fake.calls(), ["ask", "ask", "ask"]);
    let calls = fake.requests();
    assert!(calls[0].prompt.contains("Answer original-request"));
    assert!(calls[1].prompt.contains("queue"));
    assert!(calls[2].prompt.contains("clarify scope"));
    assert!(calls[2].prompt.contains("replacement Markdown artifact"));
    assert!(calls[2].prompt.contains("## Previous artifact\n# Draft"));
    assert_eq!(calls[0].image_attachments.len(), 1);
    assert_eq!(calls[0].image_attachments, calls[2].image_attachments);
}

#[tokio::test]
async fn ask_retry_reuses_original_question_and_preserves_history() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "ask".into(),
        vec![
            FakeAction::text("First".into()),
            FakeAction::text("Second".into()),
        ],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    let id = runner
        .start_controlled_with_options(
            "ask",
            workflow_input(&target, "original question"),
            1,
            TaskControl::default(),
            TaskOptions::with_step_harness_overrides([(
                "ask".to_owned(),
                StepHarnessOverride {
                    effort: Some("medium".to_owned()),
                    ..Default::default()
                },
            )]),
        )
        .await
        .unwrap()
        .task_id;
    let store = ArtifactStore::open(&target, id).unwrap();
    let outcome = runner
        .retry_step_controlled(
            &target,
            id,
            "ask",
            workflow_control("ask", &[("ask", StepAutomationMode::Manual)]),
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    accept_plan_approval(&target, id, "ask").unwrap();
    let outcome = runner.resume(&target, id).await.unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["ask", "ask"]);
    for request in fake.requests() {
        assert_eq!(request.options.effort.as_deref(), Some("medium"));
        assert_eq!(request.harness_role, Some(HarnessRole::WorkflowAsk));
        assert!(request.prompt.contains("original question"));
    }
    assert_eq!(
        fs::read_to_string(store.root().join("01-ask/output.md")).unwrap(),
        "First"
    );
    assert_eq!(store.read_markdown_artifact("ask").unwrap(), "Second");
}

#[tokio::test]
async fn ask_workflow_explicit_approval_and_sandbox_overrides_pass_through() {
    let (_temp, target) = temp_git_repo();
    let fake = ask_harness(FakeAction::text("# Answer\n".to_owned()));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);

    let outcome = runner
        .start_controlled_with_options(
            "ask",
            WorkflowInput {
                user_prompt: "Explain this repository".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_runtime_overrides(
                [(
                    "ask".to_owned(),
                    StepHarnessOverride {
                        role_selection: None,
                        follow_opencode_role: false,
                        harness: None,
                        model: None,
                        effort: None,
                        codex_service_tier: None,
                        codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                        approval_policy: Some(ApprovalPolicy::Auto),
                        skill: None,
                    },
                )],
                [],
                [(
                    HarnessRole::WorkflowAsk,
                    HarnessProfile {
                        opencode_agent: None,
                        harness: HarnessKind::Codex,
                        model: Some("task-ask-model".to_owned()),
                        effort: Some("high".to_owned()),
                        codex_service_tier: None,
                        codex_sandbox: None,
                        approval_policy: Some(ApprovalPolicy::AskUser),
                    },
                )],
            ),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(requests[0].options.model.as_deref(), Some("task-ask-model"));
    assert_eq!(requests[0].options.effort.as_deref(), Some("high"));
    assert_eq!(
        requests[0].options.codex_sandbox,
        Some(CodexSandboxMode::WorkspaceWrite)
    );
    assert_eq!(
        requests[0].options.approval_policy,
        Some(ApprovalPolicy::Auto)
    );

    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("ask").unwrap();
    assert_eq!(audit[0].role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(audit[0].requested_approval.as_deref(), Some("auto"));
    assert_eq!(
        audit[0].requested_sandbox.as_deref(),
        Some("workspace-write")
    );
}

#[tokio::test]
async fn trusted_ask_full_access_is_applied_without_approval_question() {
    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
    fs::write(
        config_path(&target),
        r#"{
                "harness_profiles": {
                    "trusted_full_access": {
                        "harness": "codex",
                        "model": "trusted-model",
                        "approval_policy": "full_access"
                    }
                },
                "roles": {
                    "ask": "trusted_full_access"
                }
            }"#,
    )
    .unwrap();
    let config = load_validated_forgra_config(&target).unwrap();
    crate::codex_trust::trust_codex_config(&target, &config).unwrap();
    let fake = ask_harness(FakeAction::text("# Answer\n".to_owned()));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);

    let outcome = runner
        .start_controlled(
            "ask",
            WorkflowInput {
                user_prompt: "Explain this repository".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(
        requests[0].options.approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(requests[0].options.codex_sandbox, None);
    assert_eq!(
        requests[0]
            .options
            .effective_codex_sandbox(CodexSandboxMode::from_permission(requests[0].permission,)),
        CodexSandboxMode::DangerFullAccess
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("ask").unwrap();
    assert_eq!(audit[0].role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(audit[0].requested_approval.as_deref(), Some("full_access"));
    assert_eq!(
        audit[0].requested_sandbox.as_deref(),
        Some("danger-full-access")
    );
    assert!(!store.question_path("ask").exists());
}

#[tokio::test]
async fn trusted_ask_full_access_still_surfaces_genuine_model_questions() {
    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
    fs::write(
        config_path(&target),
        r#"{
                "harness_profiles": {
                    "ui_full_access": {
                        "harness": "codex",
                        "model": "trusted-ui-model",
                        "approval_policy": "full_access",
                        "codex_sandbox": "danger_full_access"
                    }
                },
                "roles": {
                    "ask": "ui_full_access"
                }
            }"#,
    )
    .unwrap();
    let config = load_validated_forgra_config(&target).unwrap();
    crate::codex_trust::trust_codex_profile(&target, &config, "ui_full_access").unwrap();
    let fake = ask_harness(FakeAction::ask_user(HarnessUserQuestion {
        explain: None,
        question: "Which explanation should I provide?".to_owned(),
        options: vec![UserQuestionOption {
            label: "Architecture".to_owned(),
            description: "Explain the repository architecture.".to_owned(),
            recommended: true,
        }],
        kind: HarnessQuestionKind::Clarification,
        restored_indices: Vec::new(),
    }));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);

    let outcome = runner
        .start_controlled(
            "ask",
            WorkflowInput {
                user_prompt: "Explain this repository".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].options.model.as_deref(),
        Some("trusted-ui-model")
    );
    assert_eq!(requests[0].harness_role, Some(HarnessRole::WorkflowAsk));
    assert_eq!(
        requests[0].options.approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(
        requests[0].options.codex_sandbox,
        Some(CodexSandboxMode::DangerFullAccess)
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    assert!(store.question_path("ask").exists());
}

#[tokio::test]
async fn muse_consent_workflow_cancel_and_disconnect_keep_resumable_step() {
    struct Launch;
    #[async_trait::async_trait]
    impl HarnessAdapter for Launch {
        async fn execute(&self, mut req: HarnessRequest) -> Result<HarnessResponse> {
            assert!(req.execution.control.muse_consent);
            assert_ne!(
                Some(&req.cwd),
                req.execution.workspace.catalog_root.as_ref()
            );
            req.harness = HarnessKind::Muse;
            if req.step_id == "implement" {
                req.harness_role = Some(HarnessRole::WorkflowImplement);
            }
            req.options = HarnessOptions {
                approval_policy: Some(ApprovalPolicy::FullAccess),
                ..Default::default()
            };
            crate::muse::execute(&req, "test", false, None)
                .await
                .context(crate::harness_adapters::approval::ApprovalStop)?;
            panic!("unexpected provider submission")
        }
    }
    let (_temp, target) = temp_git_repo();
    crate::artifacts::write_json(
        config_path(&target),
        &json!({
            "roles":{"implement_medium":"main","git_conflict_resolution":"main"},
            "harness_profiles":{"main":{"harness":"muse","approval_policy":"full_access"}}
        }),
    )
    .unwrap();
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Muse, Arc::new(Launch));
    adapters.insert(HarnessKind::FakeCodex, Arc::new(Launch));
    let step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![]).unwrap();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![
            Box::new(SingleStepWorkflow { step }) as Box<dyn Workflow>
        ])
        .unwrap(),
        adapters,
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let mut previous = None;
    let mut token = String::new();
    for action in ["cancel", "close answers", "close events"] {
        let (events, mut rx) = mpsc::unbounded_channel();
        let (answers, incoming) = mpsc::unbounded_channel();
        let control = TaskControl {
            tui_owned: true,
            event_sender: Some(events),
            live_answer_receiver: Some(Arc::new(TokioMutex::new(incoming))),
            ..Default::default()
        };
        let run = async {
            if let Some(id) = previous {
                runner.resume_controlled(&target, id, control).await
            } else {
                runner
                    .start_controlled("single", workflow_input(&target, "test"), 1, control)
                    .await
            }
        };
        let respond = async {
            while let Some(event) = rx.recv().await {
                if let TaskEvent::Harness(HarnessStreamEvent::UserQuestion { batch, .. }) = event {
                    assert_eq!(batch.first.kind, HarnessQuestionKind::MuseConsent);
                    let current =
                        crate::acp::question_request_token(&batch.first.question).unwrap();
                    assert_ne!(current, token);
                    token = current.to_owned();
                    if action == "close events" {
                        rx.close();
                        answers.closed().await;
                    } else if action == "cancel" {
                        answers
                            .send(HarnessLiveAnswer {
                                selected_index: 1,
                                selected_indices: vec![],
                                notes: None,
                                answer: json!({"index":2,"acpRequest":current}),
                            })
                            .unwrap();
                    }
                    break;
                }
            }
            drop(answers);
        };
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(run, respond)
        })
        .await
        .unwrap();
        let outcome = outcome.unwrap();
        assert_eq!(outcome.status, TaskStatus::Stopped, "{outcome:?}");
        assert!(!token.is_empty());
        previous = Some(outcome.task_id);
        let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
        let metadata = store.read_metadata().unwrap();
        let step = metadata.step("implement").unwrap();
        assert!(step.pending_question.is_none());
        assert!(step.retry_state.next_retry.is_none());
        let audits = store.read_harness_invocations("implement").unwrap();
        assert_eq!(
            audits.last().unwrap().status,
            HarnessInvocationStatus::Failed
        );
        assert!(step.worktree.as_ref().unwrap().is_dir());
        assert!(store.step_user_answers("implement").unwrap().is_empty());
    }

    let store = ArtifactStore::open(&target, previous.unwrap()).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let step = metadata.step("implement").unwrap();
    let attempt = step.attempts;
    let cwd = step.worktree.clone().unwrap();
    let mut execution = HarnessExecution::default();
    execution.workspace.catalog_root = Some(target.clone());
    execution.workspace.workspace_writable_root = Some(cwd.clone());
    let request = HarnessRequest {
        harness: HarnessKind::Muse,
        harness_role: Some(HarnessRole::ConflictResolution),
        step_id: "implement_conflict_resolution".into(),
        skill: None,
        skill_source: None,
        prompt: "resolve".into(),
        image_attachments: vec![],
        cwd,
        output_schema: json!({}),
        output_format: StepArtifactFormat::Json,
        timeout: Duration::ZERO,
        mode: StepMode::Mutating,
        permission: PermissionPosture::WorkspaceWrite,
        options: HarnessOptions {
            approval_policy: Some(ApprovalPolicy::FullAccess),
            ..Default::default()
        },
        execution,
    };
    let (events, mut rx) = mpsc::unbounded_channel();
    let (answers, incoming) = mpsc::unbounded_channel();
    let control = TaskControl {
        tui_owned: true,
        event_sender: Some(events),
        live_answer_receiver: Some(Arc::new(TokioMutex::new(incoming))),
        ..Default::default()
    };
    let mut capture = TranscriptStreamCapture::default();
    let run = runner.execute_audited_harness_request(
        request,
        &store,
        &mut metadata,
        "implement",
        "implement",
        attempt,
        &control,
        &mut capture,
    );
    let respond = async {
        while let Some(event) = rx.recv().await {
            if let TaskEvent::Harness(HarnessStreamEvent::UserQuestion { step_id, batch }) = event {
                assert_eq!(step_id, "implement");
                assert!(
                    batch
                        .first
                        .question
                        .contains("Requested by git_conflict_resolution")
                );
                let token = crate::acp::question_request_token(&batch.first.question).unwrap();
                answers
                    .send(HarnessLiveAnswer {
                        selected_index: 1,
                        selected_indices: vec![],
                        notes: None,
                        answer: json!({"index":2,"acpRequest":token}),
                    })
                    .unwrap();
                return;
            }
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(run, respond)
    })
    .await
    .unwrap();
    assert!(
        result
            .unwrap_err()
            .is::<crate::harness_adapters::approval::ApprovalStop>()
    );
    let audits = store.read_harness_invocations("implement").unwrap();
    assert_eq!(
        audits.last().unwrap().step_id,
        "implement_conflict_resolution"
    );
    assert!(store.step_user_answers("implement").unwrap().is_empty());
}
