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

#[tokio::test]
async fn antigravity_quota_banner_error_stops_without_structured_repair() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "review".into(),
        vec![scripted_action(|_| {
            let details = crate::rate_limits::antigravity_quota_banner_details(
                "⚠ Individual quota reached. Your quota will reset soon.",
            )
            .expect("banner details");
            Err(anyhow!(
                crate::rate_limits::AntigravityQuotaBannerStop::new(details)
            ))
        })],
    )]));
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([unknown_rate_limit(
        HarnessKind::FakeAntigravity,
    )]));
    let mut step =
        read_only_step::<GateResult>("review", HarnessKind::FakeAntigravity, Vec::new()).unwrap();
    step.retries.process_retries = 1;
    step.retries.structured_repair_retries = 2;
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeAntigravity, adapter.clone());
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
    assert_eq!(adapter.calls(), ["review"]);
    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Blocked);
    assert_eq!(review.retry_state.process_retries_used, 0);
    assert_eq!(review.retry_state.structured_repair_retries_used, 0);
    let error = review.error.as_deref().expect("blocked error");
    assert!(error.contains("Individual quota reached"), "{error}");
    let stderr = fs::read_to_string(store.stderr_path("review")).unwrap();
    assert!(stderr.contains("Individual quota reached"), "{stderr}");
    let transcript = fs::read_to_string(store.step_transcript_path("review")).unwrap();
    assert!(
        transcript.contains("Individual quota reached"),
        "{transcript}"
    );
}

#[test]
fn implement_preflight_fast_path_ready_at_same_head_with_large_untracked() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&implement)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let repo = GitRepo::require(&target).unwrap();
    let dir = target.join("out/build-clang/CMakeFiles");
    fs::create_dir_all(&dir).unwrap();
    for index in 0..2000 {
        fs::write(dir.join(format!("file-{index:04}.o")), "x").unwrap();
    }
    let replay = PatchReplay {
        phase_file: store.root().join("pending.json"),
        pending: None,
    };
    assert!(
        implement_preflight_fast_path_ready(
            &implement, &store, &metadata, &replay, None, None, None, &repo, &target,
        )
        .unwrap()
    );
    assert!(
        !implement_preflight_fast_path_ready(
            &implement,
            &store,
            &metadata,
            &replay,
            None,
            None,
            Some(b"saved patch"),
            &repo,
            &target,
        )
        .unwrap()
    );
    assert!(
        !implement_preflight_fast_path_ready(
            &implement,
            &store,
            &metadata,
            &replay,
            Some(b"review input"),
            None,
            None,
            &repo,
            &target,
        )
        .unwrap()
    );
    let (_other_temp, other) = temp_git_repo();
    fs::write(other.join("other.txt"), "moved\n").unwrap();
    crate::git::run_git_status_at(&other, ["add", "other.txt"]).unwrap();
    crate::git::run_git_status_at(&other, ["commit", "-m", "moved head"]).unwrap();
    let other_repo = GitRepo::require(&other).unwrap();
    assert!(
        !implement_preflight_fast_path_ready(
            &implement,
            &store,
            &metadata,
            &replay,
            None,
            None,
            None,
            &other_repo,
            &target,
        )
        .unwrap()
    );
}

fn prepare_stopped_implement_resume(
    target: &Utf8Path,
    adapter: Arc<ScriptedHarnessAdapter>,
) -> (TaskRunner, ArtifactStore, Uuid, Utf8PathBuf) {
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeCodex, adapter);
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(SingleStepWorkflow {
            step: implement.clone(),
        }) as Box<dyn Workflow>])
        .unwrap(),
        adapters,
    )
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::with_checks([
        unknown_rate_limit(HarnessKind::FakeCodex),
    ])));
    let prepared = runner
        .prepare_start_with_options(
            "single",
            workflow_input(target, "test"),
            1,
            TaskOptions::default(),
        )
        .unwrap();
    let store = ArtifactStore::open(target, prepared.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let repo = GitRepo::require(target).unwrap();
    let worktree = repo
        .create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)
        .unwrap();
    mark_step_running(
        &store,
        &mut metadata,
        &implement,
        &worktree,
        Some(HarnessKind::FakeCodex),
    )
    .unwrap();
    metadata.set_status(TaskStatus::Stopped);
    store.replace_metadata(&metadata).unwrap();
    (runner, store, prepared.task_id, worktree)
}

fn create_large_untracked_build(worktree: &Utf8Path) {
    let dir = worktree.join("out/build-clang/CMakeFiles");
    fs::create_dir_all(&dir).unwrap();
    for index in 0..800 {
        fs::write(dir.join(format!("file-{index:04}.o")), "x").unwrap();
    }
}

fn successful_implement_response(
    request: HarnessRequest,
    remove_untracked: bool,
) -> Result<HarnessResponse> {
    if remove_untracked {
        fs::remove_dir_all(request.cwd.join("out")).unwrap();
    }
    fs::write(request.cwd.join("README.md"), "harness edit\n").unwrap();
    scripted_json_response(json!({
        "changed_files": [],
        "summary": "Updated README",
        "validation_summary": "not run",
        "file_line_stats": null,
        "patch_artifact": null
    }))
}

#[tokio::test]
async fn same_head_implement_resume_with_large_untracked_reaches_harness() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            successful_implement_response(request, true)
        })],
    )]));
    let (runner, store, task_id, worktree) =
        prepare_stopped_implement_resume(&target, adapter.clone());
    create_large_untracked_build(&worktree);

    let outcome = runner.resume(&target, task_id).await.unwrap();

    assert!(
        matches!(
            outcome.status,
            TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
        ),
        "{:?}",
        outcome.status
    );
    assert_eq!(adapter.calls(), ["implement"]);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Completed
    );
    let stdout = fs::read_to_string(store.stdout_path("implement")).unwrap();
    assert!(stdout.contains("skipping replay"), "{stdout}");
    let stderr = fs::read_to_string(store.stderr_path("implement")).unwrap_or_default();
    assert!(!stderr.contains("patch capture rejected"), "{stderr}");
}

#[tokio::test]
async fn moved_target_head_still_enforces_capture_budget_before_harness() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|_| Err(anyhow!("harness should not run")))],
    )]));
    let (runner, store, task_id, worktree) =
        prepare_stopped_implement_resume(&target, adapter.clone());
    create_large_untracked_build(&worktree);
    fs::write(target.join("moved.txt"), "moved\n").unwrap();
    crate::git::run_git_status_at(&target, ["add", "moved.txt"]).unwrap();
    crate::git::run_git_status_at(&target, ["commit", "-m", "moved head"]).unwrap();

    let outcome = runner.resume(&target, task_id).await.unwrap();

    assert_eq!(outcome.status, TaskStatus::Blocked);
    assert!(adapter.calls().is_empty());
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("implement").unwrap();
    assert_eq!(step.status, StepStatus::Blocked);
    let error = step.error.as_deref().expect("capture budget error");
    assert!(error.contains("patch capture rejected"), "{error}");
    assert!(error.contains("UTF-8 bytes"), "{error}");
    assert!(error.contains("limit is 24576 bytes"), "{error}");
    assert!(error.contains("out/build-clang/CMakeFiles/"), "{error}");
    let stderr = fs::read_to_string(store.stderr_path("implement")).unwrap();
    assert_eq!(
        stderr.matches("patch capture rejected").count(),
        1,
        "{stderr}"
    );
    assert!(stderr.contains("out/build-clang/CMakeFiles/"), "{stderr}");
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(
        transcript.matches("patch capture rejected").count(),
        1,
        "{transcript}"
    );
    assert!(transcript.contains("24576"), "{transcript}");
}

#[tokio::test]
async fn final_patch_capture_still_enforces_budget_and_records_diagnostic() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            successful_implement_response(request, false)
        })],
    )]));
    let (runner, store, task_id, worktree) =
        prepare_stopped_implement_resume(&target, adapter.clone());
    create_large_untracked_build(&worktree);

    let outcome = runner.resume(&target, task_id).await.unwrap();

    assert_eq!(outcome.status, TaskStatus::Blocked);
    assert_eq!(adapter.calls(), ["implement"]);
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("implement").unwrap();
    assert_eq!(step.status, StepStatus::Blocked);
    let error = step.error.as_deref().expect("capture budget error");
    assert!(error.contains("patch capture rejected"), "{error}");
    assert!(error.contains("out/build-clang/CMakeFiles/"), "{error}");
    let stdout = fs::read_to_string(store.stdout_path("implement")).unwrap();
    assert!(stdout.contains("skipping replay"), "{stdout}");
    let stderr = fs::read_to_string(store.stderr_path("implement")).unwrap();
    assert_eq!(
        stderr.matches("patch capture rejected").count(),
        1,
        "{stderr}"
    );
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert_eq!(
        transcript.matches("patch capture rejected").count(),
        1,
        "{transcript}"
    );
    assert!(
        transcript.contains("out/build-clang/CMakeFiles/"),
        "{transcript}"
    );
}

#[test]
fn block_diagnostic_appends_stderr_and_attempt_transcript() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![StepTaskMetadata::pending(&implement)];
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    ensure_step_attempt_transcript_artifact(&store, &mut metadata, "implement", 1).unwrap();

    record_step_block_diagnostic(
        &store,
        &metadata,
        "implement",
        "patch capture rejected paths totaling 30000 UTF-8 bytes; the limit is 24576 bytes",
    )
    .unwrap();

    let stderr = fs::read_to_string(store.stderr_path("implement")).unwrap();
    assert!(stderr.contains("30000"), "{stderr}");
    let transcript =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    assert!(transcript.contains("30000"), "{transcript}");
    assert_eq!(
        metadata.step("implement").unwrap().status,
        StepStatus::Pending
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

#[test]
fn mutating_no_diff_retry_uses_invalid_json_retry_for_all_workflows() {
    for workflow_id in ["plan_implement_review", "ask"] {
        let (_temp, target) = temp_git_repo();
        let catalog = PromptCatalog::load_for_target(&target).unwrap();
        let snapshot = catalog.snapshot_for_workflow(workflow_id);
        assert!(
            !snapshot
                .templates
                .contains_key("callsite.task.mutating_no_diff_retry"),
            "{workflow_id}"
        );
        assert!(
            snapshot
                .templates
                .contains_key("callsite.task.invalid_json_retry"),
            "{workflow_id}"
        );
        let mut metadata = TaskMetadata::new(
            workflow_id,
            target.clone(),
            Some(workflow_input(&target, "test")),
            TaskKind::Workflow,
            1,
        );
        metadata.prompt_snapshot = Some(Box::new(snapshot));
        let store = ArtifactStore::create(&target, &metadata).unwrap();
        let error =
            anyhow!("mutating step 'implement' completed without producing any worktree changes");

        let rendered = retry_prompt_for_invalid_output(
            &store,
            "original prompt",
            StepArtifactFormat::Json,
            &error,
            "{\"rejected\":true}".to_owned(),
        )
        .unwrap();

        assert!(
            rendered.contains("original prompt"),
            "{workflow_id}: {rendered}"
        );
        assert!(
            rendered.contains("completed without producing any worktree changes"),
            "{workflow_id}: {rendered}"
        );
        assert!(
            rendered.contains("{\"rejected\":true}"),
            "{workflow_id}: {rendered}"
        );
        assert!(
            rendered.contains(
                "Verify git status --short in this worktree. Correct changed_files to [] if no edits are needed, or complete the missing edits. Return only valid JSON."
            ),
            "{workflow_id}: {rendered}"
        );
    }
}
