use super::*;

#[tokio::test]
async fn step_execution_records_do_not_append_for_tool_resume() {
    let (_temp, target) = temp_git_repo();
    let step = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::default());
    let runner = fake_runner(Box::new(SingleStepWorkflow { step: step.clone() }), fake);
    let prepared = runner
        .prepare_start_with_storage_base(
            "single",
            workflow_input(&target, "test"),
            1,
            TaskOptions::default(),
            None,
        )
        .unwrap();
    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let worktree = GitRepo::require(&target)
        .unwrap()
        .create_worktree(metadata.id, TASK_WORKTREE_STEP_ID)
        .unwrap();
    mark_step_running(&store, &mut metadata, &step, &worktree, None).unwrap();
    metadata.set_status(TaskStatus::Stopped);
    store.replace_metadata(&metadata).unwrap();

    let outcome = runner.resume(&target, prepared.task_id).await.unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .map(|record| (record.sequence, record.step_id.as_str(), record.attempt))
            .collect::<Vec<_>>(),
        vec![(1, "tests", 1)]
    );
    assert_eq!(metadata.step("tests").unwrap().attempts, 1);
}

#[tokio::test]
async fn resume_rejects_missing_runtime_options_despite_launch_manifest() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::text("## Plan\n- default".to_owned())],
    )]));
    let runner = fake_runner(Box::new(AskThenPlanWorkflow), fake.clone());
    let stale_options = TaskOptions::with_step_harness_overrides([(
        "plan".to_owned(),
        StepHarnessOverride {
            model: Some("stale-model".to_owned()),
            ..StepHarnessOverride::default()
        },
    )])
    .with_automation(TaskAutomationMode::Automatic);

    let waiting = runner
        .start("ask_then_plan", workflow_input(&target, "test"), 1)
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.runtime_options = None;
    store.replace_metadata(&metadata).unwrap();
    crate::launch_manifest::write_tui_launch_manifest(
        store.root(),
        &crate::launch_manifest::TuiLaunchManifest::resume_workflow(stale_options),
    )
    .unwrap();
    let original = fs::read(store.metadata_path()).unwrap();
    assert!(runner.resume(&target, waiting.task_id).await.is_err());
    assert_eq!(fs::read(store.metadata_path()).unwrap(), original);
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn workflow_lifecycle_refresh_does_not_touch_still_waiting_user_resume() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(|_| {
            scripted_json_response(plan_value("## Plan\n- one"))
        })],
    )]));
    let runner = scripted_runner(Box::new(AskThenPlanWorkflow), adapter);

    let waiting = runner
        .start(
            "ask_then_plan",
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
    let worktree = recorded_step_worktree(&target, waiting.task_id, "confirm");
    fs::write(worktree.join("README.md"), "dirty while waiting\n").unwrap();
    fs::write(worktree.join("scratch.txt"), "scratch\n").unwrap();

    let still_waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(still_waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fs::read_to_string(worktree.join("README.md")).unwrap(),
        "dirty while waiting\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.join("scratch.txt")).unwrap(),
        "scratch\n"
    );
}
