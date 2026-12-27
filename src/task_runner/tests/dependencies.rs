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
async fn checkout_gate_stopped_group_resumes_aggregate_delivery() {
    let (_temp, root) = temp_git_repo();
    let runner = fake_runner(
        Box::new(TestWorkflow { mutating: true }),
        Arc::new(FakeHarnessAdapter::new()),
    );
    let mut metadata = TaskMetadata::new(
        "__subtask_group",
        root.clone(),
        None,
        TaskKind::SubtaskGroup {
            title: "aggregate".into(),
        },
        1,
    );
    metadata.status = TaskStatus::CompletedPendingDelivery;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_final_patch("aggregate patch").unwrap();
    crate::checkout_gate::stop(&root, metadata.id).unwrap();
    assert!(!crate::checkout_gate::owns(&root, &metadata).unwrap());
    let outcome = runner.resume(&root, metadata.id).await.unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&metadata.id)
    );
    assert!(
        QueueStore::new(root)
            .list_items()
            .unwrap()
            .iter()
            .any(|i| crate::task_delivery::delivery_queue_item_matches(i, metadata.id))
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

#[tokio::test]
async fn why_checkout_gate_and_permissions() {
    let (_temp, root) = temp_git_repo();
    let mut source = TaskMetadata::new("failed", root.clone(), None, TaskKind::Workflow, 1);
    source.status = TaskStatus::Failed;
    let store = ArtifactStore::create(&root, &source).unwrap();
    crate::checkout_gate::register(&root, &source).unwrap();
    let before = fs::read(store.metadata_path()).unwrap();
    let mut options = TaskOptions::with_step_harness_overrides([(
        "ask".to_owned(),
        StepHarnessOverride {
            approval_policy: Some(ApprovalPolicy::FullAccess),
            codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
            ..Default::default()
        },
    )]);
    options.diagnostic = crate::diagnostic::Origin::workflow(&source);
    let fake = ask_harness(FakeAction::text("# Answer".into()));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);
    let task = runner
        .prepare_start_with_options("ask", workflow_input(&root, "Why?"), 1, options.clone())
        .unwrap();
    let mut m = ArtifactStore::open(&root, task.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(
        crate::checkout_gate::Projection::default()
            .wait(&root, &m)
            .is_none()
    );
    m.graph = None;
    assert!(
        crate::checkout_gate::Projection::default()
            .wait(&root, &m)
            .is_some()
    );
    let result = runner
        .start_prepared_with_options(&root, task.task_id, TaskControl::default(), options)
        .await
        .unwrap();
    assert_eq!(result.status, TaskStatus::Completed);
    assert_eq!(before, fs::read(store.metadata_path()).unwrap());
    let requests = fake.requests();
    assert!(requests[0].diagnostic);
    assert_eq!(
        requests[0].options.codex_sandbox,
        Some(CodexSandboxMode::ReadOnly)
    );
    assert_eq!(
        requests[0].options.approval_policy,
        Some(ApprovalPolicy::Auto)
    );
    assert!(crate::checkout_gate::owns(&root, &source).unwrap());
    crate::checkout_gate::finish(&root, &source, false).unwrap();
    source.status = TaskStatus::Completed;
    store.replace_metadata(&source).unwrap();
    let ask_store = ArtifactStore::open(&root, task.task_id).unwrap();
    let ask = ask_store.read_metadata().unwrap();
    assert!(
        crate::checkout_gate::Projection::default()
            .wait(&root, &ask)
            .is_some()
    );
    assert!(crate::checkout_gate::admit(&ask_store, &ask, &TaskControl::default()).is_err());
}

#[tokio::test]
async fn checkout_gate_stale_ask_projection_preserves_manifest_and_history() {
    use crate::launch_manifest::{
        execute_tui_launch_manifest_with_lock, prepare_triggered_workflow_launch,
        tui_launch_manifest_path, write_tui_launch_manifest,
    };
    let (_temp, root) = temp_git_repo();
    let (pending, manifest) = prepare_triggered_workflow_launch(
        &root,
        "ask",
        workflow_input(&root, "What changed?"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    let path = tui_launch_manifest_path(&pending.task_dir);
    let blocker = TaskMetadata::new("workflow", root.clone(), None, TaskKind::Workflow, 1);
    ArtifactStore::create(&root, &blocker).unwrap();
    let manifest = manifest.with_serial_predecessors([blocker.id]);
    write_tui_launch_manifest(&pending.task_dir, &manifest).unwrap();
    let saved = fs::read(&path).unwrap();
    let store = ArtifactStore::open(&root, pending.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let prerequisites = crate::task_dependencies::EffectivePrerequisites::from_metadata(
        &metadata,
        manifest.serial_predecessors(),
    );
    let mut projection = crate::checkout_gate::Projection::default();
    assert!(
        projection
            .wait_with_prerequisites(&root, &metadata, &prerequisites)
            .is_none()
    );
    crate::checkout_gate::register(&root, &blocker).unwrap();
    assert!(
        projection
            .wait_with_prerequisites(&root, &metadata, &prerequisites)
            .is_none()
    );
    let error = execute_tui_launch_manifest_with_lock(
        root.clone(),
        pending.task_id,
        manifest,
        TaskControl::default(),
        HarnessAdapterMap::new(),
        None,
    )
    .await
    .unwrap_err();
    assert!(error.is::<crate::checkout_gate::Deferred>(), "{error:#}");
    assert_eq!(fs::read(&path).unwrap(), saved);
    let after = store.read_metadata().unwrap();
    assert_eq!(after.status, TaskStatus::Queued);
    assert_eq!(after.runtime_options, metadata.runtime_options);
    assert!(after.step_executions.is_empty());
    let mut refreshed = crate::checkout_gate::Projection::default();
    assert!(
        refreshed
            .wait_with_prerequisites(&root, &after, &prerequisites)
            .unwrap()
            .contains(&blocker.id.to_string())
    );
}

#[tokio::test]
async fn checkout_gate_defers_direct_prerequisite_owner_named_in_wait() {
    let (_temp, target) = temp_git_repo();
    let mut prerequisite = TaskMetadata::new("owner", target.clone(), None, TaskKind::Workflow, 1);
    prerequisite.status = TaskStatus::Completed;
    let unrelated = TaskMetadata::new("unrelated", target.clone(), None, TaskKind::Workflow, 1);
    ArtifactStore::create(&target, &prerequisite)
        .unwrap()
        .write_final_patch("pending change")
        .unwrap();
    ArtifactStore::create(&target, &unrelated).unwrap();
    crate::checkout_gate::register(&target, &prerequisite).unwrap();
    crate::checkout_gate::register(&target, &unrelated).unwrap();

    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("started"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);
    let pending = runner
        .create_pending_with_options(
            "readonly",
            workflow_input(&target, "plan"),
            1,
            TaskOptions::default(),
        )
        .unwrap();
    let store = ArtifactStore::open(&target, pending.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.depends_on = vec![prerequisite.id];
    store.replace_metadata(&metadata).unwrap();
    let metadata = store.read_metadata().unwrap();
    let prerequisites = EffectivePrerequisites::durable(&metadata);
    let wait = crate::checkout_gate::Projection::default()
        .wait_with_prerequisites(&target, &metadata, &prerequisites)
        .expect("prerequisite owner should wait");
    assert!(wait.contains(&prerequisite.id.to_string()), "{wait}");
    assert!(!wait.contains(&unrelated.id.to_string()), "{wait}");

    let _lock = store.acquire_execution_lock().unwrap();
    let error = crate::checkout_gate::admit_with_prerequisites(
        &store,
        &metadata,
        &TaskControl::default(),
        &prerequisites,
    )
    .unwrap_err();
    assert!(error.is::<crate::checkout_gate::Deferred>(), "{error:#}");
    let error_message = format!("{error:#}");
    assert!(
        error_message.contains(&prerequisite.id.to_string()),
        "{error_message}"
    );
    assert!(
        !error_message.contains(&unrelated.id.to_string()),
        "{error_message}"
    );
    assert!(crate::checkout_gate::owns(&target, &prerequisite).unwrap());
    assert!(crate::checkout_gate::owns(&target, &unrelated).unwrap());
    assert!(store.read_metadata().unwrap().step_executions.is_empty());

    crate::checkout_gate::finish(&target, &prerequisite, false).unwrap();
    let mut refreshed = crate::checkout_gate::Projection::default();
    assert_eq!(
        refreshed.wait_with_prerequisites(&target, &metadata, &prerequisites),
        None
    );
    crate::checkout_gate::admit_with_prerequisites(
        &store,
        &metadata,
        &TaskControl::default(),
        &prerequisites,
    )
    .unwrap();
    assert!(crate::checkout_gate::owns(&target, &unrelated).unwrap());
}

#[tokio::test]
async fn checkout_gate_execution_uses_scheduler_supplied_serial_predecessor() {
    use crate::launch_manifest::{
        execute_tui_launch_manifest_with_lock_and_predecessors, prepare_triggered_workflow_launch,
    };
    let (_temp, root) = temp_git_repo();
    let (pending, manifest) = prepare_triggered_workflow_launch(
        &root,
        "ask",
        workflow_input(&root, "Question?"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    let owner = TaskMetadata::new("owner", root.clone(), None, TaskKind::Workflow, 1);
    ArtifactStore::create(&root, &owner).unwrap();
    crate::checkout_gate::register(&root, &owner).unwrap();
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Codex,
        ask_harness(FakeAction::text("# Answer".into())),
    );

    let error = execute_tui_launch_manifest_with_lock_and_predecessors(
        root.clone(),
        pending.task_id,
        manifest.clone(),
        TaskControl::default(),
        adapters.clone(),
        None,
        Some(vec![owner.id]),
    )
    .await
    .unwrap_err();
    assert!(error.is::<crate::checkout_gate::Deferred>(), "{error:#}");
    assert!(crate::checkout_gate::owns(&root, &owner).unwrap());

    let outcome = execute_tui_launch_manifest_with_lock_and_predecessors(
        root.clone(),
        pending.task_id,
        manifest,
        TaskControl::default(),
        adapters,
        None,
        Some(Vec::new()),
    )
    .await
    .unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert!(crate::checkout_gate::owns(&root, &owner).unwrap());
}

#[tokio::test]
async fn checkout_gate_allows_unrelated_start_while_owners_remain() {
    use crate::checkout_gate as gate;
    let (_temp, target) = temp_git_repo();
    let (_other, independent) = temp_git_repo();
    let nested = target.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("started"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);
    let prepare = || {
        let pending = runner
            .create_pending_with_options(
                "readonly",
                workflow_input(&target, "plan"),
                1,
                TaskOptions::default(),
            )
            .unwrap();
        ArtifactStore::open(&target, pending.task_id).unwrap()
    };
    let a = prepare().read_metadata().unwrap();
    let b = prepare().read_metadata().unwrap();
    let c = prepare();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            gate::register(&target, &a).unwrap();
            barrier.wait();
        });
        barrier.wait();
        gate::register(&target, &b).unwrap();
    });
    gate::check_snapshot(&target, &nested).unwrap();
    let candidate = c.read_metadata().unwrap();
    let prerequisites =
        crate::task_dependencies::EffectivePrerequisites::new(candidate.id, &[a.id], &[]);
    assert!(gate::preflight(&target, &candidate, &prerequisites).is_err());
    gate::check_snapshot(&independent, &independent).unwrap();
    gate::check_snapshot(&independent, &nested).unwrap();
    let started = runner
        .start_prepared(&target, c.task_id(), TaskControl::default())
        .await
        .unwrap();
    assert_eq!(started.status, TaskStatus::Completed);
    assert!(gate::owns(&target, &a).unwrap());
    assert!(gate::owns(&target, &b).unwrap());
    gate::stop(&target, a.id).unwrap();
    gate::release_orphan(&target, b.id).unwrap_err();
    gate::stop(&target, b.id).unwrap();
}

#[test]
fn prepare_subtask_group_persists_parent_children_and_ordered_dependencies() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::new());
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);

    let prepared = runner
        .prepare_subtask_group(
            "parent task",
            target.clone(),
            vec![
                SubtaskSpec::new("first child", "readonly", workflow_input(&target, "one")),
                SubtaskSpec::new("second child", "readonly", workflow_input(&target, "two")),
            ],
        )
        .unwrap();

    let parent = ArtifactStore::open(&target, prepared.parent.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(matches!(
        parent.kind,
        TaskKind::SubtaskGroup { ref title } if title == "parent task"
    ));
    let subtasks = parent.subtasks.as_ref().unwrap();
    assert!(!subtasks.parallel);
    assert_eq!(subtasks.children.len(), 2);
    assert_eq!(subtasks.children[0].index, 1);
    assert_eq!(subtasks.children[0].title, "first child");
    assert_eq!(subtasks.children[1].index, 2);
    assert_eq!(subtasks.children[1].title, "second child");

    let first = ArtifactStore::open(&target, prepared.children[0].task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let second = ArtifactStore::open(&target, prepared.children[1].task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(first.depends_on.is_empty());
    assert_eq!(second.depends_on, vec![first.id]);
    assert_eq!(
        first.parent_subtask.as_ref().unwrap().parent_task_id,
        parent.id
    );
    assert_eq!(
        second.parent_subtask.as_ref().unwrap().previous_sibling_id,
        Some(first.id)
    );
    assert_eq!(second.status, TaskStatus::WaitingForDependencies);
}

#[test]
fn prepare_parallel_subtask_group_omits_sibling_dependencies() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::new());
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake);
    let external_dependency = create_run_with_status(&target, "dependency", TaskStatus::Running).id;

    let prepared = runner
        .prepare_parallel_subtask_group(
            "parent task",
            target.clone(),
            vec![
                SubtaskSpec::new("first child", "readonly", workflow_input(&target, "one"))
                    .with_options(TaskOptions::default().with_depends_on([external_dependency])),
                SubtaskSpec::new("second child", "readonly", workflow_input(&target, "two")),
            ],
        )
        .unwrap();

    let parent = ArtifactStore::open(&target, prepared.parent.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(parent.subtasks.as_ref().unwrap().parallel);
    let first = ArtifactStore::open(&target, prepared.children[0].task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let second = ArtifactStore::open(&target, prepared.children[1].task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(first.depends_on, vec![external_dependency]);
    assert!(second.depends_on.is_empty());
    assert!(!first.serial);
    assert!(!second.serial);
    assert_eq!(
        first.parent_subtask.as_ref().unwrap().previous_sibling_id,
        None
    );
    assert_eq!(
        second.parent_subtask.as_ref().unwrap().previous_sibling_id,
        None
    );
    assert_eq!(first.status, TaskStatus::WaitingForDependencies);
    assert_eq!(second.status, TaskStatus::Queued);
}

#[tokio::test]
async fn fix_serial_manifest_after_interrupted_restore_checks_dependencies() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let mut dependency = create_run_with_status(&target, "dependency", TaskStatus::Failed);
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::default()));
    let task = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "test"),
        1,
        TaskOptions::serial().with_depends_on([dependency.id]),
    )?;
    let store = ArtifactStore::open(&target, task.task_id)?;
    let mut m = store.read_metadata()?;
    assert!(fix::restore_manifest(&store, &m, &CancellationToken::new()).is_err());
    let upstream = ArtifactStore::open(&target, dependency.id)?;
    upstream.set_task_status(&mut dependency, TaskStatus::Completed)?;
    let repo = GitRepo::require(&target)?;
    m.step_mut("plan")?.worktree = Some(repo.create_worktree(m.id, TASK_WORKTREE_STEP_ID)?);
    store.replace_metadata(&m)?;
    blocked_worktree::reconcile(&store)?;
    let mut m = store.read_metadata()?;
    m.worktree_recovery.as_mut().unwrap().restore_in_progress = true;
    store.replace_metadata(&m)?;
    let ask = create_blocked_plan_checkpoint(&target);
    fix::recover(
        &runner,
        &ask,
        &store,
        &m,
        &TaskControl::default(),
        &|_| panic!(),
        &|_| {},
    )
    .await?;
    let manifest = crate::launch_manifest::read_tui_launch_manifest(store.root())?;
    assert_eq!(manifest.workflow_options(), m.runtime_options.as_ref());
    assert!(
        !store
            .read_metadata()?
            .worktree_recovery
            .unwrap()
            .restore_in_progress
    );
    Ok(())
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

#[tokio::test]
async fn workflow_lifecycle_refresh_does_not_touch_still_waiting_dependency_resume() {
    let (_temp, target) = temp_git_repo();
    let dependency = create_run_with_status(&target, "dependency", TaskStatus::Running);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(|request| {
            assert_eq!(
                fs::read_to_string(request.cwd.join("README.md"))?,
                "initial\n"
            );
            scripted_json_response(plan_value("## Plan\n- one"))
        })],
    )]));
    let runner = scripted_runner(
        Box::new(SingleStepWorkflow {
            step: read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        adapter,
    );
    let prepared = runner
        .prepare_start_with_options(
            "single",
            workflow_input(&target, "test"),
            1,
            TaskOptions::default().with_depends_on([dependency.id]),
        )
        .unwrap();
    assert_eq!(prepared.status, TaskStatus::WaitingForDependencies);
    let repo = GitRepo::require(&target).unwrap();
    let worktree = repo
        .create_worktree(prepared.task_id, TASK_WORKTREE_STEP_ID)
        .unwrap();
    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .update_step("plan", |step| {
            step.worktree = Some(worktree.clone());
        })
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    fs::write(worktree.join("README.md"), "dirty dependency wait\n").unwrap();
    fs::write(worktree.join("scratch.txt"), "scratch\n").unwrap();

    let run = runner.resume(&target, prepared.task_id);
    tokio::pin!(run);
    tokio::time::sleep(DEPENDENCY_POLL_INTERVAL + Duration::from_millis(100)).await;
    assert_eq!(
        fs::read_to_string(worktree.join("README.md")).unwrap(),
        "dirty dependency wait\n"
    );
    assert!(worktree.join("scratch.txt").exists());

    let dependency_store = ArtifactStore::open(&target, dependency.id).unwrap();
    let mut dependency_metadata = dependency_store.read_metadata().unwrap();
    dependency_store
        .set_task_status(&mut dependency_metadata, TaskStatus::Completed)
        .unwrap();
    let completed = run.await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fs::read_to_string(worktree.join("README.md")).unwrap(),
        "initial\n"
    );
    assert!(!worktree.join("scratch.txt").exists());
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
async fn run_with_dependencies_waits_until_dependency_is_applied() {
    let (_temp, target) = temp_git_repo();
    let dependency = create_run_with_status(&target, "dependency", TaskStatus::Running);
    let dependency_id = dependency.id;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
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
            event_sender: Some(event_tx),
            ..TaskControl::default()
        },
        TaskOptions::default().with_depends_on([dependency_id]),
    );
    tokio::pin!(run);

    let task_id = tokio::select! {
        task_id = wait_for_waiting_dependency_task(&target, dependency_id) => task_id,
        result = &mut run => panic!("run completed before dependency satisfied: {result:?}"),
    };

    let wait_observation =
        tokio::time::sleep(DEPENDENCY_POLL_INTERVAL + Duration::from_millis(100));
    tokio::pin!(wait_observation);
    tokio::select! {
        result = &mut run => panic!("run completed while dependency was still running: {result:?}"),
        _ = &mut wait_observation => {}
    }
    assert!(fake.requests().is_empty());
    let store = ArtifactStore::open(&target, task_id).unwrap();
    let waiting_metadata = store.read_metadata().unwrap();
    assert_eq!(waiting_metadata.status, TaskStatus::WaitingForDependencies);
    assert_eq!(waiting_metadata.depends_on, vec![dependency_id]);
    assert!(
        store.try_acquire_execution_lock().unwrap().is_none(),
        "dependency polling must retain active execution ownership"
    );

    let dependency_store = ArtifactStore::open(&target, dependency_id).unwrap();
    let mut dependency_metadata = dependency_store.read_metadata().unwrap();
    dependency_store
        .set_task_status(&mut dependency_metadata, TaskStatus::Completed)
        .unwrap();

    // Bound the dependency poll independently of the subsequent Git and
    // worktree operations, which can take longer on a busy machine.
    let outcome = match tokio::time::timeout(Duration::from_secs(60), &mut run).await {
        Ok(result) => result,
        Err(_) => {
            assert_ne!(
                store.read_metadata().unwrap().status,
                TaskStatus::WaitingForDependencies,
                "run still waiting after the dependency was applied"
            );
            tokio::time::timeout(Duration::from_secs(120), run)
                .await
                .expect("released workflow should finish")
        }
    }
    .unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.requests().len(), 1);
    assert!(store.try_acquire_execution_lock().unwrap().is_some());
    match event_rx
        .try_recv()
        .expect("started event after dependency applied")
    {
        TaskEvent::Started {
            task_id: started, ..
        } => assert_eq!(started, task_id),
        other => panic!("unexpected first event: {other:?}"),
    }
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
