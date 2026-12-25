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
async fn step_execution_records_append_for_process_retry() {
    let (_temp, target) = temp_git_repo();
    let mut step =
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    step.retries.process_retries = 1;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail("temporary harness failure".into()),
            FakeAction::json(plan_value("ok")),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake);

    let outcome = runner
        .start("single", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .map(|record| (record.sequence, record.step_id.as_str(), record.attempt))
            .collect::<Vec<_>>(),
        vec![(1, "plan", 1), (2, "plan", 2)]
    );
}

#[tokio::test]
async fn process_retry_stops_on_lost_interview_and_explicit_retry_retires_pause() -> Result<()> {
    use crate::harness_adapters::AcpRecovery;

    for missing in [false, true] {
        let (_temp, target) = temp_git_repo();
        let configure = |harness| {
            crate::harness_config::update_role_profile(&target, HarnessRole::WorkflowPlan, |p| {
                p.harness = harness;
            })
        };
        configure(HarnessKind::Antigravity)?;
        let mut step = markdown_plan_step("plan", HarnessKind::Antigravity, vec![])?;
        step.retries.process_retries = 3;
        let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
            "plan".into(),
            vec![
                scripted_action(|req| {
                    let recovery = req.execution.workspace.acp_recovery.unwrap();
                    crate::artifacts::write_json(
                        recovery.path,
                        &json!({"step":"plan","session":"interview","workspace":req.cwd,
                            "question":"Which file?", "consumed":false}),
                    )?;
                    Ok(scripted_user_question_response("Which file?"))
                }),
                scripted_action(|req| {
                    assert_eq!(req.harness, HarnessKind::Antigravity);
                    let recovery = req.execution.workspace.acp_recovery.unwrap();
                    assert_eq!(recovery.answer.unwrap().1, "preview.toml");
                    let mut pause: Value = read_json(&recovery.path)?;
                    pause["consumed"] = json!(true);
                    crate::artifacts::write_json(recovery.path, &pause)?;
                    bail!("interrupted after answer")
                }),
                scripted_action(move |req| {
                    assert_eq!(req.harness, HarnessKind::Antigravity);
                    let recovery = req.execution.workspace.acp_recovery.unwrap();
                    assert!(!recovery.fresh);
                    if missing {
                        fs::remove_file(recovery.path)?;
                    } else {
                        let mut pause: Value = read_json(&recovery.path)?;
                        pause["workspace"] = json!(req.cwd.join("other"));
                        crate::artifacts::write_json(recovery.path, &pause)?;
                    }
                    bail!("interrupted interview")
                }),
                scripted_action(|req| {
                    assert_eq!(req.harness, HarnessKind::Codex);
                    bail!("temporary failure")
                }),
                scripted_action(|req| {
                    assert_eq!(req.harness, HarnessKind::Codex);
                    Ok(scripted_markdown_response("# Replacement"))
                }),
            ],
        )]));
        let runner = scripted_runner(Box::new(SingleStepWorkflow { step }), adapter.clone())
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        let id = runner
            .start("single", workflow_input(&target, "plan"), 1)
            .await?
            .task_id;
        let store = ArtifactStore::open(&target, id)?;
        configure(HarnessKind::Codex)?;
        answer_user_step(&target, id, "plan", json!("preview.toml"))?;
        assert_eq!(
            runner.resume(&target, id).await?.status,
            TaskStatus::Stopped
        );
        assert_eq!(adapter.calls().len(), 3);
        let meta = store.read_metadata()?;
        assert!(
            meta.latest_step_execution("plan")
                .unwrap()
                .requests
                .is_empty()
        );
        assert!(
            meta.step("plan")
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("Retry")
        );
        runner.retry_step(&target, id, "plan").await?;
        assert_eq!(adapter.calls().len(), 5);
        assert_eq!(store.read_markdown_artifact("plan")?, "# Replacement");
        if !missing {
            let pause: Value = read_json(AcpRecovery::path(&store, "plan"))?;
            assert_eq!(pause["completed"], true);
        }
    }
    Ok(())
}

#[tokio::test]
async fn why_explain_resolves_current_profile_on_resume_and_retry() {
    let (_temp, root) = temp_git_repo();
    let mut source = TaskMetadata::new("failed", root.clone(), None, TaskKind::Workflow, 1);
    source.status = TaskStatus::Failed;
    ArtifactStore::create(&root, &source).unwrap();
    let options =
        TaskOptions::for_diagnostic(crate::diagnostic::Origin::workflow(&source).unwrap());
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "ask".into(),
        vec![
            FakeAction::fail("failed".into()),
            FakeAction::fail("failed again".into()),
            FakeAction::text("resumed".into()),
            FakeAction::text("retried".into()),
        ],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    let configure = |role, model: &str| {
        crate::harness_config::update_role_profile(&root, role, |p| {
            p.model = Some(model.into());
            p.approval_policy = Some(ApprovalPolicy::FullAccess);
            p.codex_sandbox = Some(CodexSandboxMode::DangerFullAccess);
        })
        .unwrap();
    };
    configure(HarnessRole::WorkflowAsk, "inherited");
    let task = runner
        .start_controlled_with_options(
            "ask",
            workflow_input(&root, "Why?"),
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();
    assert_eq!(task.status, TaskStatus::WaitingForUser);
    let id = task.task_id;
    reject_plan_approval(&root, id, "ask", "try again").unwrap();
    configure(HarnessRole::Explain, "independent");
    assert_eq!(
        runner.resume(&root, id).await.unwrap().status,
        TaskStatus::Completed
    );
    configure(HarnessRole::Explain, "latest");
    assert_eq!(
        runner.retry_step(&root, id, "ask").await.unwrap().status,
        TaskStatus::Completed
    );
    let store = ArtifactStore::open(&root, id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert!(metadata.runtime_options.as_ref().unwrap().uses_explain());
    crate::diagnostic::validate_graph(&metadata).unwrap();
    let calls = fake.requests();
    assert_eq!(calls.len(), 4);
    for (call, model) in calls
        .iter()
        .zip(["inherited", "inherited", "independent", "latest"])
    {
        assert_eq!(call.harness_role, Some(HarnessRole::Explain));
        assert_eq!(call.options.model.as_deref(), Some(model));
        assert_eq!(call.options.codex_sandbox, Some(CodexSandboxMode::ReadOnly));
        assert!(!call.options.full_access_requested());
        assert!(call.diagnostic);
    }
    assert_eq!(
        store
            .read_harness_invocations("ask")
            .unwrap()
            .last()
            .unwrap()
            .role,
        Some(HarnessRole::Explain)
    );
}

#[tokio::test]
async fn verified_no_change_blocks_a_detached_commit_before_retry_or_delivery() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    // Keep this fixture on the implementation path when classification is unavailable.
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )?;
    let original = GitRepo::head_sha_at(&target)?;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                Ok(scripted_markdown_response("Edit file"))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                advance_target(&request.cwd, "README.md", "committed", "Local edit")?;
                scripted_json_response(json!({
                    "changed_files": [], "summary": "Done", "validation_summary": "Clean"
                }))
            })],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry()?, adapters)
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "check"),
            1,
            TaskControl::default(),
            TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
        )
        .await?;
    assert_eq!(task.status, TaskStatus::Blocked);
    assert_eq!(
        adapter.calls().iter().filter(|s| *s == "implement").count(),
        1
    );
    let saved = ArtifactStore::open(&target, task.task_id)?.read_metadata()?;
    assert!(saved.no_change().is_none());
    assert!(
        saved
            .step("implement")
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("HEAD changed")
    );
    let recovery = saved.worktree_recovery.unwrap();
    assert_eq!(
        fs::read_to_string(recovery.folder.join("README.md"))?,
        "committed"
    );
    let pinned = format!("refs/forgra/recovery/{}", task.task_id);
    assert_ne!(
        crate::git::run_git_at(&target, ["rev-parse", &pinned])?.trim(),
        original
    );
    assert_eq!(GitRepo::head_sha_at(&target)?, original);
    assert!(QueueStore::new(target).list_items()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn verified_no_change_artifact_failure_keeps_validation_on_retry() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let (runner, fake) = builtin_with_edits(vec![
        empty_implementation(),
        implementation_edit("README.md", "edited on retry"),
    ]);
    let options = TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![passing_test_command(&target)],
    )])
    .with_automation(TaskAutomationMode::Automatic);
    let failed = std::cell::Cell::new(false);
    let _fault = set_before_persist_fault_hook(move |path| {
        if path.ends_with("02-implement/output.json") && !failed.replace(true) {
            bail!("injected empty report write failure");
        }
        Ok(())
    });
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "check"),
            1,
            TaskControl::default(),
            options,
        )
        .await?;
    let store = ArtifactStore::open(&target, task.task_id)?;
    let saved = store.read_metadata()?;
    assert_eq!(task.status, TaskStatus::Completed);
    assert_eq!(fake.calls().iter().filter(|s| *s == "implement").count(), 2);
    assert_eq!(
        saved
            .latest_step_execution("implement")
            .unwrap()
            .retry_cause,
        Some(crate::artifacts::RetryCause::Automatic)
    );
    assert!(saved.no_change().is_none());
    assert!(store.final_patch_path().is_file());
    for id in ["tests", "review", "git"] {
        assert_eq!(saved.step(id).unwrap().status, StepStatus::Completed);
    }
    Ok(())
}

#[tokio::test]
async fn verified_no_change_retires_parent_delivery_after_last_contributor_retries() -> Result<()> {
    use crate::task_delivery::{TaskDeliveryState, classify_task_delivery};
    let (_temp, target) = temp_git_repo();
    let baseline = fs::read_to_string(target.join("README.md"))?;
    let (runner, _) = builtin_with_edits(vec![
        implementation_edit("README.md", "proposed edit"),
        implementation_edit("README.md", &baseline),
    ]);
    let options = TaskOptions::default().with_automation(TaskAutomationMode::Automatic);
    let spec = SubtaskSpec::new(
        "child",
        "plan_implement_review",
        workflow_input(&target, "request"),
    )
    .with_options(options.clone());
    let group = runner.prepare_subtask_group("parent", target.clone(), vec![spec])?;
    let child = group.children[0].task_id;
    let parent = group.parent.task_id;
    runner
        .start_prepared_with_options(&target, child, TaskControl::default(), options)
        .await?;
    let TaskDeliveryState::InFlight { queue_item_id, .. } = classify_task_delivery(&target, parent)
    else {
        bail!("expected a queued parent patch");
    };
    assert_eq!(
        runner.retry_step(&target, child, "implement").await?.status,
        TaskStatus::Completed
    );
    assert!(
        !ArtifactStore::open(&target, parent)?
            .final_patch_path()
            .exists()
    );
    assert_eq!(
        QueueStore::new(target.clone())
            .read_item(queue_item_id)?
            .status,
        crate::queue::QueueItemStatus::Cancelled
    );
    assert_eq!(
        classify_task_delivery(&target, parent),
        TaskDeliveryState::NotRequired
    );
    assert!(!crate::checkout_gate::live_owner_ids(&target, &target)?.contains(&parent));
    Ok(())
}

#[tokio::test]
async fn difficulty_safeguard_violation_during_repair_stops_without_another_retry() {
    let (_temp, target) = temp_git_repo();
    let edit_target = target.clone();
    let shared = Arc::new(Mutex::new(None::<(Utf8PathBuf, uuid::Uuid)>));
    let driver = shared.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                Ok(scripted_markdown_response("Plan body"))
            })],
        ),
        (
            "plan_difficulty".into(),
            vec![
                scripted_action(move |request| {
                    assert_eq!(request.harness_role, Some(HarnessRole::Classification));
                    crate::harness_config::update_role_profile(
                        &edit_target,
                        HarnessRole::Classification,
                        |profile| {
                            profile.harness = HarnessKind::Muse;
                        },
                    )?;
                    scripted_json_response(difficulty_response("low", "Incomplete."))
                }),
                scripted_action(move |request| {
                    assert_eq!(request.harness, HarnessKind::Codex);
                    assert!(request.prompt.contains(crate::artifacts::SUBTASKS_CONTRACT));
                    let (target, task_id) = driver
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("prepared task location");
                    let store = ArtifactStore::open(&target, task_id)?;
                    let metadata = store.read_metadata()?;
                    let worktree = metadata
                        .step("plan")
                        .and_then(|step| step.worktree.clone())
                        .expect("Plan worktree");
                    fs::write(worktree.join("README.md"), "mutated by classifier\n")?;
                    scripted_json_response(difficulty_response("low", "One part. Two parts."))
                }),
                scripted_action(|_| {
                    panic!("safety violation must not launch another repair attempt")
                }),
            ],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters)
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let prepared = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskOptions::default(),
        )
        .unwrap();
    *shared.lock().unwrap() = Some((target.clone(), prepared.task_id));
    runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap();
    assert_eq!(
        adapter.calls(),
        ["plan", "plan_difficulty", "plan_difficulty"]
    );
    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert!(metadata.step_executions[0].difficulty.is_none());
    assert_eq!(
        metadata.step_executions[0].transcripts[0].status,
        crate::artifacts::TranscriptStatus::Failed
    );
    assert_eq!(store.read_harness_invocations("plan").unwrap().len(), 3);
}

#[tokio::test]
async fn fix_retries_capture_and_resolves_saved_implement_preflight_before_resume() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let step = mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])?
        .with_harness_role(HarnessRole::WorkflowImplement);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "implement_preflight_conflict_resolution".into(),
            vec![scripted_action(|request| {
                assert!(fs::read_to_string(request.cwd.join("README.md"))?.contains("local edits"));
                fs::write(request.cwd.join("README.md"), "resolved\n")?;
                crate::git::run_git_status_at(&request.cwd, ["add", "README.md"])?;
                scripted_json_response(json!({
                    "resolved":true, "remaining_paths":[], "blocker":null, "summary":"Merged edits"
                }))
            })],
        ),
        (
            "implement".into(),
            vec![scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "resolved\n"
                );
                scripted_json_response(json!({
                    "changed_files":[], "summary":"Done", "validation_summary":"Tests"
                }))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(SingleStepWorkflow { step: step.clone() }),
        adapter.clone(),
    );
    let resolver = HarnessProfile {
        harness: HarnessKind::FakeAntigravity,
        model: None,
        effort: None,
        opencode_agent: None,
        codex_service_tier: None,
        codex_sandbox: None,
        approval_policy: None,
    };
    let prepared = runner.prepare_start_with_options(
        "single",
        workflow_input(&target, "implement"),
        1,
        TaskOptions::with_role_overrides([(HarnessRole::ConflictResolution, resolver)]),
    )?;
    let store = ArtifactStore::open(&target, prepared.task_id)?;
    let mut m = store.read_metadata()?;
    let path = repo.create_worktree(m.id, TASK_WORKTREE_STEP_ID)?;
    mark_step_running(&store, &mut m, &step, &path, None)?;
    fs::write(path.join("README.md"), "local edits\n")?;
    let patch = GitRepo::diff_binary(&path)?;
    crate::artifacts::write_atomic_text(
        store
            .latest_execution("implement")?
            .root()
            .join(RETRY_PREFLIGHT_PATCH),
        &patch,
    )?;
    fs::write(path.join("README.md"), "unfinished resolver edits")?;
    fs::write(target.join("README.md"), "upstream\n")?;
    commit_path(&target, "README.md", "advance");
    m.step_mut("implement")?.mark_blocked(
        "implementation preflight conflict-resolution harness reported unresolved conflicts".into(),
    );
    m.worktree_recovery_error = Some("capture interrupted".into());
    store.set_task_status(&mut m, TaskStatus::Blocked)?;
    let ask = create_blocked_plan_checkpoint(&target);
    let summary = fix_with_live_question(adapter.clone(), &ask, &store, &|_| {
        panic!("Unexpected scope")
    })
    .await?;
    assert!(summary.contains("Merged edits"));
    let saved = store.read_metadata()?;
    assert!(saved.worktree_recovery_error.is_none());
    assert_eq!(saved.status, TaskStatus::Stopped);
    assert_eq!(adapter.calls(), ["implement_preflight_conflict_resolution"]);
    assert!(fix::restore_patch(&store, &saved)?.contains("resolved"));
    runner.resume(&target, m.id).await?;
    assert_eq!(
        adapter.calls(),
        ["implement_preflight_conflict_resolution", "implement"]
    );
    assert_eq!(fs::read_to_string(target.join("README.md"))?, "upstream\n");
    Ok(())
}

#[tokio::test]
async fn retry_step_restores_persisted_run_test_override() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::High,
    )
    .unwrap();
    let marker = target.join(".forgra/retry-check-count");
    let command = recording_test_command(&target, "retry-check", &marker, false);
    let runner = fake_runner(
        Box::new(CommandWorkflow),
        Arc::new(FakeHarnessAdapter::default()),
    );
    let options = TaskOptions::with_run_test_commands([("run_tests".to_owned(), vec![command])]);

    let completed = runner
        .start_controlled_with_options(
            "command_workflow",
            workflow_input(&target, "test"),
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fs::read_to_string(&marker)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["run"]
    );

    let retried = runner
        .retry_step(&target, completed.task_id, "run_tests")
        .await
        .unwrap();

    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(
        fs::read_to_string(&marker)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["run", "run"]
    );
    let metadata = ArtifactStore::open(&target, completed.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    // Fresh preparation froze the subtask threshold from project
    // configuration (xHigh when absent); retry preserved that frozen value.
    let mut expected = options;
    expected.subtasks_minimum = crate::harness_config::RefactorMinimum::XHigh;
    assert_eq!(metadata.runtime_options, Some(expected));
}

#[tokio::test]
async fn malformed_artifact_gets_one_repair_retry() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::invalid_json("not json".into()),
            FakeAction::json(plan_value("## Plan\n- one")),
        ],
    )]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());

    let outcome = runner
        .start(
            "readonly",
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
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("plan").unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].invocation_index, 1);
    assert_eq!(audit[0].attempt, 1);
    assert_eq!(audit[1].invocation_index, 2);
    assert_eq!(audit[1].attempt, 2);
    assert_archived_attempt_contains(&store, "plan", 1, "prompt.md", "test");
    assert_archived_attempt_contains(&store, "plan", 1, "stdout.log", "not json");
    assert_archived_attempt_label(&store, "plan", 1, "prompt.md");
    assert!(store.failure_retries_for_step("plan").unwrap().is_empty());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn schema_invalid_feature_suggestions_get_repair_retry_before_persistence() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<FeatureSuggestionsResult>(
        "suggest_features",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "suggest_features".into(),
        vec![
            FakeAction::json(feature_suggestions_value(0)),
            FakeAction::json(feature_suggestions_value(10)),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "suggest".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["suggest_features", "suggest_features"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let artifact = store.read_artifact("suggest_features").unwrap();
    assert_eq!(artifact["features"].as_array().unwrap().len(), 10);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("suggest_features")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn duplicate_feature_suggestion_titles_get_repair_retry_before_persistence() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<FeatureSuggestionsResult>(
        "suggest_features",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let mut invalid = feature_suggestions_value(10);
    invalid["features"][1]["title"] = json!("  Feature   0  ");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "suggest_features".into(),
        vec![
            FakeAction::json(invalid),
            FakeAction::json(feature_suggestions_value(10)),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "suggest".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["suggest_features", "suggest_features"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let artifact = store.read_artifact("suggest_features").unwrap();
    assert_eq!(artifact["features"][1]["title"], json!("Feature 1"));
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("suggest_features")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn invalid_for_each_items_get_repair_retry_before_persistence() {
    for items in [&[][..], &["   "][..]] {
        let (_temp, target) = temp_git_repo();
        let step = read_only_step::<ForEachItemsResult>(
            "for_each_items",
            HarnessKind::FakeCodex,
            Vec::new(),
        )
        .unwrap();
        let fake = Arc::new(FakeHarnessAdapter::with_actions([(
            "for_each_items".into(),
            vec![
                FakeAction::json(for_each_items_value(items)),
                FakeAction::json(for_each_items_value(&["one"])),
            ],
        )]));
        let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

        let outcome = runner
            .start(
                "single",
                WorkflowInput {
                    user_prompt: "extract".into(),
                    target: target.clone(),
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
            )
            .await
            .unwrap();

        assert_eq!(outcome.status, TaskStatus::Completed, "{items:?}");
        assert_eq!(
            fake.calls(),
            ["for_each_items", "for_each_items"],
            "{items:?}"
        );
        let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
        assert_eq!(
            store.read_artifact("for_each_items").unwrap()["items"][0],
            "one"
        );
        let metadata = store.read_metadata().unwrap();
        assert_eq!(
            metadata
                .step("for_each_items")
                .unwrap()
                .retry_state
                .structured_repair_retries_used,
            1
        );
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn audit_codebase_missing_tracked_path_gets_repair_retry_before_persistence() {
    let (_temp, target) = temp_git_repo();
    advance_target(&target, "src/lib.rs", "pub fn tracked() {}\n", "add source").unwrap();
    let step = read_only_step::<AuditCodebaseModulesResult>(
        "audit_codebase_modules",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "audit_codebase_modules".into(),
        vec![
            FakeAction::json(audit_codebase_modules_value(vec![
                audit_codebase_module_value("Core", vec!["src/missing.rs"]),
            ])),
            FakeAction::json(audit_codebase_modules_value(vec![
                audit_codebase_module_value("Core", vec!["src/lib.rs"]),
            ])),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "audit".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["audit_codebase_modules", "audit_codebase_modules"]
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    assert_eq!(
        store.read_artifact("audit_codebase_modules").unwrap()["modules"][0]["paths"][0],
        "src/lib.rs"
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("audit_codebase_modules")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn audit_codebase_summary_whitespace_finding_field_gets_semantic_repair_retry() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<AuditCodebaseSummaryResult>(
        "audit_codebase_summary",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let mut invalid_finding = audit_codebase_finding_value(
        "Fix queue apply race",
        "high",
        "Queue",
        "Fix the queue apply race.",
    );
    invalid_finding["title"] = json!("   ");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "audit_codebase_summary".into(),
        vec![
            FakeAction::json(audit_codebase_summary_value(vec![invalid_finding])),
            FakeAction::json(audit_codebase_summary_value(vec![
                audit_codebase_finding_value(
                    "Fix queue apply race",
                    "high",
                    "Queue",
                    "Fix the queue apply race.",
                ),
            ])),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "summarize audit".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["audit_codebase_summary", "audit_codebase_summary"]
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let artifact = store.read_artifact("audit_codebase_summary").unwrap();
    assert_eq!(
        artifact["findings"][0]["title"],
        json!("Fix queue apply race")
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("audit_codebase_summary")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn audit_codebase_summary_missing_fix_prompt_gets_repair_retry_before_persistence() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<AuditCodebaseSummaryResult>(
        "audit_codebase_summary",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let mut invalid_finding = audit_codebase_finding_value(
        "Fix queue apply race",
        "high",
        "Queue",
        "Fix the queue apply race.",
    );
    invalid_finding
        .as_object_mut()
        .expect("finding object")
        .remove("fix_prompt");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "audit_codebase_summary".into(),
        vec![
            FakeAction::json(audit_codebase_summary_value(vec![invalid_finding])),
            FakeAction::json(audit_codebase_summary_value(vec![
                audit_codebase_finding_value(
                    "Fix queue apply race",
                    "high",
                    "Queue",
                    "Fix the queue apply race.",
                ),
            ])),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "summarize audit".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["audit_codebase_summary", "audit_codebase_summary"]
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let artifact = store.read_artifact("audit_codebase_summary").unwrap();
    assert_eq!(
        artifact["findings"][0]["fix_prompt"],
        json!("Fix the queue apply race.")
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("audit_codebase_summary")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[tokio::test]
async fn audit_codebase_summary_empty_findings_complete_without_repair_retry() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<AuditCodebaseSummaryResult>(
        "audit_codebase_summary",
        HarnessKind::FakeCodex,
        Vec::new(),
    )
    .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "audit_codebase_summary".into(),
        vec![FakeAction::json(audit_codebase_summary_value(Vec::new()))],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "summarize audit".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["audit_codebase_summary"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let artifact = store.read_artifact("audit_codebase_summary").unwrap();
    assert_eq!(artifact["summary"], json!("Audit summary."));
    assert_eq!(artifact["findings"].as_array().unwrap().len(), 0);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("audit_codebase_summary")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        0
    );
}

#[tokio::test]
async fn harness_invocation_usage_is_per_invocation_and_step_usage_aggregates_retries() {
    let (_temp, target) = temp_git_repo();
    let first_usage = StepUsageMetrics {
        tool_calls: 1,
        context_window_compactions: 0,
        tokens_read: 10,
        tokens_written: 5,
        tokens_cached: 2,
        tokens_cache_written: 0,
    };
    let retry_usage = StepUsageMetrics {
        tool_calls: 2,
        context_window_compactions: 1,
        tokens_read: 20,
        tokens_written: 8,
        tokens_cached: 4,
        tokens_cache_written: 0,
    };
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            scripted_action(move |_| {
                Ok(scripted_invalid_json_response_with_usage(
                    "not json",
                    first_usage,
                ))
            }),
            scripted_action(move |_| {
                scripted_json_response_with_usage(plan_value("## Plan\n- one"), retry_usage)
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(TestWorkflow { mutating: false }), adapter.clone());

    let outcome = runner
        .start(
            "readonly",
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
    assert_eq!(adapter.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("plan").unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].usage, first_usage);
    assert_eq!(audit[1].usage, retry_usage);

    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(
        step.usage,
        StepUsageMetrics {
            tool_calls: 3,
            context_window_compactions: 1,
            tokens_read: 30,
            tokens_written: 13,
            tokens_cached: 6,
            tokens_cache_written: 0,
        }
    );
    assert_eq!(
        step.latest_harness_invocation.as_ref().unwrap().usage,
        retry_usage
    );
}

#[tokio::test]
async fn process_retry_archives_previous_attempt_prompt() {
    let (_temp, target) = temp_git_repo();
    let mut step =
        read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    step.retries.process_retries = 1;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail("temporary harness failure".into()),
            FakeAction::json(plan_value("ok")),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

    let completed = runner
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

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_archived_attempt_contains(&store, "plan", 1, "prompt.md", "test");
    assert_archived_attempt_label(&store, "plan", 1, "prompt.md");
    assert!(store.failure_retries_for_step("plan").unwrap().is_empty());
}

#[tokio::test]
async fn workflow_implement_first_attempt_omits_retry_context() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            assert_eq!(request.execution.control.attempt, 1);
            assert!(!request.prompt.contains("## Rework feedback"));
            fs::write(request.cwd.join("README.md"), "first attempt\n")?;
            scripted_json_response(json!({
                "changed_files": [],
                "summary": "implementation complete",
                "validation_summary": "not run"
            }))
        })],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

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

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert!(!prompt.contains("## Rework feedback"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn long_implement_retry_and_resume_only_run_the_main_request() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct SlowImplement(AtomicUsize);

    #[async_trait::async_trait]
    impl HarnessAdapter for SlowImplement {
        async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
            let call = self.0.fetch_add(1, Ordering::Relaxed) + 1;
            assert_eq!(request.harness_role, Some(HarnessRole::WorkflowImplement));
            tokio::time::pause();
            tokio::time::sleep(Duration::from_secs(720)).await;
            tokio::time::resume();
            match call {
                1 => Err(anyhow!("temporary failure")),
                2 => Ok(scripted_user_question_response("Which revision?")),
                3 => {
                    fs::write(request.cwd.join("README.md"), "updated")?;
                    scripted_json_response(json!({
                        "changed_files": [], "summary": "updated", "validation_summary": "checked"
                    }))
                }
                _ => panic!("unexpected request"),
            }
        }
    }

    let (_temp, target) = temp_git_repo();
    let mut step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    step.retries.process_retries = 1;
    let adapter = Arc::new(SlowImplement::default());
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step }), adapter.clone());
    let control = TaskControl {
        tui_owned: true,
        ..Default::default()
    };
    let waiting = runner
        .start_controlled(
            "single",
            workflow_input(&target, "test"),
            1,
            control.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let id = waiting.task_id;
    let store = ArtifactStore::open(&target, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let state = metadata.step_mut("implement").unwrap();
    assert!(!state.eta_threshold_reached);
    state.eta_threshold_reached = true;
    let mut history = store.read_harness_invocations("implement").unwrap();
    assert_eq!(history.len(), 2);
    let mut historical = history[1].clone();
    historical.role = Some(HarnessRole::Fast);
    historical.step_id = "implement_eta".into();
    historical.invocation_index = 3;
    historical.mode = StepMode::ReadOnly;
    historical.harness = HarnessKind::Antigravity;
    history.push(historical);
    store
        .write_harness_invocations("implement", &history)
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    answer_user_step(&target, id, "implement", json!({"answer": "Use latest"})).unwrap();
    let completed = runner
        .resume_controlled(&target, id, control)
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.0.load(Ordering::Relaxed), 3);
    let saved = store.read_harness_invocations("implement").unwrap();
    assert_eq!(saved.len(), 4);
    assert_eq!(saved[2].role, Some(HarnessRole::Fast));
    assert_eq!(saved[2].harness, HarnessKind::Antigravity);
    assert!(
        store
            .read_metadata()
            .unwrap()
            .step("implement")
            .unwrap()
            .eta_threshold_reached
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_implement_process_retry_prompt_includes_context_and_previous_error() {
    let (_temp, target) = temp_git_repo();
    let mut implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    implement.retries.process_retries = 1;
    let long_error = format!(
        "temporary harness failure\n{}\ntruncated-away-marker",
        "x".repeat(1500)
    );
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action({
                let long_error = long_error.clone();
                move |request| {
                    assert_eq!(request.execution.control.attempt, 1);
                    assert!(!request.prompt.contains("## Rework feedback"));
                    Err(anyhow!(long_error.clone()))
                }
            }),
            scripted_action(|request| {
                assert_eq!(request.execution.control.attempt, 2);
                assert_eq!(request.prompt.matches("## Output Contract").count(), 1);
                assert_eq!(request.prompt.matches("## Rework feedback").count(), 1);
                assert_eq!(
                    request.prompt.matches("temporary harness failure").count(),
                    1
                );
                assert!(request.prompt.contains("... <truncated>"));
                assert!(!request.prompt.contains("truncated-away-marker"));
                assert!(request.prompt.contains("`file_line_stats`"));
                assert!(request.prompt.contains("`patch_artifact` stay null"));
                assert!(!request.prompt.contains("ImplementationResult V2"));
                fs::write(request.cwd.join("README.md"), "process retry fix\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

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

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    assert_archived_attempt_contains(
        &store,
        "implement",
        1,
        "prompt.md",
        "## Output Contract\nReturn exactly one JSON object",
    );
    assert_archived_attempt_label(&store, "implement", 1, "prompt.md");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn structured_repair_retry_budget_persists_after_interrupted_retry() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::invalid_json("first invalid output".into()),
            FakeAction::wait_until_cancelled(),
            FakeAction::invalid_json("second invalid output".into()),
        ],
    )]));
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());
    let options = TaskOptions::default()
        .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Manual)]);
    let token = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: token.clone(),
        ..TaskControl::default()
    };
    let run = runner.start_controlled_with_options(
        "single",
        WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        control,
        options.clone(),
    );
    tokio::pin!(run);
    let stopped = loop {
        tokio::select! {
            outcome = &mut run => break outcome.unwrap(),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if fake.calls().len() >= 2 {
                    token.cancel();
                }
            }
        }
    };
    assert_eq!(stopped.status, TaskStatus::Stopped);

    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("plan")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
    assert!(
        fs::read_to_string(store.prompt_path("plan"))
            .unwrap()
            .contains("previous response failed validation")
    );

    metadata.set_status(TaskStatus::Running);
    metadata
        .update_step("plan", |step| {
            step.status = StepStatus::Running;
            step.error = None;
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let waiting = runner
        .resume_controlled_with_options(&target, stopped.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan", "plan"]);
    let requests = fake.requests();
    assert!(
        requests[2]
            .prompt
            .contains("previous response failed validation"),
        "{}",
        requests[2].prompt
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("plan")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn process_retry_budget_persists_after_interrupted_retry() {
    let (_temp, target) = temp_git_repo();
    let mut step =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_harness_role(HarnessRole::WorkflowImplement);
    step.retries.process_retries = 1;
    step.retries.structured_repair_retries = 0;
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            FakeAction::fail("temporary process failure".into()),
            FakeAction::wait_until_cancelled(),
            FakeAction::fail("process failure after resume".into()),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());
    let options = TaskOptions::default()
        .with_step_automation_overrides([("implement".to_owned(), StepAutomationMode::Manual)]);
    let token = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: token.clone(),
        ..TaskControl::default()
    };
    let run = runner.start_controlled_with_options(
        "single",
        WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        control,
        options.clone(),
    );
    tokio::pin!(run);
    let stopped = loop {
        tokio::select! {
            outcome = &mut run => break outcome.unwrap(),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if fake.calls().len() >= 2 {
                    token.cancel();
                }
            }
        }
    };
    assert_eq!(stopped.status, TaskStatus::Stopped);

    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("implement")
            .unwrap()
            .retry_state
            .process_retries_used,
        1
    );

    let waiting = runner
        .resume_controlled_with_options(&target, stopped.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["implement", "implement", "implement"]);
    let requests = fake.requests();
    for request in &requests[1..] {
        assert_eq!(
            request.prompt.matches("temporary process failure").count(),
            1
        );
        assert_eq!(request.prompt.matches("## Rework feedback").count(), 1);
    }
    let question: QueuedUserQuestion = read_json(store.question_path("implement")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "implement"
    ));
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("implement")
            .unwrap()
            .retry_state
            .process_retries_used,
        1
    );
}

#[tokio::test]
async fn automatic_generic_step_failure_retries_once_then_waits() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail("first harness failure".into()),
            FakeAction::fail("second harness failure".into()),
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
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::WaitingForUser);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("second harness failure"))
    );
    let retries = store.failure_retries_for_step("plan").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("first harness failure"));
}

#[tokio::test]
async fn automatic_failure_with_abort_text_uses_retry_path() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail(
                "harness headless pty timed out after 30s\nterminal tail: aborted by user".into(),
            ),
            FakeAction::json(plan_value("recovered after retry")),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());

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

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let retries = store.failure_retries_for_step("plan").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("aborted by user"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn mutating_step_without_diff_retries_once_then_waits_before_downstream_steps() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                FakeAction::json(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                })),
                FakeAction::json(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "still no changes"
                })),
                FakeAction::json(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "workflow retry no changes"
                })),
                FakeAction::json(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "still no changes after workflow retry"
                })),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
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

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "implement", "implement"]
    );
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::WaitingForUser);
    assert_eq!(implement.attempts, 3);
    assert_eq!(implement.retry_state.structured_repair_retries_used, 1);
    assert!(implement.patch.is_none());
    assert!(
        implement
            .error
            .as_deref()
            .is_some_and(|error| error.contains("without producing any worktree changes"))
    );
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Pending);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Pending);
    assert!(store.question_path("implement").exists());
    let question: Value = read_json(store.question_path("implement")).unwrap();
    assert_eq!(
        question["presentation"],
        json!({"kind": "failure", "step": "implement"})
    );
    let retries = store.failure_retries_for_step("implement").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(!store.artifact_path("implement").exists());
    assert!(!store.patch_path("implement").exists());
    assert!(store.latest_execution("tests").is_err());
    assert!(!store.final_patch_path().exists());
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert!(!prompt.contains("without producing any worktree changes"));
    assert!(!prompt.contains("returned valid JSON"));
    assert!(!prompt.contains("Apply real edits in the current worktree"));
    assert!(prompt.contains("## Output Contract\nReturn exactly one JSON object"));
    assert!(!prompt.contains("not valid for the required JSON schema"));
}

#[tokio::test]
async fn mutating_step_without_diff_retry_can_succeed_after_real_worktree_edit() {
    let (_temp, target) = temp_git_repo();
    let mut implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    implement.retries.structured_repair_retries = 1;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action(|request| {
                assert!(
                    !request
                        .prompt
                        .contains("Apply real edits in the current worktree")
                );
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            }),
            scripted_action(|request| {
                assert!(request.prompt.contains("Forgra found no worktree changes"));
                assert!(!request.prompt.contains("## Rework feedback"));
                assert!(
                    request
                        .prompt
                        .contains("Apply real edits in the current worktree")
                );
                assert!(
                    request
                        .prompt
                        .contains("Forgra derives changed_files and patch_artifact")
                );
                assert!(request.prompt.contains("git status --short"));
                assert!(
                    !request
                        .prompt
                        .contains("not valid for the required JSON schema")
                );
                fs::write(request.cwd.join("README.md"), "implemented after retry\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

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

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::Completed);
    assert!(implement.patch.is_some());
    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(artifact["changed_files"], serde_json::json!(["README.md"]));
    let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
    assert!(patch.contains("implemented after retry"));
}

#[tokio::test]
async fn allow_no_changes_retry_clears_stale_patch_and_delivery_item() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_allow_no_changes(true);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![
            scripted_action(|request| {
                fs::write(request.cwd.join("README.md"), "first attempt\n")?;
                scripted_json_response(json!({
                    "summary": "Recorded a lesson",
                    "changed_files": [],
                    "patch_artifact": "ignored.patch",
                    "validation_summary":"verified"
                }))
            }),
            scripted_action(|_| {
                scripted_json_response(json!({
                    "summary": "No further lessons",
                    "changed_files": ["stale-from-harness.md"],
                    "patch_artifact": "stale.patch",
                    "validation_summary":"verified"
                }))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let first = runner
        .start("single", workflow_input(&target, "update docs"), 1)
        .await
        .unwrap();

    assert_eq!(first.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, first.task_id).unwrap();
    assert!(store.patch_path("implement").exists());
    assert!(store.final_patch_path().exists());
    let first_metadata = store.read_metadata().unwrap();
    assert_eq!(
        first_metadata.step("implement").unwrap().patch.as_deref(),
        Some("01-implement/patch.patch")
    );
    let queue_store = crate::queue::QueueStore::new(target.clone());
    let delivery_item = queue_store
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(
                &item.kind,
                crate::queue::QueueItemKind::TaskDelivery { task_id, .. }
                    if *task_id == first.task_id
            )
        })
        .expect("queued task delivery item");
    assert_eq!(delivery_item.status, crate::queue::QueueItemStatus::Pending);

    let retry = runner
        .retry_step(&target, first.task_id, "implement")
        .await
        .unwrap();

    assert_eq!(retry.status, TaskStatus::Completed);
    assert!(!store.patch_path("implement").exists());
    assert!(!store.final_patch_path().exists());
    let metadata = store.read_metadata().unwrap();
    assert!(metadata.step("implement").unwrap().patch.is_none());
    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(artifact["changed_files"], json!([]));
    assert!(artifact["patch_artifact"].is_null());

    let cancelled = queue_store.read_item(delivery_item.id).unwrap();
    assert_eq!(cancelled.status, crate::queue::QueueItemStatus::Cancelled);
    assert!(
        cancelled
            .warnings
            .iter()
            .any(|warning| warning.contains("completed without worktree changes"))
    );
    assert!(
        queue_store
            .list_items()
            .unwrap()
            .into_iter()
            .filter(|item| {
                matches!(
                    &item.kind,
                    crate::queue::QueueItemKind::TaskDelivery { task_id, .. }
                        if *task_id == first.task_id
                )
            })
            .all(|item| item.status == crate::queue::QueueItemStatus::Cancelled)
    );

    let mut dependent = TaskMetadata::new("dependent", target.clone(), None, TaskKind::Workflow, 1);
    dependent.depends_on = vec![first.task_id];
    let evaluation = evaluate_task_dependencies(&target, &dependent);
    assert!(matches!(
        evaluation.dependencies[0].state,
        crate::task_dependencies::TaskDependencyState::Satisfied(ref detail)
            if detail == "completed without delivery"
    ));
    assert!(evaluation.is_satisfied());
}

#[tokio::test]
async fn conflict_scope_retry_uses_original_input_and_stops_on_repeated_extra_edits() {
    for again in [false, true] {
        let (_tmp, target, runner, store, fake) = scope_refresh_fixture("tests", again).await;
        let id = store.task_id();
        reject_plan_approval(&target, id, "tests", "Use original paths").unwrap();
        let out = runner.resume(&target, id).await.unwrap();
        let metadata = store.read_metadata().unwrap();
        let err = &metadata.step("tests").unwrap().error;
        assert_eq!(
            out.status,
            if again {
                TaskStatus::Blocked
            } else {
                TaskStatus::Completed
            },
            "{err:?}"
        );
        assert_eq!(fake.calls().len(), 4);
        if again {
            assert!(err.as_deref().unwrap().contains("unrelated.rs"));
            assert!(accept_plan_approval(&target, id, "tests").is_err());
            assert!(actionable_blocked_task_recovery(&store, &metadata).is_none());
            assert_eq!(
                runner.resume(&target, id).await.unwrap().status,
                TaskStatus::Blocked
            );
            assert!(metadata.worktree_recovery.is_some());
        }
        assert!(
            !fs::read_to_string(store.final_patch_path())
                .unwrap()
                .contains("updated")
        );
    }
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

#[tokio::test]
async fn automatic_artifact_backed_gate_failure_retries_once_then_waits() {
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
            automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let waiting = runner
        .start(
            "failed_gate_auto",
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
    let question: QueuedUserQuestion = read_json(store.question_path("gate")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { step } if step == "gate"
    ));
    let retries = store.failure_retries_for_step("gate").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(
        retries[0]
            .error
            .contains("artifact 'plan' blocked the workflow")
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata.step("gate").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(store.read_artifact("gate").unwrap()["passed"], false);

    accept_plan_approval(&target, waiting.task_id, "gate").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(store.read_artifact("gate").unwrap()["passed"], false);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_commit_message_structured_repair_retry_budget_persists_after_interrupted_retry() {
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
                    "implemented\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![
                FakeAction::invalid_json("first invalid commit message".into()),
                FakeAction::wait_until_cancelled(),
                FakeAction::invalid_json("second invalid commit message".into()),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );
    let options = TaskOptions::default()
        .with_step_automation_overrides([("git".to_owned(), StepAutomationMode::Manual)]);
    let token = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: token.clone(),
        ..TaskControl::default()
    };
    let run = runner.start_controlled_with_options(
        "review_approval",
        WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        control,
        options.clone(),
    );
    tokio::pin!(run);
    let stopped = loop {
        tokio::select! {
            outcome = &mut run => break outcome.unwrap(),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if fake.calls().len() >= 5 {
                    token.cancel();
                }
            }
        }
    };
    assert_eq!(stopped.status, TaskStatus::Stopped);

    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("git")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
    assert!(
        fs::read_to_string(store.prompt_path("git"))
            .unwrap()
            .contains("previous response failed validation")
    );

    metadata.set_status(TaskStatus::Running);
    metadata
        .update_step("git", |step| {
            step.status = StepStatus::Running;
            step.error = None;
            step.completed_at = None;
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let waiting = runner
        .resume_controlled_with_options(&target, stopped.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "review", "git", "git", "git"]
    );
    let requests = fake.requests();
    assert!(
        requests[5]
            .prompt
            .contains("previous response failed validation"),
        "{}",
        requests[5].prompt
    );
    let question: QueuedUserQuestion = read_json(store.question_path("git")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "git"
    ));
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step("git")
            .unwrap()
            .retry_state
            .structured_repair_retries_used,
        1
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_replays_edits_before_process_retry_after_target_advances() {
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
                        request
                            .execution
                            .output
                            .event_sender
                            .as_ref()
                            .expect("event sender")
                            .send(HarnessStreamEvent::Stdout {
                                step_id: request.step_id.clone(),
                                chunk: "adapter stdout before failure\n".to_owned(),
                            })
                            .expect("stream receiver");
                        request
                            .execution
                            .output
                            .event_sender
                            .as_ref()
                            .expect("event sender")
                            .send(HarnessStreamEvent::Stderr {
                                step_id: request.step_id.clone(),
                                chunk: "adapter stderr before failure\n".to_owned(),
                            })
                            .expect("stream receiver");
                        request
                            .execution
                            .output
                            .event_sender
                            .as_ref()
                            .expect("event sender")
                            .send(HarnessStreamEvent::Stdout {
                                step_id: request.step_id.clone(),
                                chunk: "adapter stdout after stderr\n".to_owned(),
                            })
                            .expect("stream receiver");
                        fs::write(
                            request
                                .execution
                                .output
                                .stdout_log_path
                                .as_ref()
                                .expect("stdout log path"),
                            "adapter stdout before failure\nadapter stdout after stderr\n",
                        )?;
                        fs::write(
                            request
                                .execution
                                .output
                                .stderr_log_path
                                .as_ref()
                                .expect("stderr log path"),
                            "adapter stderr before failure\n",
                        )?;
                        fs::write(request.cwd.join("README.md"), "implementation\n")?;
                        advance_target(&target, "target.txt", "advanced\n", "advance target")?;
                        anyhow::bail!("process failed before JSON response")
                    }
                }),
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("target.txt"))?,
                        "advanced\n"
                    );
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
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

    let completed = runner
        .start(
            "implement_preflight",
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

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan", "implement", "implement"]);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("implementation"));
    assert!(!patch.contains("target.txt"));
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert!(prompt.contains("Implementation preflight note"));
    let stdout = fs::read_to_string(store.stdout_path("implement")).unwrap();
    assert!(stdout.contains("workflow implement preflight"));
    let failed_attempt =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 1)).unwrap();
    let failed_attempt_text = crate::artifacts::decode_transcript_events(&failed_attempt)
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|event| event.body().to_owned())
        .collect::<String>();
    assert_eq!(
        failed_attempt_text
            .matches("adapter stdout before failure")
            .count(),
        1
    );
    assert_eq!(
        failed_attempt_text
            .matches("adapter stdout after stderr")
            .count(),
        1
    );
    assert_eq!(
        failed_attempt_text
            .matches("adapter stderr before failure")
            .count(),
        1
    );
    assert_eq!(
        failed_attempt_text
            .matches("process failed before JSON response")
            .count(),
        1
    );
    let retry_attempt =
        fs::read_to_string(store.attempt_transcript_artifact_path("implement", 2)).unwrap();
    let retry_attempt_text = crate::artifacts::decode_transcript_events(&retry_attempt)
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|event| event.body().to_owned())
        .collect::<String>();
    assert!(retry_attempt_text.contains("workflow implement preflight"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_resolves_replay_conflict_before_normal_retry() {
    check_implement_preflight_retry(false, false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_conflict_failure_retries_once_then_waits() {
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
            vec![scripted_action({
                let target = target.clone();
                move |request| {
                    fs::write(request.cwd.join("README.md"), "implementation\n")?;
                    advance_target(&target, "README.md", "target advanced\n", "advance readme")?;
                    anyhow::bail!("process failed before JSON response")
                }
            })],
        ),
        (
            "implement_preflight_conflict_resolution".into(),
            vec![scripted_action(|_| {
                scripted_json_response(json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "claimed resolved"
                }))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(WorkflowImplementPreflightWorkflow {
            process_retries: 1,
            structured_repair_retries: 1,
        }),
        adapter.clone(),
    );

    let waiting = runner
        .start(
            "implement_preflight",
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
        adapter.calls(),
        [
            "plan",
            "implement",
            "implement_preflight_conflict_resolution",
            "implement_preflight_conflict_resolution"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("implement")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "implement"
    ));
    let retries = store.failure_retries_for_step("implement").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(
        retries[0]
            .error
            .contains("conflicts remain after AI resolution attempt")
    );
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    assert_eq!(implement.status, StepStatus::WaitingForUser);
    assert_eq!(implement.retry_state.process_retries_used, 1);
    assert!(
        implement
            .error
            .as_deref()
            .is_some_and(|error| error.contains("no scripted action configured"))
    );
    assert!(implement.worktree.is_some());
    let stdout = fs::read_to_string(store.stdout_path("implement")).unwrap();
    assert!(stdout.contains("workflow implement preflight"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_runs_on_process_retry_but_not_json_repair_retry() {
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
                            "process.txt",
                            "process retry base\n",
                            "advance for process retry",
                        )?;
                        anyhow::bail!("process failed before JSON response")
                    }
                }),
                scripted_action({
                    let target = target.clone();
                    move |request| {
                        assert_eq!(
                            fs::read_to_string(request.cwd.join("process.txt"))?,
                            "process retry base\n"
                        );
                        advance_target(
                            &target,
                            "repair.txt",
                            "json repair base\n",
                            "advance before json repair",
                        )?;
                        Ok(scripted_invalid_json_response("not json"))
                    }
                }),
                scripted_action(|request| {
                    assert!(!request.cwd.join("repair.txt").exists());
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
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

    let (event_sender, mut events) = mpsc::unbounded_channel();
    let completed = runner
        .start_controlled(
            "implement_preflight",
            WorkflowInput {
                user_prompt: "test".into(),
                target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl {
                event_sender: Some(event_sender),
                ..TaskControl::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        ["plan", "implement", "implement", "implement"]
    );
    let resets = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| {
            matches!(
                event,
                TaskEvent::Harness(HarnessStreamEvent::Progress {
                    step_id,
                    update: crate::agent_progress::Update::Reset,
                }) if step_id == "implement"
            )
        })
        .count();
    assert_eq!(resets, 2);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn retry_completed_git_step_replays_durable_patch_after_worktree_release() {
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
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![
                FakeAction::json(commit_message_value("First message")),
                FakeAction::json(commit_message_value("Retried message")),
            ],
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
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();
    let first = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(first.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert!(metadata.steps.iter().all(|step| step.worktree.is_none()));
    let original_patch = latest_step_execution_file(&store, "git", "original.patch");
    assert!(
        fs::read_to_string(&original_patch)
            .unwrap()
            .contains("implementation")
    );

    let retried = runner
        .retry_step(&target, waiting.task_id, "git")
        .await
        .unwrap();

    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(
        store.read_artifact("git").unwrap()["subject"],
        "Retried message"
    );
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("implementation")
    );
    assert_eq!(fake.calls(), ["plan", "implement", "review", "git", "git"]);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_commit_message_failure_retries_once_then_waits_and_persists_usage() {
    let (_temp, target) = temp_git_repo();
    let usage = StepUsageMetrics {
        tool_calls: 2,
        context_window_compactions: 0,
        tokens_read: 80,
        tokens_written: 12,
        tokens_cached: 20,
        tokens_cache_written: 0,
    };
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
            "git".into(),
            vec![scripted_usage_failure(
                usage,
                "commit-message failed after usage",
            )],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter.clone(),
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
        adapter.calls(),
        ["plan", "implement", "review", "git", "git"]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("git")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "git"
    ));
    let retries = store.failure_retries_for_step("git").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(
        retries[0]
            .error
            .contains("commit-message failed after usage")
    );
    let invocations = store.read_harness_invocations("git").unwrap();
    assert_eq!(invocations.len(), 2);
    assert_eq!(invocations[0].step_id, "git");
    assert_eq!(invocations[0].status, HarnessInvocationStatus::Failed);
    assert_eq!(invocations[0].usage, usage);
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::WaitingForUser);
    assert_eq!(git.usage, usage);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("no scripted action configured"))
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_conflict_validation_failure_retries_once_then_waits() {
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
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git_conflict_resolution".into(),
            vec![FakeAction::json(json!({
                "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                "summary": "claimed resolved"
            }))],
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
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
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
        UserQuestionPresentation::Failure { step } if step == "git"
    ));
    let retries = store.failure_retries_for_step("git").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(
        retries[0]
            .error
            .contains("conflicts remain after AI resolution attempt")
    );
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::WaitingForUser);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("no fake action configured"))
            && git
                .error
                .as_deref()
                .is_some_and(|error| error.contains("git_conflict_resolution"))
    );
    assert!(!store.artifact_path("git").exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_unresolved_conflict_retry_waits_and_preserves_artifacts() {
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
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git_conflict_resolution".into(),
            vec![FakeAction::stream(
                vec!["resolver stdout\n".into()],
                vec!["resolver stderr\n".into()],
                json!({
                    "resolved": false,
                    "remaining_paths": ["README.md"],
                    "blocker": {
                        "kind": "technical",
                        "summary": "Manual resolution is required",
                        "question": null
                    },
                    "summary": "needs manual resolution"
                }),
            )],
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
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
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
        UserQuestionPresentation::Failure { step } if step == "git"
    ));
    let retries = store.failure_retries_for_step("git").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("reported unresolved conflicts"));
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::WaitingForUser);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("no fake action configured"))
            && git
                .error
                .as_deref()
                .is_some_and(|error| error.contains("git_conflict_resolution"))
    );
    let aux_labels = git
        .auxiliary_artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect::<Vec<_>>();
    assert!(aux_labels.contains(&"git_apply.log"));
    assert!(aux_labels.contains(&CONFLICT_RESOLUTION_PROMPT_FILE));
    assert!(aux_labels.contains(&CONFLICT_RESOLUTION_OUTPUT_FILE));
    assert!(aux_labels.contains(&"harness-invocations.json"));
    let first_execution = store.step_execution("git", 1).unwrap();
    let stdout = fs::read_to_string(first_execution.stdout_path()).unwrap();
    let stderr = fs::read_to_string(first_execution.stderr_path()).unwrap();
    assert!(stdout.contains("resolver stdout"));
    assert!(stderr.contains("resolver stderr"));
    assert!(read_latest_auxiliary_text(&store, "git", "git_apply.log").contains("stderr:"));
    assert!(
        read_latest_auxiliary_text(&store, "git", CONFLICT_RESOLUTION_PROMPT_FILE)
            .contains("git status --short")
    );
    let conflict_output: serde_json::Value =
        read_latest_auxiliary_json(&store, "git", CONFLICT_RESOLUTION_OUTPUT_FILE);
    assert_eq!(conflict_output["resolved"], false);
    let invocations = store.read_harness_invocations("git").unwrap();
    assert_eq!(invocations.len(), 2);
    assert_eq!(invocations[0].step_id, "git_conflict_resolution");
    assert_eq!(invocations[0].status, HarnessInvocationStatus::Completed);
    assert!(!store.artifact_path("git").exists());
    assert!(!store.patch_path("git").exists());
    assert!(!store.final_patch_path().exists());
}

#[tokio::test]
async fn readonly_override_warning_attempts_are_retained_across_retries() {
    let (_temp, target) = temp_git_repo();
    let mut plan = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_allow_read_only_mutations(true);
    plan.retries.process_retries = 1;
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            scripted_action(|request| {
                fs::write(request.cwd.join("retry-1.txt"), "first attempt\n")?;
                Err(anyhow!("transient harness failure"))
            }),
            scripted_action(|request| {
                fs::write(request.cwd.join("retry-2.txt"), "second attempt\n")?;
                scripted_json_response(plan_value("retry ok"))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: plan }), adapter);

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

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("plan").unwrap().warnings.len(), 2);
    assert_read_only_warning_path(&store, &metadata, "plan", 1, "created", "retry-1.txt");
    assert_read_only_warning_path(&store, &metadata, "plan", 2, "created", "retry-2.txt");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn failed_mutating_run_retries_automatically_and_retains_dirty_worktree() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                FakeAction::json_with_effects(
                    json!({}),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "partial\n".into(),
                    )],
                ),
                FakeAction::invalid_json("still invalid".into()),
                FakeAction::json(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                })),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);

    let completed = runner
        .start(
            "mutating",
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
    assert_eq!(completed.status, TaskStatus::Completed);

    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let retries = store.failure_retries_for_step("implement").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("partial"));
    let metadata = store.read_metadata().unwrap();
    assert!(
        metadata
            .step("implement")
            .is_some_and(|step| step.worktree.is_none())
    );
}

#[tokio::test]
async fn diagram_attempt_refreshes_inside_process_and_structured_retries() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let mut step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())?;
    step.retries.process_retries = 1;
    let config = target.join(".forgra/tui.json");
    fs::create_dir_all(config.parent().unwrap())?;
    let select = |file: &Utf8Path, model: &str| {
        fs::write(
            file,
            json!({"workflow_overrides":{"single":{"plan":{"harness":"opencode","model":model}}}})
                .to_string(),
        )
    };
    select(&config, "provider/first")?;
    let first = config.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            scripted_action(move |request| {
                assert_eq!(request.options.model.as_deref(), Some("provider/first"));
                select(&first, "provider/second")?;
                anyhow::bail!("temporary failure")
            }),
            scripted_action(move |request| {
                assert_eq!(request.options.model.as_deref(), Some("provider/second"));
                select(&config, "provider/third")?;
                scripted_json_response(json!({"invalid":true}))
            }),
            scripted_action(|request| {
                assert_eq!(request.options.model.as_deref(), Some("provider/third"));
                scripted_json_response(plan_value("done"))
            }),
        ],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step }), adapter.clone());
    let done = runner
        .start_controlled_with_options(
            "single",
            workflow_input(&target, "test"),
            1,
            TaskControl::default(),
            TaskOptions::default().diagram(),
        )
        .await?;
    assert_eq!(adapter.calls(), ["plan", "plan", "plan"]);
    assert_eq!(done.status, TaskStatus::Completed);
    let meta = ArtifactStore::open(&target, done.task_id)?.read_metadata()?;
    assert!(
        restore_task_options(&meta)
            .harness_override_for_step("plan")
            .is_none()
    );
    Ok(())
}
