use super::*;

#[test]
fn stale_head_retry_limit_blocked_task_is_actionable_and_prepares_resume() {
    let (_temp, target) = temp_git_repo();
    let store = create_stale_head_retry_limit_blocked_task(&target);
    let mut metadata = store.read_metadata().unwrap();

    assert_eq!(
        actionable_blocked_task_recovery(&store, &metadata),
        Some(ActionableBlockedTaskRecovery::StaleHeadReplay {
            step_id: "review".to_owned()
        })
    );
    assert!(blocked_step_without_user_action(&metadata));

    let graph = metadata.graph.clone().unwrap();
    prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();

    assert_eq!(metadata.status, TaskStatus::Queued);
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Pending);
    assert_eq!(
        review.retry_state.lifecycle_refresh_stale_head_retries_used,
        1
    );
    assert!(review.error.is_none());
    assert!(review.artifact.is_none());
    assert!(!blocked_step_without_user_action(&metadata));
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
    assert!(store.artifact_path("review").exists());
}

#[tokio::test]
async fn structured_rate_limit_error_stops_without_retrying_provider() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(|_| {
            Err(anyhow!(
                "{}",
                json!({
                    "error": {
                        "type": "rate_limit_reached",
                        "message": "limit reached"
                    }
                })
            ))
        })],
    )]));
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([unknown_rate_limit(
        HarnessKind::FakeCodex,
    )]));
    let mut step =
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    step.retries.process_retries = 1;
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeCodex, adapter.clone());
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![
            Box::new(SingleStepWorkflow { step }) as Box<dyn Workflow>
        ])
        .unwrap(),
        adapters,
    )
    .with_rate_limit_reader(reader.clone());

    let stopped = runner
        .start("single", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert_eq!(adapter.calls(), ["plan"]);
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Blocked);
    assert_eq!(plan.retry_state.process_retries_used, 0);
    assert!(
        plan.error
            .as_deref()
            .is_some_and(|error| error.contains("rate limit reached"))
    );
}

#[test]
fn workflow_implement_retry_context_uses_stored_failure_retry_note() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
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
    metadata.steps.push(StepTaskMetadata::pending(&implement));
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let mut plain = "approved plan and contract".to_owned();
    append_implementation_retry_context(
        &mut plain,
        &implement,
        &store,
        2,
        &ImplementationRetryInput::default(),
        None,
    )
    .unwrap();
    assert_eq!(plain, "approved plan and contract");
    store
        .append_failure_retry(
            "implement",
            "manual retry feedback",
            &format!("stored failure {}\nstored-truncated-away", "x".repeat(1500)),
            false,
        )
        .unwrap();
    let mut prompt = "User plan mentions Implementation retry context:".to_owned();

    append_implementation_retry_context(
        &mut prompt,
        &implement,
        &store,
        2,
        &ImplementationRetryInput::default(),
        None,
    )
    .unwrap();

    assert_eq!(prompt.matches("## Rework feedback").count(), 1);
    assert!(prompt.contains("Feedback: manual retry feedback"));
    assert!(prompt.contains("Error: stored failure"));
    assert!(prompt.contains("... <truncated>"));
    assert!(!prompt.contains("stored-truncated-away"));
    let long_note = format!("operator note {}", "Ã©".repeat(1200));
    let bounded = compact_retry_note("retry subprocess disconnected", &long_note);
    assert!(bounded.contains("Error: retry subprocess disconnected"));
    assert!(bounded.contains("Feedback: operator note"));
    assert_eq!(
        bounded.chars().count(),
        IMPLEMENTATION_RETRY_ERROR_NOTE_CHAR_LIMIT
    );

    // An explicit retry of a successful attempt starts with no failure feedback.
    let state = metadata.step_mut("implement").unwrap();
    state.mark_completed("output.json".into());
    state.reset_for_retry();
    store.replace_metadata(&metadata).unwrap();
    let mut fresh = "approved plan".to_owned();
    append_implementation_retry_context(
        &mut fresh,
        &implement,
        &store,
        3,
        &ImplementationRetryInput::default(),
        None,
    )
    .unwrap();
    assert_eq!(fresh, "approved plan");
}
