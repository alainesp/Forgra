use super::*;

#[tokio::test]
async fn difficulty_prepared_images_recheck_changed_review_profile_before_plan() {
    let (_temp, target) = temp_git_repo();
    let source = forgra_root(&target).join("tmp/composer-attachments/test/source.png");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, b"png-bytes").unwrap();
    let mut input = workflow_input(&target, "inspect");
    input.image_attachments.push(HarnessImageAttachment {
        name: "source.png".into(),
        path: source,
        mime_type: "image/png".into(),
        width: 10,
        height: 12,
        size_bytes: 9,
    });
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::text("Inspect the image".into())],
    )]));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let prepared = runner
        .prepare_start_with_options("plan_implement_review", input, 1, TaskOptions::default())
        .unwrap();
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"vision","input_modalities":["text","image"]},
        {"value":"limited","input_modalities":["text"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&target, &catalog).unwrap();
    crate::harness_config::update_role_profile(&target, HarnessRole::ReviewXHigh, |p| {
        p.model = Some("limited".into());
    })
    .unwrap();
    let error = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("review_xhigh: Codex model 'limited'")
    );
    assert!(fake.calls().is_empty());
    crate::harness_config::update_role_profile(&target, HarnessRole::ReviewXHigh, |p| {
        p.model = Some("vision".into());
    })
    .unwrap();
    runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(fake.calls()[0], "plan");
}

#[tokio::test]
async fn difficulty_routing_survives_tests_and_review_repairs() {
    for (model, effort, manual_review, efforts) in [
        (None, None, false, ["low", "low", "medium"]),
        (Some("gpt-6.3-astra"), None, false, ["low", "low", "medium"]),
        (None, Some("low"), false, ["low"; 3]),
        (None, Some("low"), true, ["low"; 3]),
    ] {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_refactor_minimum(
            &target,
            crate::harness_config::RefactorMinimum::Disabled,
        )
        .unwrap();
        crate::harness_config::update_review_effort(
            &target,
            crate::harness_config::ReviewReworkEffort::AlwaysHigher,
        )
        .unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("Edit file".into())]),
            (
                "plan_difficulty".into(),
                vec![FakeAction::json(difficulty_response(
                    "low",
                    "Edit a file. Verify it.",
                ))],
            ),
            (
                "implement".into(),
                vec![
                    implementation_edit("new.txt", "added"),
                    implementation_edit("new.txt", "tests fixed"),
                    implementation_edit("new.txt", "review fixed"),
                ],
            ),
            (
                "review".into(),
                vec![
                    FakeAction::json(json!({"blockers":[{"impact":"high","issue":"Fix new.txt"}]})),
                    FakeAction::json(json!({"blockers":[]})),
                ],
            ),
            (
                "git".into(),
                vec![FakeAction::json(commit_message_value("Apply edits"))],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone())
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        // Isolate classification from threshold-driven follow-up steps.
        crate::harness_config::update_replan_minimum(
            &target,
            crate::harness_config::RefactorMinimum::Disabled,
        )
        .unwrap();
        let options = TaskOptions::with_runtime_overrides(
            [
                (
                    "implement".into(),
                    StepHarnessOverride {
                        model: model.map(str::to_owned),
                        effort: effort.map(str::to_owned),
                        approval_policy: Some(crate::harness_adapters::ApprovalPolicy::Auto),
                        codex_service_tier: Some(
                            crate::harness_adapters::CodexServiceTierOverride::Fast,
                        ),
                        ..Default::default()
                    },
                ),
                (
                    "review".into(),
                    StepHarnessOverride {
                        model: manual_review.then(|| "manual-model".into()),
                        ..Default::default()
                    },
                ),
            ],
            [("tests".into(), vec![flaky_test_command(&target)])],
            [],
        )
        .with_automation(TaskAutomationMode::Automatic);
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
        let implement_manual = model.is_some() || effort.is_some();
        let classify = !implement_manual || !manual_review;
        let mut expected_calls = vec!["plan"];
        if classify {
            expected_calls.push("plan_difficulty");
        }
        expected_calls.extend([
            "implement",
            "rework-1",
            "review",
            "rework-2",
            "review",
            "git",
        ]);
        assert_eq!(fake.calls(), expected_calls);
        let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
        let implement = if model.is_some() || effort.is_some() {
            HarnessRole::ImplementMedium
        } else {
            HarnessRole::ImplementLow
        };
        let metadata = store.read_metadata().unwrap();
        let plan_execution = metadata.latest_step_execution("plan").unwrap();
        if classify {
            assert!(matches!(
                plan_execution.difficulty,
                Some(crate::artifacts::PlanClassification::Scored(_))
            ));
        } else {
            assert!(plan_execution.difficulty.is_none());
            assert_eq!(plan_execution.forecast.len(), 2);
            assert!(
                plan_execution
                    .forecast
                    .iter()
                    .all(|selection| selection.manual)
            );
        }
        let calls: Vec<_> = ["implement", "rework-1", "rework-2"]
            .into_iter()
            .flat_map(|id| {
                assert_eq!(metadata.step(id).unwrap().attempts, 1);
                store.read_harness_invocations(id).unwrap()
            })
            .collect();
        assert_eq!(
            metadata
                .step("rework-1")
                .unwrap()
                .retry_state
                .rework
                .unwrap()
                .trigger,
            crate::artifacts::ReworkTrigger::Tests
        );
        assert_eq!(
            metadata
                .step("rework-2")
                .unwrap()
                .retry_state
                .rework
                .unwrap()
                .trigger,
            crate::artifacts::ReworkTrigger::Review
        );
        assert_eq!(calls.len(), 3);
        for (call, effort) in calls.iter().zip(efforts) {
            assert_eq!(call.role, Some(implement));
            assert_eq!(call.requested_effort.as_deref(), Some(effort));
        }
        let review = if manual_review {
            HarnessRole::ReviewHigh
        } else {
            HarnessRole::ReviewLow
        };
        for call in store.read_harness_invocations("review").unwrap() {
            assert_eq!(call.role, Some(review));
        }
        for call in fake
            .requests()
            .iter()
            .filter(|c| crate::artifacts::configuration_id(&c.step_id) == "implement")
        {
            assert_eq!(
                call.options.approval_policy,
                Some(crate::harness_adapters::ApprovalPolicy::Auto)
            );
            assert_eq!(
                call.options.codex_service_tier,
                Some(crate::harness_adapters::CodexServiceTierOverride::Fast)
            );
        }
    }
}

#[tokio::test]
async fn fix_grouped_noop_implementation_reviews_entire_repair_with_saved_image() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("refactor".into(), vec![empty_implementation()]),
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "implement".into(),
            vec![implementation_edit("README.md", "broken")],
        ),
        (
            "rework-1".into(),
            vec![implementation_edit("README.md", "fixed")],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    let check = write_test_script(
        &target,
        "check-repair",
        "@echo off\r\nfindstr fixed README.md\r\n",
        "grep fixed README.md\n",
    );
    let options = TaskOptions::with_run_test_commands([("tests".into(), vec![check])])
        .with_step_automation_overrides([
            ("plan".into(), StepAutomationMode::Automatic),
            ("implement".into(), StepAutomationMode::Automatic),
            ("tests".into(), StepAutomationMode::Manual),
        ]);
    let spec = SubtaskSpec::new(
        "child",
        "plan_implement_review",
        workflow_input(&target, "request"),
    )
    .with_options(options.clone());
    let group = runner.prepare_subtask_group("parent", target.clone(), vec![spec])?;
    let id = group.children[0].task_id;
    runner
        .start_prepared_with_options(&target, id, TaskControl::default(), options)
        .await?;
    dismiss_plan_approval(&target, id, "tests")?;
    let store = ArtifactStore::open(&target, id)?;
    let mut m = store.read_metadata()?;
    // An edited recovery folder can be clean even after a failed Tests run.
    fs::copy(
        target.join("README.md"),
        m.worktree_recovery
            .as_ref()
            .unwrap()
            .folder
            .join("README.md"),
    )?;
    store.write_final_patch("")?;
    assert!(fix::restore_patch(&store, &m)?.is_empty());
    let image = store.attachments_dir().join("image-01.png");
    fs::create_dir_all(store.attachments_dir())?;
    fs::write(&image, b"image")?;
    m.input
        .as_mut()
        .unwrap()
        .image_attachments
        .push(HarnessImageAttachment {
            name: "image.png".into(),
            path: "attachments/image-01.png".into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            size_bytes: 5,
        });
    store.replace_metadata(&m)?;
    let ask = create_blocked_plan_checkpoint(&target);
    let report = fix_with_live_question(fake.clone(), &ask, &store, &|review| {
        assert!(review.markdown.contains("README.md"));
        assert!(review.markdown.contains("+fixed"));
        review.approve.try_send(()).unwrap();
    })
    .await?;
    assert!(report.contains("Passed"));
    let staged = fake.requests().pop().unwrap().image_attachments.remove(0);
    assert!(staged.path.starts_with(ask.root()));
    assert_eq!(fs::read(staged.path)?, b"image");
    let saved = store.read_metadata()?;
    assert_eq!(saved.active_implementation(), "rework-1");
    assert_eq!(
        saved.parent_subtask.unwrap().parent_task_id,
        group.parent.task_id
    );
    assert_eq!(fs::read(image)?, b"image");
    assert_eq!(
        ArtifactStore::open(&target, group.parent.task_id)?
            .read_metadata()?
            .status,
        TaskStatus::Stopped
    );
    runner.resume(&target, id).await?;
    assert_eq!(store.read_artifact("tests")?["passed"], true);
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_lifecycle_refresh_resolves_replay_conflict_before_resumed_review() {
    check_lifecycle_conflict(false).await;
}

#[tokio::test]
async fn conflict_scope_rejected_review_refresh_cannot_be_skipped() {
    let (_tmp, target, runner, store, _) = scope_refresh_fixture("review", true).await;
    let id = store.task_id();
    reject_plan_approval(&target, id, "review", "").unwrap();
    let blocked = runner.resume(&target, id).await.unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert!(accept_plan_approval(&target, id, "review").is_err());
    let metadata = store.read_metadata().unwrap();
    assert!(latest_execution_was_strict_read_only(
        &metadata,
        metadata.graph.as_ref().unwrap()
    ));
    assert!(metadata.worktree_recovery.is_some());
    assert!(
        !fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("updated")
    );
}

#[tokio::test]
async fn conflict_scope_clarification_never_displays_an_old_review() {
    use crate::artifacts::ConflictReviewDecision::*;

    let (_tmp, _target, _runner, store, _) = scope_refresh_fixture("tests", false).await;
    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        pending_conflict_checkpoint(store.root(), &metadata),
        Some("tests")
    );
    for decision in [Retry, Replay, Approved] {
        metadata
            .step_mut("tests")
            .unwrap()
            .retry_state
            .conflict_review
            .as_mut()
            .unwrap()
            .decision = decision;
        assert_eq!(pending_conflict_checkpoint(store.root(), &metadata), None);
    }
    let mut queued = read_queued_user_question(&store, "tests").unwrap();
    queued.presentation = UserQuestionPresentation::Question;
    store.write_question("tests", &queued).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert!(conflict_scope::pending(&metadata, "tests"));
    assert_eq!(pending_conflict_checkpoint(store.root(), &metadata), None);
    assert!(accept_plan_approval(&metadata.target, metadata.id, "tests").is_err());
}

#[test]
fn render_workflow_review_prompt_uses_plan_and_inspects_worktree_directly() {
    const ACCEPTED_PLAN_SENTINEL: &str = "ACCEPTED_PLAN_SENTINEL";
    const ORIGINAL_GOAL_SENTINEL: &str = "ORIGINAL_GOAL_SENTINEL";
    const IMPLEMENTATION_RESULT_SENTINEL: &str = "IMPLEMENTATION_RESULT_SENTINEL";
    const TESTS_RESULT_SENTINEL: &str = "TESTS_RESULT_SENTINEL";
    const PATCH_SENTINEL: &str = "PATCH_SENTINEL";

    let (_temp, target) = temp_git_repo();
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let implement = mutating_step::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        vec!["plan".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeCodex,
        vec!["plan".into(), "implement".into(), "tests".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowReview);
    let graph = WorkflowGraph::new(vec![
        plan.clone(),
        implement.clone(),
        tests.clone(),
        review.clone(),
    ])
    .unwrap();
    let mut metadata = TaskMetadata::new(
        "single",
        target.clone(),
        Some(WorkflowInput {
            user_prompt: ORIGINAL_GOAL_SENTINEL.into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.steps = vec![
        StepTaskMetadata::pending(&plan),
        StepTaskMetadata::pending(&implement),
        StepTaskMetadata::pending(&tests),
        StepTaskMetadata::pending(&review),
    ];
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "Rejected plan draft")
        .unwrap();
    store
        .append_plan_revision("plan", "plan", "Revise the implementation scope")
        .unwrap();
    store
        .write_markdown_artifact(
            "plan",
            &format!("# Approved Plan\n- {ACCEPTED_PLAN_SENTINEL}"),
        )
        .unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "changed_files": ["README.md"],
                "summary": "implementation complete",
                "validation_summary": IMPLEMENTATION_RESULT_SENTINEL,
                "file_line_stats": null,
                "patch_artifact": null
            }),
            &implement.output_schema,
        )
        .unwrap();
    store
        .write_artifact(
            "tests",
            &json!({
                "passed": true,
                "summary": TESTS_RESULT_SENTINEL,
                "commands": []
            }),
            &tests.output_schema,
        )
        .unwrap();
    store
        .write_final_patch(&format!(
            "diff --git a/README.md b/README.md\n{PATCH_SENTINEL}\n"
        ))
        .unwrap();
    store
        .append_step_user_answer(
            "review",
            "Which review scope?",
            json!({"answer": "Use the accepted plan"}),
        )
        .unwrap();

    store
        .write_artifact("review", &json!({"blockers": []}), &review.output_schema)
        .unwrap();
    store
        .append_step_retry_feedback("review", "Check the revised scope again")
        .unwrap();
    let prompt = render_prompt(&review, &graph, &store).unwrap();

    assert_eq!(
        review.required_artifacts,
        ["plan", "implement", "tests"].map(str::to_owned)
    );
    assert!(prompt.starts_with(
        "## Objective\nInspect the isolated worktree and git diff against the approved plan."
    ));
    assert!(prompt.contains("## Original Plan\n# Approved Plan"));
    assert_eq!(prompt.matches(ACCEPTED_PLAN_SENTINEL).count(), 1);
    assert!(!prompt.contains(ORIGINAL_GOAL_SENTINEL));
    assert!(!prompt.contains(IMPLEMENTATION_RESULT_SENTINEL));
    assert!(!prompt.contains(TESTS_RESULT_SENTINEL));
    assert!(!prompt.contains(PATCH_SENTINEL));
    assert!(prompt.contains("User answers to harness questions"));
    assert!(prompt.contains("Use the accepted plan"));
    assert!(prompt.contains("Check the revised scope again"));
    assert!(!prompt.contains("Rejected plan draft"));
    assert!(prompt.contains("Return exactly one JSON object with a `blockers` array."));
    for instruction in [
        "high for data loss, security exposure, or broken core functionality",
        "medium for a meaningful malfunction with limited consequences",
        "low for a minor concrete defect",
        "Lower impact by one level for clearly rare triggering conditions, including severe cases",
        "Low is the minimum",
        "Unknown frequency alone does not lower impact",
        "failure, triggering conditions, consequences",
        "Exclude stylistic preferences and optional improvements",
    ] {
        assert!(prompt.contains(instruction), "{instruction}");
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn continue_after_failed_review_skips_it_and_reaches_git() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "implementation\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::fail("review harness failed".into())],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Keep skipped review",
            ))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        fake.clone(),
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
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("review")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "review"
    ));
    let review_worktree = store
        .read_metadata()
        .unwrap()
        .step("review")
        .and_then(|step| step.worktree.clone())
        .expect("failed review retained worktree");
    fs::create_dir(review_worktree.join("target-review")).unwrap();
    fs::write(
        review_worktree
            .join("target-review")
            .join("contamination.txt"),
        "partial review output\n",
    )
    .unwrap();

    accept_plan_approval(&target, waiting.task_id, "review").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Skipped);
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "implement", "review", "git"]);
    let prompt = fs::read_to_string(store.prompt_path("git")).unwrap();
    assert!(!prompt.contains("Step skipped; no artifact produced."));
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("implementation"));
    assert!(!patch.contains("target-review"));
}

#[tokio::test]
async fn empty_review_retry_reruns_only_review() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let clean = || FakeAction::json(json!({"blockers": []}));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({"changed_files": [], "summary": "implementation complete", "validation_summary": "not run"}),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "completed work\n".into(),
                )],
            )],
        ),
        ("review".into(), vec![clean(), clean()]),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        fake.clone(),
    );
    let waiting = runner
        .start("review_approval", workflow_input(&target, "test"), 1)
        .await?;
    let store = ArtifactStore::open(&target, waiting.task_id)?;
    let metadata = store.read_metadata()?;
    let checkpoint = ReviewCheckpoint::new(
        &metadata,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    submit_review_rework(
        &target,
        waiting.task_id,
        "review",
        ReviewSubmission {
            model: None,
            checkpoint: &checkpoint,
            effort: None,
            selected_indices: &[],
            feedback: "Check the revised scope again",
        },
    )?;
    let retried = runner.resume(&target, waiting.task_id).await?;
    assert_eq!(retried.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "implement", "review", "review"]);
    let requests = fake.requests();
    assert!(requests[3].prompt.contains("Check the revised scope again"));
    assert_eq!(requests[2].options.effort, requests[3].options.effort);
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn review_manual_block_waits_and_dismiss_blocks_run() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Low).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "needs manual review\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(
                json!({"blockers": [{"impact": "low", "issue": "README.md:1 still describes the blocked behavior."}]}),
            )],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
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
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("review")
            .unwrap()
            .status,
        StepStatus::WaitingForUser
    );
    assert!(store.question_path("review").exists());

    let blocked = dismiss_plan_approval(&target, waiting.task_id, "review").unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
}

#[test]
fn automatic_review_retry_budget_is_per_review_step() {
    let (_temp, target) = temp_utf8_dir();
    let mut metadata =
        TaskMetadata::new("review_budget", target.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(
        WorkflowGraph::new(vec![
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
                .unwrap(),
            read_only_step::<ReviewResultV3>(
                "review_a",
                HarnessKind::FakeAntigravity,
                vec!["implement".into()],
            )
            .unwrap(),
            read_only_step::<ReviewResultV3>(
                "review_b",
                HarnessKind::FakeAntigravity,
                vec!["implement".into()],
            )
            .unwrap(),
        ])
        .unwrap(),
    );
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    for review_step in ["review_a", "review_b"] {
        store
            .write_artifact(
                review_step,
                &json!({"blockers": [{"impact":"high","issue":format!("{review_step} found a blocker")}]}),
                &json!({"type": "object"}),
            )
            .unwrap();
    }

    assert!(automatic_review_rework_budget_available(&store, "implement", "review_a", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_a", "implement", "first", true)
        .unwrap();

    assert!(!automatic_review_rework_budget_available(&store, "implement", "review_a", 1).unwrap());
    assert!(automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_b", "implement", "manual", false)
        .unwrap();
    assert!(automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
    store
        .append_review_rework_with_automatic("review_b", "implement", "second", true)
        .unwrap();
    assert!(!automatic_review_rework_budget_available(&store, "implement", "review_b", 1).unwrap());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn review_automatic_falls_back_to_manual_after_retry_limit() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Low).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "needs review\n".into(),
                    )],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "still blocked\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(
                    json!({"blockers": [{"impact": "low", "issue": "The implementation is still incomplete"}]}),
                ),
                FakeAction::json(
                    json!({"blockers": [{"impact": "low", "issue": "The implementation remains incomplete"}]}),
                ),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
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
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "review", "implement", "review"]
    );
    let requests = fake.requests();
    let repair = &requests[3].prompt;
    assert!(repair.contains("Fix confirmed variants"));
    assert!(!repair.contains("Limit edits to the supplied feedback"));
    assert_eq!(repair.matches("## Rework feedback").count(), 1);
    assert!(repair.ends_with(&requests[1].prompt));
    for index in [1, 2, 4] {
        assert!(!requests[index].prompt.contains("## Review repair"));
    }
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(store.question_path("review").exists());
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("review")
            .unwrap()
            .status,
        StepStatus::WaitingForUser
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_review_blocked_run_waits_for_user_action() {
    resume_review_blocked_run_waits_for_user_action(false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_queued_review_blocked_run_waits_for_user_action() {
    resume_review_blocked_run_waits_for_user_action(true).await;
}

#[test]
fn review_effort_inherited_opencode_survives_resume_and_can_increase() {
    let (_temp, root) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&root);
    let mut meta = store.read_metadata().unwrap();
    let step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(HarnessRole::WorkflowImplement);
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    let config = crate::harness_config::parse_forgra_config(
        r#"{
            "remembered_opencode":{"implement_medium":{"model":"provider/custom","effort":"low"}}
        }"#,
    )
    .unwrap();
    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":"provider/custom","efforts":["low","high"]}
    ]}}}))
    .unwrap();
    let mut options = TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::OpenCode),
            follow_opencode_role: true,
            ..Default::default()
        },
    )]);
    options.review_rework_effort = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    meta.runtime_options = Some(serde_json::from_value(json!(options)).unwrap());
    let context =
        review_effort::ReviewEffortContext::new(&meta, "review", &step, &config, &catalog);
    let decision = context.resolve(&review, &[0], None);
    assert_eq!(decision.model.as_deref(), Some("provider/custom"));
    assert_eq!(decision.baseline.as_deref(), Some("low"));
    assert_eq!(decision.requested.as_deref(), Some("high"));
    assert!(decision.increased);
}

#[test]
fn review_effort_opencode_switch_uses_supported_role_effort() -> Result<()> {
    let (_temp, root) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&root);
    let mut meta = store.read_metadata()?;
    let mut steps = meta.graph.as_ref().unwrap().steps().to_vec();
    steps[0].harness_role = Some(HarnessRole::WorkflowImplement);
    meta.set_test_graph(WorkflowGraph::new(steps)?);
    meta.runtime_options
        .get_or_insert_default()
        .review_rework_effort = crate::harness_config::ReviewReworkEffort::Adaptive;
    let review = serde_json::from_value(json!({"blockers":[
        {"impact":"high","issue":"first"}, {"impact":"high","issue":"second"}
    ]}))?;
    let config = crate::harness_config::parse_forgra_config(
        r#"{"remembered_opencode":{"implement_medium":{"model":"provider/custom","effort":"low"}}}"#,
    )?;
    let cold = review_effort::preview(&meta, "review", config.clone(), Default::default()).unwrap();
    let default = |provider| {
        let choice = cold
            .choices
            .iter()
            .find(|c| c.selection.harness == provider && c.default)
            .unwrap();
        cold.context_for(&meta, &choice.selection).unwrap()
    };
    let neon = default(HarnessKind::Antigravity);
    assert_eq!(neon.base.baseline.as_deref(), Some("High"));
    assert_eq!(
        neon.resolve(&review, &[0, 1], None).requested.as_deref(),
        Some("XHigh")
    );
    let preset = default(HarnessKind::OpenCode);
    assert!(preset.levels.is_empty());
    let decision = preset.resolve(&review, &[0, 1], None);
    assert_eq!(decision.requested.as_deref(), Some("low"));
    preset.validate_decision(&decision)?;

    for discovered in [vec![], vec!["provider/custom"]] {
        let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{
            "models":[{"value":"provider/custom"}, {"value":"provider/other"}],
            "discovered_effort_models":discovered
        }}}))?;
        let preview = review_effort::preview(&meta, "review", config.clone(), catalog).unwrap();
        for choice in preview
            .choices
            .iter()
            .filter(|c| c.selection.harness == HarnessKind::OpenCode)
        {
            let context = preview.context_for(&meta, &choice.selection).unwrap();
            assert_eq!(
                context.base.baseline.as_deref(),
                (choice.default && discovered.is_empty()).then_some("low")
            );
        }
    }
    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":"provider/custom","efforts":["low","high"]},
        {"value":"provider/other","efforts":["high"]}
    ]}}}))?;
    let preview = review_effort::preview(&meta, "review", config, catalog).unwrap();
    let choice = |default| {
        &preview
            .choices
            .iter()
            .find(|c| c.selection.harness == HarnessKind::OpenCode && c.default == default)
            .unwrap()
            .selection
    };
    let context = preview.context_for(&meta, choice(true)).unwrap();
    let decision = context.resolve(&review, &[0, 1], None);
    assert_eq!(decision.model.as_deref(), Some("provider/custom"));
    assert_eq!(decision.baseline.as_deref(), Some("low"));
    assert_eq!(decision.requested.as_deref(), Some("high"));
    assert_eq!(
        preview
            .context_for(&meta, choice(false))
            .unwrap()
            .base
            .baseline,
        None
    );

    let catalog = serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
        {"value":crate::harness_config::DEFAULT_OPENCODE_MODEL,"efforts":["high","max"]}
    ]}}}))?;
    let preview =
        review_effort::preview(&meta, "review", ForgraConfig::default(), catalog).unwrap();
    let default = preview
        .choices
        .iter()
        .find(|c| c.selection.harness == HarnessKind::OpenCode)
        .unwrap();
    let context = preview.context_for(&meta, &default.selection).unwrap();
    assert_eq!(context.base.baseline.as_deref(), Some("high"));
    Ok(())
}

#[test]
fn review_effort_nested_target_uses_root_profile() {
    let (_temp, root) = temp_git_repo();
    let target = root.join("nested");
    fs::create_dir_all(&target).unwrap();
    crate::harness_config::update_role_profile(&root, HarnessRole::WorkflowImplement, |p| {
        p.effort = Some("low".into());
    })
    .unwrap();
    let store = create_blocked_review_checkpoint(&target);
    let meta = store.read_metadata().unwrap();
    let implement = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(HarnessRole::WorkflowImplement);
    let graph = WorkflowGraph::new(vec![implement]).unwrap();
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    let decision =
        review_effort::snapshot(&meta, &graph, "review", "implement", &review, &[0], None).unwrap();
    assert_eq!(decision.baseline.as_deref(), Some("low"));
}

#[test]
fn review_selection_validates_auto_effort_before_resetting_checkpoint() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    meta.step_mut("implement")?.latest_harness_invocation = Some(serde_json::from_value(json!({
        "step_id":"implement", "invocation_index":1, "attempt":1,
        "harness":HarnessKind::Codex, "mode":StepMode::Mutating,
        "status":HarnessInvocationStatus::Completed, "started_at":OffsetDateTime::UNIX_EPOCH,
        "requested_model":"limited", "requested_effort":"high"
    }))?);
    store.replace_metadata(&meta)?;
    crate::harness_catalog::save_tui_model_catalog(
        &target,
        &serde_json::from_value(json!({"harnesses":{"codex":{"models":[
            {"value":"limited","efforts":["low"],"default_effort":"low"}
        ]}}}))?,
    )?;
    let checkpoint = ReviewCheckpoint::new(
        &meta,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    let submit = |effort| {
        submit_review_rework(
            &target,
            meta.id,
            "review",
            ReviewSubmission {
                model: None,
                checkpoint: &checkpoint,
                effort,
                selected_indices: &[0],
                feedback: "",
            },
        )
    };
    for effort in [None, Some("high")] {
        let err = submit(effort).unwrap_err();
        assert!(
            err.to_string().contains("Effort high is unavailable"),
            "{err:#}"
        );
    }
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.status, TaskStatus::Blocked);
    submit(Some("low"))?;
    Ok(())
}

#[test]
fn review_selection_checks_effective_codex_permissions() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    let role = HarnessRole::ImplementMedium;
    let step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone()
        .with_harness_role(role);
    crate::harness_config::update_role_profile(&target, role, |p| {
        p.approval_policy = Some(ApprovalPolicy::FullAccess);
    })?;
    let err = review_effort::submission_context(&mut meta, "review", &step, None).unwrap_err();
    assert!(err.to_string().contains("forgra trust codex"), "{err:#}");
    meta.runtime_options = Some(TaskOptions::with_role_overrides([(
        role,
        crate::harness_config::default_profile_for_role(role),
    )]));
    review_effort::submission_context(&mut meta, "review", &step, None)?;
    Ok(())
}

#[test]
fn review_selection_checks_catalog_and_trust_before_saving_task_override() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let meta = store.read_metadata()?;
    let checkpoint = ReviewCheckpoint::new(
        &meta,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    let submit = |harness, model: &str, effort| {
        submit_review_rework(
            &target,
            meta.id,
            "review",
            ReviewSubmission {
                model: Some(&crate::task_options::RepairModel {
                    harness,
                    model: model.into(),
                }),
                effort,
                checkpoint: &checkpoint,
                selected_indices: &[0],
                feedback: "",
            },
        )
    };
    assert!(submit(HarnessKind::Codex, "unlisted", None).is_err());
    assert!(submit(HarnessKind::Antigravity, "Gemini Argon", Some("XHigh")).is_err());
    let model = crate::harness_config::DEFAULT_OPENCODE_MODEL;
    let err = submit(HarnessKind::OpenCode, model, None).unwrap_err();
    assert!(err.to_string().contains("forgra trust opencode"), "{err:#}");
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.runtime_options, meta.runtime_options);
    crate::opencode_trust::trust_opencode_repository_only(&target)?;
    submit(HarnessKind::OpenCode, model, None)?;
    let saved = store.read_metadata()?;
    assert!(saved.acp_backed);
    let opts = restore_task_options(&saved);
    assert_eq!(opts.repair_models["implement"].model, model);
    let stale = crate::launch_manifest::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    crate::launch_manifest::write_tui_launch_manifest(store.root(), &stale)?;
    let resumed = crate::launch_manifest::resume_tui_launch_manifest(store.root(), opts.clone())?;
    assert_eq!(resumed.workflow_options(), Some(&opts));
    assert_eq!(serde_json::to_value(resumed)?["acp_backed"], true);
    Ok(())
}

#[test]
fn review_selection_requires_valid_skill_pin_before_switching_to_codex() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    meta.runtime_options = Some(TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::Antigravity),
            skill: Some(StepSkillOverride::Skill("source-skill".into())),
            ..Default::default()
        },
    )]));
    store.replace_metadata(&meta)?;
    let checkpoint = ReviewCheckpoint::new(
        &meta,
        "review",
        serde_json::from_value(store.read_artifact("review")?)?,
    )
    .unwrap();
    let submit = || {
        submit_review_rework(
            &target,
            meta.id,
            "review",
            ReviewSubmission {
                model: Some(&crate::task_options::RepairModel {
                    harness: HarnessKind::Codex,
                    model: crate::harness_catalog::codex_fallback_models(None)[0].into(),
                }),
                checkpoint: &checkpoint,
                effort: None,
                selected_indices: &[0],
                feedback: "",
            },
        )
    };
    write_test_skill(&target, "source-skill");
    assert!(submit().unwrap_err().to_string().contains("pinned source"));
    let path = target.join(".agents/skills/source-skill/SKILL.md");
    let pin = PinnedSkillSource::from_skill_file("source-skill".into(), &path)?;
    meta.pinned_skill_sources.insert("implement".into(), pin);
    store.replace_metadata(&meta)?;
    fs::write(&path, "changed")?;
    assert!(submit().unwrap_err().to_string().contains("pinned skill"));
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.runtime_options, meta.runtime_options);
    write_test_skill(&target, "source-skill");
    submit()?;
    Ok(())
}

#[test]
fn review_selection_accepts_all_findings_with_clarification() {
    let (_temp, target) = temp_utf8_dir();
    let store = create_blocked_review_checkpoint(&target);
    let metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.as_ref().unwrap();
    let review = serde_json::from_value(store.read_artifact("review").unwrap()).unwrap();
    submit_review_rework(
        &target,
        metadata.id,
        "review",
        ReviewSubmission {
            model: None,
            effort: None,
            checkpoint: &ReviewCheckpoint::new(&metadata, "review", review).unwrap(),
            selected_indices: &[0],
            feedback: "operator note",
        },
    )
    .unwrap();
    store
        .append_step_user_answer("implement", "Which path?", json!({"answer": "Narrow path"}))
        .unwrap();
    let prompt = render_prompt(graph.step("implement").unwrap(), graph, &store).unwrap();
    assert!(prompt.contains("Fix confirmed variants"));
    assert!(prompt.contains("blocked fixture issue"));
    assert!(prompt.contains("operator note"));
    assert!(prompt.contains("Which path?"));
    assert!(prompt.contains("Narrow path"));
}

#[test]
fn review_selection_rejects_stale_or_empty_requests_and_allows_note_only() {
    let (_temp, target) = temp_utf8_dir();
    let store = create_blocked_review_checkpoint(&target);
    let metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.as_ref().unwrap();
    let step = graph.step("review").unwrap();
    let original = store.read_artifact("review").unwrap();
    let artifact = parse_review_artifact(step, original.clone()).unwrap();
    let current = ReviewCheckpoint::new(&metadata, "review", artifact).unwrap();
    let mut stale = current.clone();
    let submit = |checkpoint, selected_indices, feedback| {
        submit_review_rework(
            &target,
            metadata.id,
            "review",
            ReviewSubmission {
                model: None,
                effort: None,
                checkpoint,
                selected_indices,
                feedback,
            },
        )
    };
    stale.question_path = Some("old".into());
    assert!(submit(&stale, &[0], "").is_err());
    let mut stale = current.clone();
    stale.artifact = parse_review_artifact(
        step,
        json!({"blockers": [{"impact":"high","issue":"different"}]}),
    )
    .unwrap();
    assert!(submit(&stale, &[0], "").is_err());
    assert!(submit(&current, &[0, 0], "").is_err());
    assert!(submit(&current, &[1], "note").is_err());
    assert!(submit(&current, &[], "  ").is_err());
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    submit(&current, &[], "  note only ").unwrap();
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.review, original);
    assert_eq!(record.feedback, "note only");
    assert_eq!(record.selected_indices, Some(vec![]));
    let prompt = render_prompt(graph.step("implement").unwrap(), graph, &store).unwrap();
    assert!(prompt.contains("note only"));
    assert!(prompt.contains("Limit edits to the supplied feedback"));
    assert!(!prompt.contains("Fix confirmed variants"));
    assert!(!prompt.contains("blocked fixture issue"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn review_selection_survives_resume_retry_and_custom_templates() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::High).unwrap();
    let mut implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    implement.retries.process_retries = 1;
    implement.retries.structured_repair_retries = 1;
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        vec!["implement".into()],
    )
    .unwrap()
    .with_automation(StepAutomationMode::Manual);
    let original = json!({"blockers": [
        {"impact": "low", "issue": "selected low"},
        {"impact": "medium", "issue": "unchecked issue"},
        {"impact": "high", "issue": "selected high"}
    ]});
    let fix = |text: &str| {
        FakeAction::json_with_effects(
            json!({"changed_files": [], "summary": "edit", "validation_summary": "checked"}),
            [FakeEffect::write_file("README.md".into(), text.into())],
        )
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "implement".into(),
            vec![
                fix("first"),
                FakeAction::fail("disconnected".into()),
                FakeAction::invalid_json("malformed".into()),
                fix("second"),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(original.clone()),
                FakeAction::json(original.clone()),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(StepsWorkflow {
            steps: vec![implement.clone(), review.clone()],
        }),
        fake.clone(),
    );
    let waiting = runner
        .start("steps", workflow_input(&target, "test"), 1)
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let graph = metadata.graph.clone().unwrap();
    let question = metadata.step("review").unwrap().pending_question.clone();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::High);
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Low).unwrap();
    store
        .append_review_rework("review", "implement", "old history")
        .unwrap();
    let artifact = parse_review_artifact(&review, original.clone()).unwrap();
    submit_review_rework(
        &target,
        waiting.task_id,
        "review",
        ReviewSubmission {
            model: Some(&crate::task_options::RepairModel {
                harness: HarnessKind::Codex,
                model: "gpt-6.2-sol".into(),
            }),
            effort: Some("low"),
            checkpoint: &ReviewCheckpoint::new(&metadata, "review", artifact.clone()).unwrap(),
            selected_indices: &[0, 2],
            feedback: "operator note",
        },
    )
    .unwrap();
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.review, original);
    assert_eq!(record.selected_indices, Some(vec![2, 0]));
    assert_eq!(
        record.feedback,
        "[HIGH] selected high\n[LOW] selected low\noperator note"
    );
    metadata = store.read_metadata().unwrap();
    let set_template = |metadata: &mut TaskMetadata, template: &str| {
        metadata
            .prompt_snapshot
            .as_deref_mut()
            .unwrap()
            .templates
            .get_mut("callsite.task.review_rework")
            .unwrap()
            .template = template.to_owned();
        store.replace_metadata(metadata).unwrap();
        render_prompt(&implement, &graph, &store).unwrap()
    };
    let prepared = metadata.clone();
    let legacy = set_template(
        &mut metadata,
        "{{prompt}}{{#if review_rework_feedback}}\n\n## Rework feedback\n{{review_rework_feedback}}{{/if}}",
    );
    assert!(!legacy.contains("## Review repair"));
    assert!(legacy.ends_with("selected low\noperator note"));
    let omitted = set_template(&mut metadata, "{{prompt}}\nIntentional omission");
    assert!(omitted.ends_with("Intentional omission"));
    assert!(!omitted.contains("selected high"));
    assert!(!omitted.contains("operator note"));
    let template = "{{prompt}}\n{{review_result}}\n{{review_rework_feedback}}\n{{review_history}}";
    let rendered = set_template(&mut metadata, template);
    assert!(rendered.contains("\"impact\": \"high\""));
    assert!(!rendered.contains("unchecked issue"));
    assert!(!rendered.contains("old history"));
    store.replace_metadata(&prepared).unwrap();
    let next = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(next.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        [
            "implement",
            "review",
            "implement",
            "implement",
            "implement",
            "review"
        ]
    );
    let requests = fake.requests();
    for request in &requests[2..=4] {
        assert_eq!(request.options.model.as_deref(), Some("gpt-6.2-sol"));
    }
    assert_eq!(requests[1].options.model, requests[5].options.model);
    assert!(!requests[2].prompt.contains("disconnected"));
    assert!(requests[3].prompt.contains("disconnected"));
    assert_eq!(requests[4].options.effort.as_deref(), Some("low"));
    for request in &requests[2..4] {
        assert_eq!(request.options.effort.as_deref(), Some("low"));
        assert!(
            request
                .prompt
                .contains("Limit edits to the supplied feedback")
        );
        assert_eq!(request.prompt.matches("## Rework feedback").count(), 1);
        assert!(
            request
                .prompt
                .contains("[HIGH] selected high\n\n[LOW] selected low\noperator note")
        );
        assert!(!request.prompt.contains("unchecked issue"));
        assert!(!request.prompt.contains("old history"));
    }
    let mut current = store.read_metadata().unwrap();
    for attempt in 2..=4 {
        let exec = current.step_execution("implement", attempt).unwrap();
        assert_eq!(exec.review_effort.as_deref(), record.effort.as_ref());
    }
    // Legacy executions only retained a step-wide latest invocation.
    for exec in &mut current.step_executions {
        if exec.step_id == "implement" && exec.attempt == 1 {
            exec.invocation = None;
        }
    }
    let next = review_effort::snapshot(
        &current,
        &graph,
        "review",
        "implement",
        &artifact,
        &[2],
        None,
    )
    .unwrap();
    assert_eq!(next.requested.as_deref(), Some("low"));
    assert_eq!(review_minimum(&current), ReviewMinimum::High);
    assert_ne!(current.step("review").unwrap().pending_question, question);
    assert_eq!(store.read_artifact("review").unwrap(), original);
}

#[test]
fn review_prompt_spaces_only_the_boundaries_between_findings() {
    let review: ReviewResultV3 = serde_json::from_value(json!({"blockers": [
        {"impact": "low", "issue": "Third."},
        {"impact": "high", "issue": "First.\n  Details."},
        {"impact": "medium", "issue": "Second."}
    ]}))
    .unwrap();
    let expected = "[HIGH] First.\n  Details.\n\n[MEDIUM] Second.\n\n[LOW] Third.";
    let automatic = review_rework_feedback(&review);
    assert_eq!(compact_review_feedback(&review, &automatic), expected);
    assert_eq!(
        compact_review_feedback(&review, "> Second.\nOperator note\n\nMore."),
        format!("{expected}\nOperator note\n\nMore.")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn readonly_review_mutation_stops_before_git_patch_or_queue() {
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
                fs::write(request.cwd.join("README.md"), "implemented\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("review-mutated.txt"), "changed\n")?;
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Apply implementation"))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter.clone(),
    );

    let outcome = runner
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

    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(adapter.calls(), ["plan", "implement", "review"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Failed);
    assert!(review.warnings.is_empty());
    assert_read_only_violation_path(
        &store,
        &metadata,
        "review",
        1,
        "created",
        "review-mutated.txt",
    );
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(!patch.contains("review-mutated.txt"));
    assert!(
        QueueStore::new(target.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn readonly_review_override_completes_and_queue_inherits_warning() {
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
                fs::write(request.cwd.join("README.md"), "implemented\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("review-mutated.txt"), "changed\n")?;
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Apply implementation"))
            })],
        ),
    ]));
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        vec!["plan".into(), "implement".into(), "tests".into()],
    )
    .unwrap()
    .with_automation(StepAutomationMode::Automatic)
    .with_allow_read_only_mutations(true);
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: vec![
                read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
                mutating_step::<ImplementationResult>(
                    "implement",
                    HarnessKind::FakeCodex,
                    vec!["plan".into()],
                )
                .unwrap(),
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    vec!["implement".into()],
                    StepMode::ReadOnly,
                )
                .unwrap(),
                review,
                git_tool_step_with_retries().unwrap(),
            ],
        }),
        adapter.clone(),
    );

    let outcome = runner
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

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan", "implement", "review", "git"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("review").unwrap().warnings.len(), 1);
    assert_read_only_warning_path(
        &store,
        &metadata,
        "review",
        1,
        "created",
        "review-mutated.txt",
    );
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("review-mutated.txt"));
    let items = QueueStore::new(target.clone()).list_items().unwrap();
    let apply = items
        .iter()
        .find(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { .. }))
        .expect("task apply item");
    assert_eq!(
        apply.warnings,
        metadata.step("review").unwrap().warnings,
        "task apply item should inherit explicit override warnings"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn blocking_review_saves_and_releases_implementation_worktree() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Low).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }),
                [FakeEffect::write_file(
                    "README.md".into(),
                    "needs review\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(
                json!({"blockers": [{"impact": "low", "issue": "README.md:1 still describes the blocked behavior."}]}),
            )],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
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
    let blocked = dismiss_plan_approval(&target, waiting.task_id, "review").unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    let metadata = ArtifactStore::open(&target, waiting.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(metadata.step("implement").unwrap().worktree.is_none());
    let folder = metadata.worktree_recovery.unwrap().folder;
    assert!(folder.join("README.md").is_file());
}

#[test]
fn review_minimum_queued_launch_uses_target_repository() {
    let (_workspace, base) = temp_git_repo();
    let (_repo, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&base, ReviewMinimum::Low).unwrap();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::High).unwrap();
    crate::harness_config::update_subtasks_minimum(
        &base,
        crate::harness_config::RefactorMinimum::Low,
    )
    .unwrap();
    crate::harness_config::update_subtasks_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Medium,
    )
    .unwrap();
    let mode = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    crate::harness_config::update_review_effort(&target, mode).unwrap();
    use crate::harness_config::{AutoReviewReworks, update_auto_review_reworks};
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[3]).unwrap();
    let (task, manifest) = crate::launch_manifest::prepare_triggered_workflow_launch(
        &base,
        "plan_implement_review",
        workflow_input(&target, "review changes"),
        1,
        TaskOptions::default(),
    )
    .unwrap();
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[0]).unwrap();
    crate::harness_config::update_subtasks_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )
    .unwrap();
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .max_auto_reworks
            .count(),
        3
    );
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        crate::harness_config::RefactorMinimum::Medium
    );
    let persisted = crate::launch_manifest::read_tui_launch_manifest(&task.task_dir).unwrap();
    assert_eq!(
        persisted.workflow_options().unwrap().subtasks_minimum,
        crate::harness_config::RefactorMinimum::Medium
    );
    let manifest = manifest.with_prepared_minimum(&base, task.task_id).unwrap();
    assert_eq!(
        manifest.workflow_options().unwrap().subtasks_minimum,
        crate::harness_config::RefactorMinimum::Medium
    );
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .max_auto_reworks
            .count(),
        3
    );
    assert_eq!(
        manifest.workflow_options().unwrap().review_rework_effort,
        mode
    );
    assert_eq!(
        manifest.workflow_options().unwrap().review_minimum,
        ReviewMinimum::High
    );
    let store = ArtifactStore::open(&base, task.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::High);
    assert_eq!(
        metadata.runtime_options.unwrap().subtasks_minimum,
        crate::harness_config::RefactorMinimum::Medium
    );
}

#[test]
fn subtasks_minimum_prepared_value_freezes_against_preference_changes() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_subtasks_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Medium,
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([]));
    let runner = fake_builtin_runner(fake);
    let mut conflicting = TaskOptions::default();
    conflicting.subtasks_minimum = crate::harness_config::RefactorMinimum::Low;
    let first = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "first"),
            1,
            conflicting,
        )
        .unwrap();
    let saved = |id| {
        ArtifactStore::open(&target, id)
            .unwrap()
            .read_metadata()
            .unwrap()
            .runtime_options
            .unwrap()
            .subtasks_minimum
    };
    assert_eq!(
        saved(first.task_id),
        crate::harness_config::RefactorMinimum::Medium
    );
    crate::harness_config::update_subtasks_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )
    .unwrap();
    let second = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "second"),
            1,
            TaskOptions::default(),
        )
        .unwrap();
    assert_eq!(
        saved(second.task_id),
        crate::harness_config::RefactorMinimum::Disabled
    );
    assert_eq!(
        saved(first.task_id),
        crate::harness_config::RefactorMinimum::Medium
    );
}

#[tokio::test]
async fn disabled_review_skips_to_git_in_manual_and_automatic_modes() {
    for review_automation in [StepAutomationMode::Manual, StepAutomationMode::Automatic] {
        let (_temp, target) = temp_git_repo();
        crate::harness_config::update_review_minimum(&target, ReviewMinimum::Disabled).unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions(
            disabled_review_fake_actions(),
        ));
        let runner = fake_builtin_runner(fake.clone())
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        let options = disabled_review_test_options(review_automation);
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
        assert_eq!(outcome.status, TaskStatus::Completed);
        assert_eq!(
            fake.calls(),
            ["plan", "plan_difficulty", "implement", "git"]
        );
        assert!(
            fake.requests()
                .iter()
                .all(|request| request.step_id != "review")
        );
        let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
        let metadata = store.read_metadata().unwrap();
        assert_eq!(review_minimum(&metadata), ReviewMinimum::Disabled);
        let review = metadata.step("review").unwrap();
        assert_eq!(review.status, StepStatus::Skipped);
        assert_eq!(review.attempts, 0);
        assert!(review.artifact.is_none());
        assert!(review.started_at.is_none());
        assert!(review.completed_at.is_none());
        assert_eq!(review.usage, StepUsageMetrics::default());
        assert!(
            metadata
                .step_executions
                .iter()
                .all(|execution| execution.step_id != "review")
        );
        assert!(!store.question_path("review").exists());
        assert!(store.latest_review_rework("implement").unwrap().is_none());
        assert_eq!(
            metadata.step("tests").unwrap().status,
            StepStatus::Completed
        );
        assert_eq!(metadata.step("git").unwrap().status, StepStatus::Completed);
        let plan = metadata.latest_step_execution("plan").unwrap();
        let forecast = plan
            .forecast
            .iter()
            .find(|selection| selection.step == "review")
            .expect("disabled review forecast");
        assert!(forecast.disabled);
        assert!(forecast.role.is_none());
        assert!(forecast.model.is_none());
        assert!(forecast.effort.is_none());
    }
}

#[tokio::test]
async fn disabled_review_skips_after_manual_tests_approval_and_saved_restart() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Disabled).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions(
        disabled_review_fake_actions(),
    ));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let options = TaskOptions::default().with_step_automation_overrides([
        ("plan".to_owned(), StepAutomationMode::Automatic),
        ("implement".to_owned(), StepAutomationMode::Automatic),
        ("tests".to_owned(), StepAutomationMode::Manual),
        ("review".to_owned(), StepAutomationMode::Automatic),
    ]);
    let waiting = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert_eq!(
        store.read_metadata().unwrap().step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert!(!fake.calls().iter().any(|call| call == "review"));

    crate::harness_config::update_review_minimum(&target, ReviewMinimum::High).unwrap();
    accept_plan_approval(&target, waiting.task_id, "tests").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["plan", "plan_difficulty", "implement", "git"]
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::Disabled);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Skipped);
    assert_eq!(metadata.step("review").unwrap().attempts, 0);
    assert_eq!(
        metadata.step("tests").unwrap().status,
        StepStatus::Completed
    );
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Completed);
}

#[tokio::test]
async fn disabled_review_skips_after_automatic_failed_test_recovery() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Disabled).unwrap();
    let mut actions = disabled_review_fake_actions();
    let implement = actions
        .iter_mut()
        .find(|(step, _)| step == "implement")
        .unwrap();
    implement
        .1
        .push(implementation_edit("README.md", "fixed\n"));
    let fake = Arc::new(FakeHarnessAdapter::with_actions(actions));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let options = TaskOptions::with_run_test_commands([(
        "tests".to_owned(),
        vec![flaky_test_command(&target)],
    )])
    .with_step_automation_overrides([
        ("plan".to_owned(), StepAutomationMode::Automatic),
        ("implement".to_owned(), StepAutomationMode::Automatic),
        ("review".to_owned(), StepAutomationMode::Automatic),
    ])
    .with_automation(TaskAutomationMode::Automatic);
    let completed = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["plan", "plan_difficulty", "implement", "rework-1", "git"]
    );
    assert!(
        fake.requests()
            .iter()
            .all(|request| request.step_id != "review")
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Skipped);
    assert_eq!(review.attempts, 0);
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 1);
    assert!(reworks[0].automatic);
}

#[tokio::test]
async fn disabled_review_rejects_explicit_retry_without_state_changes() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Disabled).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions(
        disabled_review_fake_actions(),
    ));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let completed = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            disabled_review_test_options(StepAutomationMode::Automatic),
        )
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let before = serde_json::to_value(store.read_metadata().unwrap()).unwrap();
    let calls = fake.calls();
    let error = runner
        .retry_step(&target, completed.task_id, "review")
        .await
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("disabled") && message.contains("Review"),
        "{message}"
    );
    assert_eq!(
        serde_json::to_value(store.read_metadata().unwrap()).unwrap(),
        before
    );
    assert_eq!(fake.calls(), calls);
}

#[tokio::test]
async fn disabled_review_snapshots_for_prepared_tasks_and_skips_review_skill_resolution() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::Disabled).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions(
        disabled_review_fake_actions(),
    ));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let options = TaskOptions::with_step_harness_overrides([(
        "review".to_owned(),
        StepHarnessOverride {
            skill: Some(StepSkillOverride::Skill("missing-review-skill".into())),
            ..Default::default()
        },
    )])
    .with_step_automation_overrides([
        ("plan".to_owned(), StepAutomationMode::Automatic),
        ("implement".to_owned(), StepAutomationMode::Automatic),
        ("review".to_owned(), StepAutomationMode::Automatic),
    ]);
    let prepared = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "queued disabled review"),
            1,
            options,
        )
        .unwrap();
    crate::harness_config::update_review_minimum(&target, ReviewMinimum::High).unwrap();
    let completed = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert!(
        fake.requests()
            .iter()
            .all(|request| request.step_id != "review")
    );
    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::Disabled);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Skipped);

    let (_other_temp, other) = temp_git_repo();
    crate::harness_config::update_review_minimum(&other, ReviewMinimum::High).unwrap();
    let mut enabled_actions = disabled_review_fake_actions();
    enabled_actions
        .iter_mut()
        .find(|(step, _)| step == "review")
        .unwrap()
        .1 = vec![FakeAction::json(json!({"blockers": []}))];
    let fake = Arc::new(FakeHarnessAdapter::with_actions(enabled_actions));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let prepared = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&other, "queued enabled review"),
            1,
            disabled_review_test_options(StepAutomationMode::Automatic),
        )
        .unwrap();
    crate::harness_config::update_review_minimum(&other, ReviewMinimum::Disabled).unwrap();
    let completed = runner
        .start_prepared(&other, prepared.task_id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["plan", "plan_difficulty", "implement", "review", "git"]
    );
    let metadata = ArtifactStore::open(&other, prepared.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(review_minimum(&metadata), ReviewMinimum::High);
    assert_eq!(
        metadata.step("review").unwrap().status,
        StepStatus::Completed
    );
}

#[test]
fn review_minimum_matrix_and_legacy_options() {
    use ReviewImpact::*;
    for (minimum, expected) in [
        (ReviewMinimum::Low, [true, true, true]),
        (ReviewMinimum::Medium, [false, true, true]),
        (ReviewMinimum::High, [false, false, true]),
        (ReviewMinimum::Disabled, [false, false, false]),
    ] {
        for (impact, blocks) in [Low, Medium, High].into_iter().zip(expected) {
            assert_eq!(impact.qualifies(minimum), blocks);
        }
    }
    let mut saved = serde_json::to_value(TaskOptions::default()).unwrap();
    assert_eq!(saved["review_minimum"], "medium");
    saved.as_object_mut().unwrap().remove("review_minimum");
    assert_eq!(
        serde_json::from_value::<TaskOptions>(saved)
            .unwrap()
            .review_minimum,
        ReviewMinimum::Low
    );
    assert_eq!(
        serde_json::to_value(ReviewMinimum::Disabled).unwrap(),
        json!("disabled")
    );
    assert_eq!(
        serde_json::from_value::<ReviewMinimum>(json!("disabled")).unwrap(),
        ReviewMinimum::Disabled
    );
    assert!(
        serde_json::from_value::<ReviewImpact>(json!("disabled")).is_err(),
        "Disabled must not be a finding impact"
    );
    assert!(
        serde_json::from_value::<ReviewResultV3>(json!({
            "blockers": [{"impact": "disabled", "issue": "not a valid finding"}]
        }))
        .is_err()
    );
    for invalid in [
        json!(["high"]),
        json!({"minimum_impact":{"high":null}}),
        json!({"rework_effort":"Adaptive"}),
        json!({"rework_effort":null}),
        json!({"rework_effort":{"adaptive":null}}),
        json!({"minimum_impact":"High"}),
        json!({"minimum_impact":null}),
        json!({"extra":true}),
    ] {
        assert!(
            crate::harness_config::parse_forgra_config(&json!({"review":invalid}).to_string())
                .is_err()
        );
    }
    assert!(
        crate::harness_config::parse_forgra_config(
            r#"{"review":{"minimum_impact":"low","minimum_impact":"high"}}"#
        )
        .is_err()
    );
    assert_eq!(
        crate::harness_config::parse_forgra_config(r#"{"review":{"minimum_impact":"disabled"}}"#)
            .unwrap()
            .review
            .minimum_impact,
        ReviewMinimum::Disabled
    );
}

#[test]
fn review_minimum_checkpoint_decisions_use_saved_options() {
    let (_temp, target) = temp_git_repo();
    for action in ["accept", "reject", "note", "override"] {
        let store = create_blocked_review_checkpoint(&target);
        let mut metadata = store.read_metadata().unwrap();
        metadata.runtime_options = Some(TaskOptions::default());
        store.replace_metadata(&metadata).unwrap();
        let mut original = json!({"blockers":[{"impact":"low","issue":"optional"}]});
        if matches!(action, "reject" | "override") {
            original["blockers"]
                .as_array_mut()
                .unwrap()
                .push(json!({"impact":"medium","issue":"required"}));
        }
        store
            .write_artifact("review", &original, &json!({"type":"object"}))
            .unwrap();
        let id = metadata.id;
        match action {
            "accept" => {
                accept_plan_approval(&target, id, "review").unwrap();
            }
            "override" => {
                override_blocking_review_approval(&target, id, "review").unwrap();
                let warnings = store
                    .read_metadata()
                    .unwrap()
                    .step("review")
                    .unwrap()
                    .warnings
                    .join(" ");
                assert!(warnings.contains("required") && !warnings.contains("optional"));
            }
            _ => {
                if action == "note" {
                    assert!(reject_plan_approval(&target, id, "review", "  ").is_err());
                }
                reject_plan_approval(&target, id, "review", "operator note").unwrap();
                let record = store.latest_review_rework("implement").unwrap().unwrap();
                assert_eq!(record.review, original);
                assert_eq!(record.feedback.contains("required"), action == "reject");
                assert!(!record.feedback.contains("optional"));
                assert!(record.feedback.ends_with("operator note"));
            }
        }
    }
}

#[test]
fn gate_uses_blockers_for_current_reviews() {
    let step =
        read_only_step::<ReviewResultV3>("review", HarnessKind::FakeCodex, Vec::new()).unwrap();
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"blockers": []})).unwrap()
    );
    assert!(
        !gate_artifact_passed(
            ReviewMinimum::Low,
            Some(&step),
            json!({"blockers": [{"impact":"high","issue":"Unhandled empty input"}]})
        )
        .unwrap()
    );
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"verdict": "pass"})).is_err()
    );
}

#[test]
fn review_contract_v3_requires_ratings_and_distinct_issues() {
    let step = read_only_step::<ReviewResultV3>("review", HarnessKind::FakeCodex, vec![]).unwrap();
    let validate = |value: Value| {
        validate_json(&value, &step.output_schema)?;
        parse_review_artifact(&step, value)
    };
    assert!(
        !validate(json!({"blockers": []}))
            .unwrap()
            .is_blocking(ReviewMinimum::Low)
    );
    assert!(
        gate_artifact_passed(ReviewMinimum::Low, Some(&step), json!({"blockers": []})).unwrap()
    );
    for impact in ["high", "medium", "low"] {
        let value = json!({"blockers": [{"impact": impact, "issue": "Failure"}]});
        assert!(
            validate(value.clone())
                .unwrap()
                .is_blocking(ReviewMinimum::Low)
        );
        assert!(!gate_artifact_passed(ReviewMinimum::Low, Some(&step), value).unwrap());
    }
    let mut limit: Vec<_> = (1..=20)
        .map(|i| json!({"impact": "low", "issue": format!("Failure {i}")}))
        .collect();
    validate(json!({"blockers": limit})).unwrap();
    limit.push(json!({"impact": "high", "issue": "Failure 21"}));
    for invalid in [
        json!({"blockers": limit}),
        json!({"blockers": ["plain text"]}),
        json!({"blockers": [{"issue": "Failure"}]}),
        json!({"blockers": [{"impact": "HIGH", "issue": "Failure"}]}),
        json!({"blockers": [{"impact": "info", "issue": "Failure"}]}),
        json!({"blockers": [{"impact": "low", "issue": "  "}]}),
        json!({"blockers": [
            {"impact": "low", "issue": "One issue"},
            {"impact": "high", "issue": " ONE  issue "}
        ]}),
    ] {
        assert!(validate(invalid.clone()).is_err(), "{invalid}");
    }
}
