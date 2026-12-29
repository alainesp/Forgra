use super::*;

#[test]
fn task_display_name_prefers_checkpoint_plan_over_plan_role_utility_markdown() {
    let (_temp, root) = temp_root();
    let utility_step = Step::harness_markdown(
        "ask",
        HarnessKind::FakeCodex,
        "ask",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan)
    .without_checkpoint();
    let plan_step = Step::harness_markdown(
        "plan",
        HarnessKind::FakeCodex,
        "plan",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan);
    let graph = WorkflowGraph::new(vec![utility_step, plan_step]).unwrap();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    record_test_step_executions(&mut metadata);
    for step in &mut metadata.steps {
        step.status = StepStatus::Completed;
        step.artifact = Some(format!("artifacts/{}.md", step.id));
    }
    metadata.set_test_graph(graph);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("ask", "# Utility Answer Title\n")
        .unwrap();
    store
        .write_markdown_artifact("plan", "Checkpoint plan title\n")
        .unwrap();
    let metadata = store.read_metadata().unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    assert_eq!(task_display_name(&run), "Checkpoint plan title");
}

#[test]
fn task_display_name_truncates_long_prompt_plan_and_commit_titles() {
    let (_temp, root) = temp_root();
    let prompt_tail = "hidden prompt tail used for palette matching";
    let prompt_run = dashboard_recent_task(
        &root,
        &format!(
            "Implement a very long prompt-derived workflow title that exceeds sixty columns {prompt_tail}"
        ),
        TaskStatus::Completed,
    );

    assert_truncated_task_title(&prompt_run, prompt_tail);

    let mut plan_metadata = TaskMetadata::new(
        "plan-run",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    plan_metadata.status = TaskStatus::Completed;
    plan_metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/plan.md".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    plan_metadata.set_test_graph(plan_approval_test_graph());
    record_test_step_executions(&mut plan_metadata);
    let plan_store = ArtifactStore::create(&root, &plan_metadata).unwrap();
    let plan_tail = "hidden plan tail used for palette matching";
    plan_store
        .write_markdown_artifact(
            "plan",
            &format!(
                "Implement a very long plan-derived workflow title that exceeds sixty columns {plan_tail}"
            ),
        )
        .unwrap();
    let plan_metadata = plan_store.read_metadata().unwrap();
    let plan_run = RecentTask {
        metadata: plan_metadata,
        task_dir: plan_store.root().to_path_buf(),
    };

    assert_truncated_task_title(&plan_run, plan_tail);

    let mut commit_metadata = TaskMetadata::new(
        "commit-run",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "fallback prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    commit_metadata.status = TaskStatus::Completed;
    commit_metadata.steps = vec![StepTaskMetadata {
        id: "git".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/git.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    commit_metadata.set_test_graph(task_title_test_graph(&root));
    record_test_step_executions(&mut commit_metadata);
    let commit_store = ArtifactStore::create(&root, &commit_metadata).unwrap();
    let commit_tail = "hidden commit tail used for palette matching";
    commit_store
        .write_artifact(
            "git",
            &serde_json::json!({
                "subject": format!(
                    "Implement a very long commit-derived workflow title that exceeds sixty columns {commit_tail}"
                ),
                "body": null
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    let commit_metadata = commit_store.read_metadata().unwrap();
    let commit_run = RecentTask {
        metadata: commit_metadata,
        task_dir: commit_store.root().to_path_buf(),
    };

    assert_truncated_task_title(&commit_run, commit_tail);
}

#[test]
fn task_display_name_sanitizes_prompt_plan_and_commit_titles() {
    let (_temp, root) = temp_root();
    let prompt_run = dashboard_recent_task(
        &root,
        "Fix \x1b[1;40Hdashboard\x1b[?2004h cards",
        TaskStatus::Completed,
    );

    let (mut plan_run, _) = single_artifact_recent_task(
        &root,
        "plan",
        "artifacts/plan.md",
        "Plan \x1b[1;40HTitle^[[2K\n",
    );
    let (mut commit_run, _) = single_artifact_recent_task(
        &root,
        "git",
        "artifacts/git.json",
        "{\"subject\":\"Commit \\u001b[1;40HTitle\\u001b[?2004h\",\"body\":null}\n",
    );

    let graph = task_title_test_graph(&root);
    plan_run.metadata.set_test_graph(graph.clone());
    commit_run.metadata.set_test_graph(graph);

    for (name, expected) in [
        (task_display_name(&prompt_run), "Fix dashboard cards"),
        (task_display_name(&plan_run), "Plan Title"),
        (task_display_name(&commit_run), "Commit Title"),
    ] {
        assert_eq!(name, expected);
        assert!(!name.contains('\x1b'), "{name:?}");
        assert!(!name.contains("40H"), "{name:?}");
        assert!(!name.contains("?2004h"), "{name:?}");
        assert!(!name.contains("2K"), "{name:?}");
    }
}

#[test]
fn task_step_executor_label_uses_graph_step_kind_over_legacy_harness_metadata() {
    let (_temp, root) = temp_root();
    let tests = reworkable_tests_blocked_task(&root);

    assert_eq!(
        task_step_executor_label(&tests, tests.metadata.step("implement").unwrap()),
        "fake-codex"
    );
    assert_eq!(
        task_step_executor_label(&tests, tests.metadata.step("tests").unwrap()),
        "Tool"
    );

    use crate::workflows::types::{GateResult, Step};
    let ask = Step::ask_user::<GateResult>("confirm", "Continue?", Vec::new()).unwrap();
    let graph = WorkflowGraph::new(vec![ask]).unwrap();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(graph);
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::Codex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let ask_run = RecentTask {
        task_dir: root,
        metadata,
    };

    assert_eq!(
        task_step_executor_label(&ask_run, ask_run.metadata.step("confirm").unwrap()),
        "User input"
    );
}

#[test]
fn task_display_name_uses_prompt_plan_then_commit_priority() {
    assert_eq!(
        composed_task_display_name("Implement dashboard cards", None, None),
        "Implement dashboard cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            None,
        ),
        "Dashboard Task Cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            Some("Render dashboard task cards"),
        ),
        "Render dashboard task cards"
    );
    assert_eq!(
        composed_task_display_name(
            "Implement dashboard cards",
            Some("Dashboard Task Cards"),
            Some("\x1b[1;40H"),
        ),
        "untitled"
    );
}

#[test]
fn retired_subtask_planner_is_rejected_without_changing_the_record() {
    let (_temp, root) = temp_git_root();
    let (id, dir) = write_completed_markdown_result_task(&root, "ask", "ask", "Question", "Answer");
    let path = dir.join("task.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["workflow_id"] = json!("__subtask_planner");
    let bytes = serde_json::to_vec(&record).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(ArtifactStore::open(&root, id).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn activity_rail_slots_preserve_compact_placement() {
    assert_eq!(activity_rail_slots(0), []);
    assert_eq!(activity_rail_slots(1), [(0, ActivityRailItem::Explorer)]);
    assert_eq!(
        activity_rail_slots(2),
        [(0, ActivityRailItem::Explorer), (1, ActivityRailItem::Git)]
    );
    assert_eq!(
        activity_rail_slots(3),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
        ]
    );
    assert_eq!(
        activity_rail_slots(4),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
        ]
    );
    assert_eq!(
        activity_rail_slots(6),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
            (4, ActivityRailItem::Charts),
        ]
    );
    assert_eq!(
        activity_rail_slots(7),
        [
            (0, ActivityRailItem::Explorer),
            (1, ActivityRailItem::Git),
            (2, ActivityRailItem::Backlog),
            (3, ActivityRailItem::ArchivedTasks),
            (4, ActivityRailItem::Charts),
            (5, ActivityRailItem::Settings),
        ]
    );
}
