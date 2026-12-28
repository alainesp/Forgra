use super::*;

#[test]
fn lifecycle_refresh_scope_blocked_task_is_actionable_and_preserves_predecessor_progress() {
    let (_temp, target) = temp_git_repo();
    let store = create_lifecycle_refresh_scope_blocked_task(&target);
    let mut metadata = store.read_metadata().unwrap();

    assert_eq!(
        actionable_blocked_task_recovery(&store, &metadata),
        Some(
            ActionableBlockedTaskRecovery::LifecycleRefreshReplayFailure {
                step_id: "tests".to_owned()
            }
        )
    );
    assert!(blocked_step_without_user_action(&metadata));

    let graph = metadata.graph.clone().unwrap();
    prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();

    assert_eq!(metadata.status, TaskStatus::Queued);
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::Completed);
    assert_eq!(
        implement.artifact.as_deref(),
        Some("01-implement/output.json")
    );
    assert_eq!(implement.patch.as_deref(), Some("01-implement/patch.patch"));
    assert!(store.artifact_path("implement").exists());
    assert!(store.patch_path("implement").exists());
    let tests = metadata.step("tests").unwrap();
    assert_eq!(tests.status, StepStatus::Pending);
    assert!(tests.error.is_none());
    assert!(tests.artifact.is_none());
    assert!(!store.question_path("tests").exists());
    assert!(store.artifact_path("tests").exists());
    let tests_execution = metadata.step_execution("tests", 1).unwrap();
    assert!(
        store
            .root()
            .join(&tests_execution.execution_dir)
            .join("output.json")
            .exists()
    );
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
}

#[test]
fn checkout_gate_migrates_waiting_git_and_preserves_queued_conflict_replay() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_git_conflict_checkpoint(&target);
    let mut metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.clone().unwrap();
    metadata.status = TaskStatus::WaitingForUser;
    metadata
        .update_step("git", |step| {
            step.status = StepStatus::WaitingForUser;
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    assert!(crate::checkout_gate::owns(&target, &metadata).unwrap());

    metadata.status = TaskStatus::Queued;
    metadata
        .update_step("git", |step| {
            step.status = StepStatus::Blocked;
            step.artifact = None;
        })
        .unwrap();
    prepare_blocked_resume_rework(&store, &mut metadata, &graph).unwrap();
    assert_eq!(
        git_conflict_recovery_step(&store, &metadata, &graph).as_deref(),
        Some("git")
    );
}

#[tokio::test]
async fn checkout_gate_withdrawn_resume_cannot_restart_stopped_owner() {
    use crate::launch_manifest::{
        TuiLaunchManifest, execute_tui_launch_manifest, write_tui_launch_manifest,
    };
    let (_temp, root) = temp_git_repo();
    let metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let manifest = TuiLaunchManifest::resume_workflow(TaskOptions::default());
    write_tui_launch_manifest(store.root(), &manifest).unwrap();
    crate::checkout_gate::register(&root, &metadata).unwrap();
    crate::checkout_gate::stop(&root, metadata.id).unwrap();
    let error =
        execute_tui_launch_manifest(root.clone(), metadata.id, manifest, TaskControl::default())
            .await
            .unwrap_err();
    assert!(error.is::<std::io::Error>());
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Stopped);
    assert!(!crate::checkout_gate::owns(&root, &metadata).unwrap());
}

#[test]
fn prepare_start_with_serial_options_persists_serial_metadata() {
    let (_temp, target) = temp_git_repo();
    let runner = fake_runner(
        Box::new(TestWorkflow { mutating: false }),
        Arc::new(FakeHarnessAdapter::default()),
    );

    let outcome = runner
        .prepare_start_with_options(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskOptions::serial(),
        )
        .unwrap();

    let metadata: TaskMetadata = read_json(task_metadata_path(&outcome.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(metadata.serial);
}

#[test]
fn ordering_only_predecessor_artifact_is_not_rendered_into_prompt() {
    let (_temp, target) = temp_git_repo();
    let prelude =
        read_only_step::<GateResult>("ordering_prelude", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let downstream = read_only_step::<GateResult>("after", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_run_after(["ordering_prelude".to_owned()]);
    let graph = WorkflowGraph::new(vec![prelude.clone(), downstream.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(workflow_input(&target, "test")),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![
        StepTaskMetadata::pending(&prelude),
        StepTaskMetadata::pending(&downstream),
    ];
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact(
            "ordering_prelude",
            &json!({"passed": true, "summary": "ORDER_ONLY_SECRET_MARKER"}),
            &prelude.output_schema,
        )
        .unwrap();

    let prompt = render_prompt(&downstream, &graph, &store).unwrap();

    assert!(!prompt.contains("ORDER_ONLY_SECRET_MARKER"));
    assert!(downstream.required_artifacts.is_empty());
}

#[tokio::test]
async fn prepared_start_reports_removed_harness_before_waiting_for_dependencies() {
    let (_temp, target) = temp_git_repo();
    let dependency = create_run_with_status(&target, "dependency", TaskStatus::Running);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());
    let prepared = runner
        .create_pending_with_options(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskOptions::default().with_depends_on([dependency.id]),
        )
        .unwrap();
    let path = crate::runtime_config::tui_document::tui_config_path(&target);
    let stale = r#"{"composer":{"interactive_harness":"fake_claude"}}"#;
    fs::write(&path, stale).unwrap();
    // A cancelled wait would immediately return Stopped if start entered polling.
    let control = TaskControl::default();
    control.cancellation_token.cancel();
    let error = runner
        .start_prepared(&target, prepared.task_id, control)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("composer.interactive_harness"));
    assert!(error.to_string().contains("tui.json"));
    assert!(fake.requests().is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), stale);
    assert_eq!(
        ArtifactStore::open(&target, prepared.task_id)
            .unwrap()
            .read_metadata()
            .unwrap()
            .status,
        TaskStatus::Backlog
    );
}

#[tokio::test]
async fn run_with_dependency_problem_blocks_without_executing() {
    let (_temp, target) = temp_git_repo();
    let dependency = create_run_with_status(&target, "dependency", TaskStatus::Failed);
    let dependency_id = dependency.id;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());

    let outcome = runner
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
            TaskOptions::default().with_depends_on([dependency_id]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Blocked);
    assert!(fake.requests().is_empty());
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.depends_on, vec![dependency_id]);
    assert!(
        metadata
            .dependency_blocker
            .unwrap()
            .contains(&dependency_id.to_string())
    );
    assert!(metadata.worktree_recovery.is_none());
    assert!(!target.join(".forgra/worktrees").exists());
    assert_eq!(
        runner
            .resume(&target, outcome.task_id)
            .await
            .unwrap()
            .status,
        TaskStatus::Blocked
    );
    assert!(!target.join(".forgra/worktrees").exists());
}

#[tokio::test]
async fn run_dependency_wait_stops_on_cancellation() {
    let (_temp, target) = temp_git_repo();
    let dependency = create_run_with_status(&target, "dependency", TaskStatus::Running);
    let dependency_id = dependency.id;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());
    let cancellation_token = CancellationToken::new();
    let run = runner.start_controlled_with_options(
        "readonly",
        WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        TaskControl {
            cancellation_token: cancellation_token.clone(),
            ..TaskControl::default()
        },
        TaskOptions::default().with_depends_on([dependency_id]),
    );
    tokio::pin!(run);

    let cancel_at = tokio::time::sleep(DEPENDENCY_POLL_INTERVAL + Duration::from_millis(100));
    tokio::pin!(cancel_at);
    let mut cancelled = false;
    let outcome = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            tokio::select! {
                result = &mut run => break result,
                _ = &mut cancel_at, if !cancelled => {
                    cancellation_token.cancel();
                    cancelled = true;
                }
            }
        }
    })
    .await
    .expect("run returned after dependency wait cancellation")
    .unwrap();

    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert!(fake.requests().is_empty());
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(metadata.depends_on, vec![dependency_id]);
}
