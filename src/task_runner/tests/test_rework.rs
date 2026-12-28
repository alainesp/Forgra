use super::*;

#[test]
fn automatic_test_rework_budget_allows_three_per_task_and_ignores_manual() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata =
        TaskMetadata::new("test_budget", target.clone(), None, TaskKind::Workflow, 1);
    let graph = WorkflowGraph::new(vec![
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap(),
        Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".into()],
            StepMode::ReadOnly,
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
                "summary": "tests failed",
                "commands": [{
                    "command": ["cargo", "test"],
                    "status_code": 1,
                    "success": false,
                    "stdout": "stdout",
                    "stderr": "stderr"
                }]
            }),
            &json!({"type": "object"}),
        )
        .unwrap();

    store
        .append_test_rework("tests", "implement", "manual", false)
        .unwrap();
    for _ in 0..3 {
        assert!(matches!(
            prepare_task_test_rework(
                &store,
                &mut metadata,
                &graph,
                TaskTestReworkRequest::AutomaticFailure {
                    tests_step: "tests",
                },
            )
            .unwrap(),
            TaskTestReworkOutcome::Applied(_)
        ));
        store
            .append_test_rework("tests", "implement", "manual", false)
            .unwrap();
    }
    assert!(matches!(
        prepare_task_test_rework(
            &store,
            &mut metadata,
            &graph,
            TaskTestReworkRequest::AutomaticFailure {
                tests_step: "tests",
            },
        )
        .unwrap(),
        TaskTestReworkOutcome::AutomaticBudgetExhausted(_)
    ));
    assert_eq!(
        store
            .test_reworks_for_step("tests")
            .unwrap()
            .into_iter()
            .filter(|rework| rework.automatic)
            .count(),
        3
    );
}

#[test]
fn automatic_test_rework_budget_is_task_wide_across_reviews_restarts_and_tests_steps() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new(
        "test_budget_cycle",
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
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap(),
        Step::tool::<RunTestsResult>(
            "second_tests",
            ToolSpec::RunTests { commands: vec![] },
            vec!["implement".into()],
            StepMode::ReadOnly,
        )
        .unwrap(),
        Step::harness::<ReviewResultV3>(
            "review",
            HarnessKind::FakeCodex,
            "workflow.plan_implement_review.review_v3",
            vec!["implement".into(), "tests".into()],
            StepMode::ReadOnly,
            Duration::from_secs(30),
            PermissionPosture::ReadOnly,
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let start_step_attempt = |store: &ArtifactStore, metadata: &mut TaskMetadata, step_id: &str| {
        metadata
            .update_step(step_id, |step| {
                step.attempts += 1;
                step.status = StepStatus::Running;
            })
            .unwrap();
        store
            .write_runtime_metadata_preserving_user_fields(metadata)
            .unwrap();
    };
    let write_failed_tests =
        |store: &ArtifactStore, metadata: &mut TaskMetadata, tests_step: &str| {
            start_step_attempt(store, metadata, tests_step);
            store
                .write_artifact(
                    tests_step,
                    &json!({
                        "passed": false,
                        "summary": "tests failed",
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
        };
    let record_review_rework =
        |store: &ArtifactStore, metadata: &mut TaskMetadata, feedback: &str| {
            start_step_attempt(store, metadata, "review");
            store
                .write_artifact(
                    "review",
                    &json!({"blockers": [{"impact":"high","issue":feedback}]}),
                    &json!({"type": "object"}),
                )
                .unwrap();
            store
                .append_review_rework_with_automatic("review", "implement", feedback, true)
                .unwrap();
        };
    let apply_automatic = |store: &ArtifactStore, metadata: &mut TaskMetadata, tests_step: &str| {
        prepare_task_test_rework(
            store,
            metadata,
            &graph,
            TaskTestReworkRequest::AutomaticFailure { tests_step },
        )
        .unwrap()
    };

    write_failed_tests(&store, &mut metadata, "tests");
    assert!(matches!(
        apply_automatic(&store, &mut metadata, "tests"),
        TaskTestReworkOutcome::Applied(_)
    ));

    // Review reworks and manual test reworks neither reset nor consume the allowance.
    record_review_rework(&store, &mut metadata, "fix");
    store
        .append_test_rework("tests", "implement", "manual", false)
        .unwrap();
    write_failed_tests(&store, &mut metadata, "tests");
    assert!(matches!(
        apply_automatic(&store, &mut metadata, "tests"),
        TaskTestReworkOutcome::Applied(_)
    ));

    // Reopening from disk simulates a restart; the durable history still counts both reworks.
    let store = ArtifactStore::open(&target, task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    write_failed_tests(&store, &mut metadata, "second_tests");
    assert!(matches!(
        apply_automatic(&store, &mut metadata, "second_tests"),
        TaskTestReworkOutcome::Applied(_)
    ));

    // A third review rework and another manual retry cannot replenish or extend the task cap.
    record_review_rework(&store, &mut metadata, "fix 2");
    store
        .append_test_rework("second_tests", "implement", "manual", false)
        .unwrap();
    write_failed_tests(&store, &mut metadata, "tests");
    assert!(matches!(
        apply_automatic(&store, &mut metadata, "tests"),
        TaskTestReworkOutcome::AutomaticBudgetExhausted(_)
    ));
    write_failed_tests(&store, &mut metadata, "second_tests");
    assert!(matches!(
        apply_automatic(&store, &mut metadata, "second_tests"),
        TaskTestReworkOutcome::AutomaticBudgetExhausted(_)
    ));
    assert_eq!(
        store.automatic_test_reworks_with_sequence().unwrap().len(),
        3
    );
}

#[cfg(windows)]
#[tokio::test]
async fn run_tests_closes_windows_descendant_stdio_after_root_exit() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join("stdio-descendant-marker.txt");
    let command = windows_descendant_marker_test_command(
        &target,
        "stdio-descendant-check",
        &marker,
        2500,
        None,
    );
    let commands = vec![command];
    let cancellation_token = CancellationToken::new();

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        run_test_commands(
            &target,
            &commands,
            &cancellation_token,
            &ProjectCommandEnvironment::default(),
            TestRunOptions::workflow(Duration::from_secs(10)),
            |_| Ok(()),
        ),
    )
    .await
    .expect("test command should not wait for a descendant holding inherited stdio")
    .unwrap();

    assert!(result.passed);
    assert!(!marker.exists());
}

#[test]
fn auto_review_reworks_config_and_legacy_options() {
    use crate::harness_config::parse_forgra_config as parse;
    for raw in ["{}", r#"{"review":{}}"#] {
        assert_eq!(parse(raw).unwrap().review.max_auto_reworks.count(), 1);
    }
    for limit in 0..=3 {
        let raw = json!({"review":{"max_auto_reworks":limit}}).to_string();
        assert_eq!(parse(&raw).unwrap().review.max_auto_reworks.count(), limit);
    }
    for bad in [
        "-1", "4", "256", "1.0", "null", "true", "[]", "{}", r#""2""#,
    ] {
        assert!(parse(&format!(r#"{{"review":{{"max_auto_reworks":{bad}}}}}"#)).is_err());
    }
    assert!(parse(r#"{"review":{"max_auto_reworks":0,"max_auto_reworks":1}}"#).is_err());
    let mut saved = serde_json::to_value(TaskOptions::default()).unwrap();
    saved.as_object_mut().unwrap().remove("max_auto_reworks");
    let legacy: TaskOptions = serde_json::from_value(saved).unwrap();
    assert_eq!(legacy.max_auto_reworks.count(), 1);
}
