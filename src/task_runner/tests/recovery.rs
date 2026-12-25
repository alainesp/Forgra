use super::*;

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[test]
fn blocked_worktree_reconciliation_and_restore_are_restartable() {
    use crate::git::{run_git_at, run_git_status_at};
    for reuse in [false, true] {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target).unwrap();
        fs::write(
            target.join(".gitignore"),
            "cache/\nproduct.bin\nstaged-delete\n",
        )
        .unwrap();
        run_git_status_at(&target, ["add", ".gitignore"]).unwrap();
        let submodule_head = GitRepo::head_sha_at(&target).unwrap();
        for path in ["vendor", "removed-vendor"] {
            run_git_status_at(
                &target,
                [
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("160000,{submodule_head},{path}"),
                ],
            )
            .unwrap();
        }
        run_git_status_at(
            &target,
            ["commit", "-m", "add gitlinks and ignore pooled cache"],
        )
        .unwrap();
        let store = create_blocked_plan_checkpoint(&target);
        let mut task = store.read_metadata().unwrap();
        let config = WorktreeConfig { reuse };
        let source = run_worktree(&task, &repo, &config).unwrap();
        task.steps[0].worktree = Some(source.clone());
        store
            .write_runtime_metadata_preserving_user_fields(&mut task)
            .unwrap();
        fs::write(source.join("committed"), "remove me").unwrap();
        run_git_status_at(&source, ["add", "committed"]).unwrap();
        fs::write(
            source.join("staged-delete"),
            "tracked only on detached HEAD",
        )
        .unwrap();
        run_git_status_at(&source, ["add", "-f", "staged-delete"]).unwrap();
        run_git_status_at(&source, ["commit", "-m", "detached progress"]).unwrap();
        let head = GitRepo::head_sha_at(&source).unwrap();
        fs::remove_file(source.join("committed")).unwrap();
        run_git_status_at(&source, ["rm", "staged-delete"]).unwrap();
        fs::write(source.join("binary"), [0, 255, 12]).unwrap();
        run_git_status_at(&source, ["add", "binary"]).unwrap();
        fs::write(source.join("product.bin"), [99, 0, 1]).unwrap();
        run_git_status_at(&source, ["add", "-f", "product.bin"]).unwrap();
        fs::remove_file(source.join("product.bin")).unwrap();
        assert!(source.join("vendor").is_dir());
        fs::remove_dir(source.join("removed-vendor")).unwrap();
        let stages = run_git_at(&source, ["ls-files", "--stage"]).unwrap();
        fs::write(source.join("binary"), [0, 127, 13]).unwrap();
        fs::write(source.join("untracked"), "recover").unwrap();

        let running = store.acquire_execution_lock().unwrap();
        blocked_worktree::reconcile(&store).unwrap();
        assert!(store.read_metadata().unwrap().worktree_recovery.is_none());
        drop(running);
        blocked_worktree::reconcile(&store).unwrap();
        task = store.read_metadata().unwrap();
        assert_eq!(task.status, TaskStatus::Blocked);
        assert!(
            task.steps[0].worktree.is_none(),
            "{:?}",
            task.worktree_recovery_error
        );
        assert!(!store.final_patch_path().exists());
        let pack = task
            .worktree_recovery
            .as_ref()
            .unwrap()
            .folder
            .with_file_name("objects.pack");
        assert_eq!(
            u32::from_be_bytes(fs::read(pack).unwrap()[8..12].try_into().unwrap()),
            2
        );
        assert_eq!(source.exists(), reuse);
        assert_eq!(
            run_git_at(
                &target,
                ["rev-parse", &format!("refs/forgra/recovery/{}", task.id)]
            )
            .unwrap()
            .trim(),
            head
        );
        if reuse {
            let other = Uuid::new_v4();
            let reused = repo.acquire_pooled_worktree(other, "run").unwrap();
            assert_eq!(source, reused);
            repo.release_pooled_worktree(&reused, other, "run").unwrap();
            let new_owner = repo
                .acquire_resolver_worktree(
                    task.id,
                    "queue_resolver",
                    &GitRepo::head_sha_at(&target).unwrap(),
                )
                .unwrap();
            assert_eq!(source, new_owner);
            fs::write(source.join("other-task"), "in progress").unwrap();
            // Simulate interruption after the lease was released but before clearing the path.
            task.steps[0].worktree = Some(source.clone());
            task.worktree_recovery.as_mut().unwrap().pending_release = Some(source.clone());
            store
                .write_runtime_metadata_preserving_user_fields(&mut task)
                .unwrap();
            blocked_worktree::reconcile(&store).unwrap();
            task = store.read_metadata().unwrap();
            assert!(
                repo.owns_task_worktree(&source, task.id, "queue_resolver")
                    .unwrap()
            );
        }
        let folder = task.worktree_recovery.as_ref().unwrap().folder.clone();
        fs::write(folder.join("untracked"), "repaired").unwrap();
        // A prior restore acquired its destination, then exited during copying.
        let partial = run_worktree(&task, &repo, &config).unwrap();
        fs::write(partial.join("partial"), "incomplete").unwrap();
        task.worktree_recovery.as_mut().unwrap().restore_in_progress = true;
        store
            .write_runtime_metadata_preserving_user_fields(&mut task)
            .unwrap();
        blocked_worktree::reconcile(&store).unwrap();
        task = store.read_metadata().unwrap();
        assert_eq!(task.status, TaskStatus::Blocked);
        assert!(
            task.worktree_recovery_error
                .as_deref()
                .is_some_and(|text| text.contains("interrupted"))
        );
        assert!(
            !repo
                .owns_task_worktree(&partial, task.id, TASK_WORKTREE_STEP_ID)
                .unwrap()
        );
        assert!(folder.exists());
        let partial = run_worktree(&task, &repo, &config).unwrap();
        fs::create_dir_all(partial.join("cache")).unwrap();
        fs::write(partial.join("cache/pooled"), "keep").unwrap();
        fs::write(partial.join("product.bin"), "stale ignored file").unwrap();
        fs::write(partial.join("staged-delete"), "unrelated slot bytes").unwrap();
        fs::create_dir_all(partial.join("removed-vendor")).unwrap();
        let restored = blocked_worktree::acquire(&store, &mut task, &repo, &config).unwrap();
        assert_eq!(restored, partial);
        assert_eq!(head, GitRepo::head_sha_at(&restored).unwrap());
        assert_eq!(
            stages,
            run_git_at(&restored, ["ls-files", "--stage"]).unwrap()
        );
        assert_eq!(fs::read(restored.join("binary")).unwrap(), [0, 127, 13]);
        assert_eq!(
            fs::read_to_string(restored.join("untracked")).unwrap(),
            "repaired"
        );
        assert!(!restored.join("committed").exists());
        assert!(!restored.join("product.bin").exists());
        assert!(!restored.join("staged-delete").exists());
        assert!(restored.join("vendor").is_dir());
        assert!(!restored.join("removed-vendor").exists());
        assert_eq!(
            run_git_at(
                &restored,
                [
                    "status",
                    "--porcelain",
                    "--",
                    "vendor",
                    "removed-vendor",
                    "product.bin"
                ]
            )
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
            ["AD product.bin", " D removed-vendor"]
        );
        assert_eq!(
            fs::read_to_string(restored.join("cache/pooled")).unwrap(),
            "keep"
        );
        assert!(!restored.join("partial").exists());
        assert!(!folder.exists());
        if reuse {
            assert_eq!(
                fs::read_to_string(source.join("other-task")).unwrap(),
                "in progress"
            );
        }
    }
}

#[tokio::test]
async fn rate_limit_reached_blocks_top_level_harness_before_step_start_and_resumes_same_step() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(json!({"passed": true, "summary": "ok"}))],
    )]));
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([
        reached_rate_limit(HarnessKind::FakeCodex),
        unknown_rate_limit(HarnessKind::FakeCodex),
    ]));
    let runner = fake_runner(
        Box::new(SingleStepWorkflow {
            step: read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap(),
        }),
        fake.clone(),
    )
    .with_rate_limit_reader(reader.clone());
    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

    let stopped = runner
        .start_controlled(
            "single",
            workflow_input(&target, "test"),
            1,
            TaskControl {
                event_sender: Some(event_sender),
                ..TaskControl::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert!(fake.calls().is_empty());
    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let plan = metadata.step("plan").unwrap();
    assert_eq!(plan.status, StepStatus::Blocked);
    assert_eq!(plan.attempts, 0);
    assert!(
        plan.error
            .as_deref()
            .is_some_and(|error| error.contains("rate limit reached"))
    );
    let events = std::iter::from_fn(|| event_receiver.try_recv().ok()).collect::<Vec<_>>();
    assert!(
        !events.iter().any(
            |event| matches!(event, TaskEvent::StepStarted { step_id, .. } if step_id == "plan")
        )
    );

    let completed = runner.resume(&target, stopped.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan"]);
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.step("plan").unwrap().status, StepStatus::Completed);
    assert_eq!(
        reader
            .calls()
            .into_iter()
            .map(|call| call.step_id)
            .collect::<Vec<_>>(),
        ["plan", "plan", "plan"]
    );
}

#[tokio::test]
async fn step_execution_records_do_not_append_for_resume() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::wait_until_cancelled(),
            FakeAction::json(plan_value("resumed")),
        ],
    )]));
    let runner = fake_runner(Box::new(SingleStepWorkflow { step }), fake.clone());
    let token = CancellationToken::new();
    let run = runner.start_controlled(
        "single",
        workflow_input(&target, "test"),
        1,
        TaskControl {
            cancellation_token: token.clone(),
            ..TaskControl::default()
        },
    );
    tokio::pin!(run);
    let stopped = loop {
        tokio::select! {
            outcome = &mut run => break outcome.unwrap(),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if fake.calls().len() == 1 {
                    token.cancel();
                }
            }
        }
    };
    assert_eq!(stopped.status, TaskStatus::Stopped);

    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step_executions.len(), 1);
    metadata.set_status(TaskStatus::Running);
    metadata
        .update_step("plan", |step| {
            step.status = StepStatus::Running;
            step.error = None;
            step.completed_at = None;
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let outcome = runner.resume(&target, stopped.task_id).await.unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .map(|record| (record.sequence, record.step_id.as_str(), record.attempt))
            .collect::<Vec<_>>(),
        vec![(1, "plan", 1)]
    );
}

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
async fn difficulty_recovery_keeps_saved_plan_and_never_replays_uncertain_requests() {
    use crate::artifacts::PlanClassification;
    let (_temp, target) = temp_git_repo();
    let classification = || {
        FakeAction::json(difficulty_response(
            "medium",
            "Preserving the plan requires persistence. Test restart.",
        ))
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Preserve this plan".into())],
        ),
        (
            "plan_difficulty".into(),
            vec![classification(), classification()],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone()).with_rate_limit_reader(Arc::new(
        ScriptedRateLimitReader::with_checks([
            unknown_rate_limit(HarnessKind::Codex),
            unknown_rate_limit(HarnessKind::Codex),
            reached_rate_limit(HarnessKind::Codex),
        ]),
    ));
    // Isolate classification from threshold-driven follow-up steps.
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::Disabled,
    )
    .unwrap();
    let task = runner
        .start(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
        )
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    assert_eq!(task.status, TaskStatus::Stopped);
    assert_eq!(fake.calls(), ["plan"]);
    assert_eq!(
        store.read_metadata().unwrap().step_executions[0].difficulty,
        Some(PlanClassification::Pending)
    );
    let mut stopped = store.read_metadata().unwrap();
    let gap = time::Duration::hours(2);
    let plan = stopped.step_mut("plan").unwrap();
    plan.started_at = plan.started_at.map(|t| t - gap);
    plan.completed_at = plan.completed_at.map(|t| t - gap);
    let execution = &mut stopped.step_executions[0];
    execution.started_at -= gap;
    execution.completed_at = execution.completed_at.map(|t| t - gap);
    store.replace_metadata(&stopped).unwrap();
    crate::harness_config::update_role_profile(&target, HarnessRole::Classification, |p| {
        p.harness = HarnessKind::Antigravity;
    })
    .unwrap();
    let resumed = runner.resume(&target, task.task_id).await.unwrap();
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    let after = store.read_metadata().unwrap();
    let plan = after.step("plan").unwrap();
    assert_eq!(fake.requests()[1].harness, HarnessKind::Antigravity);
    assert_eq!(plan.harness, Some(HarnessKind::Codex));
    let execution = &after.step_executions[0];
    assert!(plan.total_elapsed_ms(OffsetDateTime::now_utc()) < 3_600_000);
    assert_eq!(plan.started_at, Some(execution.started_at));
    assert_eq!(plan.completed_at, execution.completed_at);
    let execution_root = store.root().join(&execution.execution_dir);
    assert!(execution_root.join("classification.md").is_file());
    assert!(!execution_root.join("classification-transcript.md").exists());
    let source = fs::read_to_string(execution_root.join("classification.md")).unwrap();
    let text = decoded_transcript_text(&source);
    assert!(text.contains("Classify plan.md"));
    assert_eq!(text.matches("Preserving the plan").count(), 1);
    assert!(!text.contains("\"difficulty\""));
    assert!(
        !fs::read_to_string(store.step_transcript_path("plan"))
            .unwrap()
            .contains("Preserving the plan")
    );
    let original = execution.difficulty.clone().unwrap();
    for state in [original, PlanClassification::Submitted] {
        store.remove_question("plan").unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.status = TaskStatus::Stopped;
        let plan = metadata.step_mut("plan").unwrap();
        plan.status = StepStatus::Running;
        plan.pending_question = None;
        plan.completed_at = None;
        metadata.step_executions[0].completed_at = None;
        metadata.step_executions[0].difficulty = Some(state.clone());
        store.replace_metadata(&metadata).unwrap();
        let resumed = runner.resume(&target, task.task_id).await.unwrap();
        assert_eq!(resumed.status, TaskStatus::WaitingForUser);
        let after = store.read_metadata().unwrap();
        assert_eq!(after.step_executions.len(), 1);
        assert_eq!(
            store.read_markdown_artifact("plan").unwrap(),
            "Preserve this plan"
        );
        if state == PlanClassification::Submitted {
            assert!(matches!(
                after.step_executions[0].difficulty,
                Some(PlanClassification::Skipped { .. })
            ));
        } else {
            assert_eq!(after.step_executions[0].difficulty, Some(state));
        }
    }
    // Startup found the artifact before Pending was persisted.
    store.remove_question("plan").unwrap();
    let plan = stopped.step_mut("plan").unwrap();
    plan.status = StepStatus::Failed;
    plan.artifact = None;
    stopped.step_executions[0].completed_at = None;
    stopped.step_executions[0].difficulty = None;
    store.replace_metadata(&stopped).unwrap();
    let resumed = runner.resume(&target, task.task_id).await.unwrap();
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan_difficulty", "plan_difficulty"]);
}

#[tokio::test]
async fn legacy_running_classification_resumes_with_streamed_repair_and_original_filename() {
    use crate::artifacts::{
        AuxiliaryTranscript, ClassificationFilename, TranscriptRequest, TranscriptStatus,
    };

    fn emit_semantic(request: &HarnessRequest, text: &str) {
        request
            .execution
            .output
            .event_sender
            .as_ref()
            .expect("event sender")
            .send(HarnessStreamEvent::SemanticTranscript {
                step_id: request.step_id.clone(),
                event: TranscriptEvent::agent(format!("{text}\n")),
            })
            .expect("semantic event receiver");
    }

    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![scripted_action(|_| {
                Ok(scripted_markdown_response("Legacy plan body"))
            })],
        ),
        (
            "plan_difficulty".into(),
            vec![
                scripted_action(|request| {
                    emit_semantic(&request, "streamed legacy attempt one");
                    Ok(scripted_invalid_json_response("not json"))
                }),
                scripted_action(|request| {
                    emit_semantic(&request, "streamed legacy attempt two");
                    scripted_json_response(json!({
                        "difficulty": "low",
                        "reason": "Legacy plan is local. Verify the file directly."
                    }))
                }),
            ],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters)
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::with_checks([
            unknown_rate_limit(HarnessKind::Codex),
            unknown_rate_limit(HarnessKind::Codex),
            reached_rate_limit(HarnessKind::Codex),
        ])));

    let task = runner
        .start(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
        )
        .await
        .unwrap();
    assert_eq!(task.status, TaskStatus::Stopped);
    assert_eq!(adapter.calls(), ["plan"]);
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    let mut stopped = store.read_metadata().unwrap();
    assert_eq!(
        stopped.step_executions[0].difficulty,
        Some(crate::artifacts::PlanClassification::Pending)
    );

    let next_invocation = store
        .read_harness_invocations("plan")
        .unwrap()
        .last()
        .map(|audit| audit.invocation_index + 1)
        .unwrap_or(1);
    let legacy = TranscriptRequest::Classification {
        invocation: next_invocation,
        filename: ClassificationFilename::LegacyTranscript,
    };
    let execution = stopped.latest_step_execution("plan").unwrap().clone();
    store
        .append_auxiliary_event(
            &execution,
            legacy,
            &TranscriptEvent::agent("Existing legacy activity\n"),
        )
        .unwrap();
    stopped
        .step_executions
        .iter_mut()
        .find(|candidate| candidate.sequence == execution.sequence)
        .unwrap()
        .transcripts
        .push(AuxiliaryTranscript {
            request: legacy,
            status: TranscriptStatus::Running,
        });
    let templates = &mut stopped.prompt_snapshot.as_mut().unwrap().templates;
    let mut legacy_prompt = templates.remove(crate::artifacts::NUMERIC_PROMPT).unwrap();
    legacy_prompt.template = "Original categorical prompt {{plan}}".into();
    templates.insert(crate::artifacts::LEGACY_PROMPT.into(), legacy_prompt);
    store.replace_metadata(&stopped).unwrap();

    let resumed = runner.resume(&target, task.task_id).await.unwrap();
    assert_eq!(resumed.status, TaskStatus::WaitingForUser);
    let metadata = store.read_metadata().unwrap();
    let execution = metadata.latest_step_execution("plan").unwrap();
    assert_eq!(execution.transcripts.len(), 1);
    assert_eq!(execution.transcripts[0].request, legacy);
    assert_eq!(execution.transcripts[0].status, TranscriptStatus::Completed);
    assert!(matches!(
        execution.difficulty,
        Some(crate::artifacts::PlanClassification::Classified { .. })
    ));
    let execution_root = store.root().join(&execution.execution_dir);
    assert!(!execution_root.join("classification.md").exists());
    let source = fs::read_to_string(execution_root.join("classification-transcript.md")).unwrap();
    let text = decoded_transcript_text(&source);
    for expected in [
        "Existing legacy activity",
        "streamed legacy attempt one",
        "streamed legacy attempt two",
        "Classification repair attempt",
        "Classification attempt 1 rejected: non-JSON output.",
        "Difficulty: 1–3/10",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in {text}");
    }
    assert_eq!(
        adapter.calls(),
        ["plan", "plan_difficulty", "plan_difficulty"]
    );
}

#[test]
fn fix_reconciles_interrupted_restore_after_verifying_saved_files() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let store = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata()?;
    let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
    fs::write(path.join("saved.txt"), "saved")?;
    task.steps[0].worktree = Some(path);
    store.replace_metadata(&task)?;
    blocked_worktree::reconcile(&store)?;
    let _lock = store.acquire_execution_lock()?;
    let mut task = store.read_metadata()?;
    task.worktree_recovery.as_mut().unwrap().restore_in_progress = true;
    store.replace_metadata(&task)?;
    let task = store.read_metadata()?;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(fix::reconcile_snapshot(&store, &task, &cancelled).is_err());
    assert!(
        store
            .read_metadata()?
            .worktree_recovery
            .unwrap()
            .restore_in_progress
    );
    fix::reconcile_snapshot(&store, &task, &CancellationToken::new())?;
    let task = store.read_metadata()?;
    let saved = task.worktree_recovery.as_ref().unwrap();
    assert!(!saved.restore_in_progress);
    assert!(actionable_blocked_task_recovery(&store, &task).is_some());
    assert_eq!(fs::read_to_string(saved.folder.join("saved.txt"))?, "saved");
    assert!(!target.join("saved.txt").exists());
    Ok(())
}

#[tokio::test]
async fn fix_strict_lifecycle_uses_durable_input_and_resumes_resolved_patch() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let store = create_stale_head_retry_limit_blocked_task(&target);
    let mut task = store.read_metadata()?;
    let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
    fs::write(path.join("README.md"), "original implementation\n")?;
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: vec![vec!["unused".into()]],
        },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )?;
    let mut steps = task.runtime_graph().unwrap().steps().to_vec();
    steps.insert(1, tests.clone());
    task.set_test_graph(WorkflowGraph::new(steps)?);
    task.steps.insert(
        1,
        blocked_step_metadata(&tests, StepStatus::Completed, None, None),
    );
    let command = write_test_script(
        &target,
        "check-resolution",
        "@echo off\r\nfindstr verified README.md\r\n",
        "grep verified README.md\n",
    );
    task.runtime_options = Some(TaskOptions::with_run_test_commands([(
        "tests".into(),
        vec![command],
    )]));
    store.write_final_patch(&GitRepo::diff_binary(&path)?)?;
    fs::write(path.join("README.md"), "partial conflict edits\n")?;
    fs::write(path.join("stray.txt"), "do not replay")?;
    task.step_mut("implement")?.worktree = Some(path);
    store.replace_metadata(&task)?;
    blocked_worktree::reconcile(&store)?;
    fs::write(target.join("README.md"), "upstream\n")?;
    commit_path(&target, "README.md", "advance");
    let original = store.read_metadata()?;
    let attempt = fix::local_attempt(
        &target,
        workflow_input(&target, "Fix"),
        &TaskOptions::for_diagnostic(crate::diagnostic::Origin::workflow(&original).unwrap()),
        &anyhow!("Explain failed"),
    )?;
    let rejected = ArtifactStore::open(&target, attempt.task_id)?;
    let resolver = fake_builtin_runner(Arc::new(FakeHarnessAdapter::with_actions([(
        "review_worktree_refresh_conflict_resolution".into(),
        vec![FakeAction::json_with_effects(
            json!({"resolved":true,"remaining_paths":[],"blocker":null,"summary":"Bad merge"}),
            [FakeEffect::write_file_and_stage(
                "README.md".into(),
                "wrong".into(),
            )],
        )],
    )])));
    let error = fix::recover(
        &resolver,
        &rejected,
        &store,
        &original,
        &TaskControl::default(),
        &|_| panic!(),
        &|_| {},
    )
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("Bad merge") && error.to_string().contains("exit 1"),
        "{error:#}"
    );
    assert_eq!(
        serde_json::to_value(store.read_metadata()?)?,
        serde_json::to_value(original)?
    );
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "review_worktree_refresh_conflict_resolution".into(),
            vec![scripted_action(|request| {
                assert!(!request.cwd.join("stray.txt").exists());
                assert!(
                    fs::read_to_string(request.cwd.join("README.md"))?
                        .contains("original implementation")
                );
                fs::write(request.cwd.join("README.md"), "verified resolution\n")?;
                crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                scripted_json_response(
                    json!({"resolved":true,"remaining_paths":[],"blocker":null,"summary":"Combined changes"}),
                )
            })],
        ),
        (
            "review".into(),
            vec![scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "verified resolution\n"
                );
                scripted_json_response(json!({"blockers":[]}))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );
    let ask = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata()?;
    task.worktree_recovery.as_mut().unwrap().restore_in_progress = true;
    store.replace_metadata(&task)?;
    let report = fix::recover(
        &runner,
        &ask,
        &store,
        &task,
        &TaskControl::default(),
        &|_| panic!("Unexpected review"),
        &|_| {},
    )
    .await?;
    assert!(report.contains("Combined changes"));
    assert!(
        report.contains("check-resolution") && report.contains("Passed"),
        "{report}"
    );
    let saved = store.read_metadata()?;
    assert_eq!(saved.status, TaskStatus::Stopped);
    assert_eq!(saved.step("review").unwrap().status, StepStatus::Pending);
    let patch = read_durable_task_patch(&store)?;
    assert!(patch.contains("verified resolution") && !patch.contains("stray.txt"));
    assert_eq!(patch, fix::restore_patch(&store, &saved)?);
    runner.resume(&target, task.id).await?;
    assert_eq!(
        adapter.calls(),
        ["review_worktree_refresh_conflict_resolution", "review"]
    );
    assert_eq!(fs::read_to_string(target.join("README.md"))?, "upstream\n");
    Ok(())
}

#[tokio::test]
async fn chat_worktree_edits_supersede_interrupted_preflight_on_resume() -> Result<()> {
    use crate::git::chat::Snapshot;
    for same_attempt in [true, false] {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target)?;
        let step =
            mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, vec![])?
                .with_harness_role(HarnessRole::WorkflowImplement);
        let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
            "implement".into(),
            vec![scripted_action(|request| {
                assert_eq!(fs::read_to_string(request.cwd.join("README.md"))?, "chat\n");
                scripted_json_response(json!({
                    "changed_files":[], "summary":"Done", "validation_summary":"Tests"
                }))
            })],
        )]));
        let tests = Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests { commands: vec![] },
            vec![step.id.clone()],
            StepMode::ReadOnly,
        )?;
        let runner = scripted_runner(
            Box::new(StepsWorkflow {
                steps: vec![step.clone(), tests],
            }),
            adapter.clone(),
        );
        let prepared = runner.prepare_start_with_options(
            "steps",
            workflow_input(&target, "implement"),
            1,
            TaskOptions::default(),
        )?;
        let store = ArtifactStore::open(&target, prepared.task_id)?;
        let submitted = store.acquire_execution_for_write("tests", Some(1))?;
        let mut meta = store.read_metadata()?;
        meta.step_mut("tests")?.attempts = 1;
        let slot = repo.acquire_pooled_worktree(meta.id, TASK_WORKTREE_STEP_ID)?;
        mark_step_running(&store, &mut meta, &step, &slot, Some(step.harness))?;
        fs::write(slot.join("README.md"), "old\n")?;
        let execution = store.latest_execution("implement")?;
        let retry = execution.root().join(RETRY_PREFLIGHT_PATCH);
        let old = GitRepo::diff_binary(&slot)?;
        crate::artifacts::write_atomic_text(&retry, &old)?;
        if !same_attempt {
            crate::artifacts::write_atomic_text(submitted.delivery_rework_patch_path(), &old)?;
            meta.step_mut("implement")?.reset_for_resume();
            meta.step_mut("implement")?
                .retry_state
                .delivery_rework_execution = Some(submitted.record().sequence);
            crate::artifacts::write_json(
                execution.root().join(PENDING_CONFLICT),
                &json!({
                    "worktree": slot, "target_head": repo.head_sha()?,
                    "conflicts": ["README.md"], "original_patch": old,
                    "apply": {"status_code":1, "stdout":"", "stderr":"conflict", "success":false}
                }),
            )?;
        }
        store.set_task_status(&mut meta, TaskStatus::Stopped)?;
        let initial = Snapshot::read(&slot)?;
        fs::write(slot.join("README.md"), "chat\n")?;
        let preview = Snapshot::read(&slot)?;
        let patch = preview.task_patch(&slot, &initial, None)?;
        blocked_worktree::save_snapshot(
            &store,
            &mut meta,
            &repo,
            Some(&preview),
            Some((&initial.head, &patch)),
        )?;
        assert!(retry.exists());
        blocked_worktree::finish_release(&store, &mut meta, &repo)?;
        assert!(!retry.exists());
        if !same_attempt {
            assert_eq!(
                fs::read_to_string(submitted.delivery_rework_patch_path())?,
                old
            );
        }
        assert_eq!(
            runner.resume(&target, meta.id).await?.status,
            TaskStatus::Completed
        );
        assert_eq!(adapter.calls(), ["implement"]);
        assert!(fs::read_to_string(store.final_patch_path())?.contains("+chat"));
    }
    Ok(())
}

#[tokio::test]
async fn fix_replays_saved_changes_without_consuming_the_recovery_snapshot() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let store = create_stale_head_retry_limit_blocked_task(&target);
    let mut task = store.read_metadata()?;
    let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
    fs::write(path.join("saved.txt"), "saved")?;
    task.step_mut("implement")?.worktree = Some(path);
    store.replace_metadata(&task)?;
    blocked_worktree::reconcile(&store)?;
    store.write_final_patch(&fix::restore_patch(&store, &store.read_metadata()?)?)?;
    let task = store.read_metadata()?;
    let folder = &task.worktree_recovery.as_ref().unwrap().folder;
    fs::write(target.join("unrelated.txt"), "advance")?;
    commit_path(&target, "unrelated.txt", "advance");
    let head = repo.head_sha()?;
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::default()));
    let ask = create_blocked_plan_checkpoint(&target);
    let summary = fix::repair::resolve(
        &runner,
        &ask,
        &store,
        &task,
        "review",
        &TaskControl::default(),
        &|_| panic!("Unexpected scope"),
        &|_| {},
    )
    .await?;
    assert!(summary.contains("replays cleanly"));
    assert_eq!(repo.head_sha()?, head);
    assert!(!target.join("saved.txt").exists());
    assert_eq!(fs::read_to_string(folder.join("saved.txt"))?, "saved");
    assert_eq!(store.read_metadata()?.status, TaskStatus::Blocked);
    // A paused replay takes precedence even if the durable patch is stale.
    let pending = PendingPatchConflict {
        worktree: folder.clone(),
        target_head: head,
        conflicts: vec!["saved.txt".into()],
        apply: crate::git::GitCommandOutput {
            status_code: Some(1),
            stdout: String::new(),
            stderr: "conflict".into(),
            success: false,
        },
        original_patch: Some(read_durable_task_patch(&store)?),
    };
    crate::artifacts::write_json(
        store
            .latest_execution("review")?
            .root()
            .join(PENDING_CONFLICT),
        &pending,
    )?;
    store.write_final_patch("stale input")?;
    fix::repair::resolve(
        &runner,
        &ask,
        &store,
        &task,
        "review",
        &TaskControl::default(),
        &|_| panic!(),
        &|_| {},
    )
    .await?;
    assert_eq!(
        read_durable_task_patch(&store)?,
        pending.original_patch.unwrap()
    );
    Ok(())
}

#[tokio::test]
async fn resume_restores_persisted_runtime_options() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_replan_minimum(
        &target,
        crate::harness_config::RefactorMinimum::High,
    )
    .unwrap();
    write_test_skill(&target, "runtime-skill");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::text("## Plan\n- restored".to_owned())],
    )]));
    let runner = fake_runner(Box::new(AskThenPlanWorkflow), fake.clone());
    let step_override = StepHarnessOverride {
        role_selection: None,
        follow_opencode_role: false,
        harness: Some(HarnessKind::FakeAntigravity),
        model: Some("runtime-model".to_owned()),
        effort: Some("high".to_owned()),
        codex_service_tier: None,
        codex_sandbox: Some(CodexSandboxMode::DangerFullAccess),
        approval_policy: Some(ApprovalPolicy::FullAccess),
        skill: Some(StepSkillOverride::Skill("runtime-skill".to_owned())),
    };
    let options = TaskOptions::with_step_harness_overrides([("plan".to_owned(), step_override)])
        .with_step_automation_overrides([("plan".to_owned(), StepAutomationMode::Automatic)])
        .with_automation(TaskAutomationMode::Automatic)
        .with_labels(["runtime".to_owned()])
        .with_serial(true);

    let waiting = runner
        .start_controlled_with_options(
            "ask_then_plan",
            workflow_input(&target, "test"),
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "continue"}),
    )
    .unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let request = fake.requests().pop().expect("plan request");
    assert_eq!(request.step_id, "plan");
    assert_eq!(request.harness, HarnessKind::FakeAntigravity);
    assert_eq!(request.options.model.as_deref(), Some("runtime-model"));
    assert_eq!(request.options.effort.as_deref(), Some("high"));
    assert_eq!(
        request.options.codex_sandbox,
        Some(CodexSandboxMode::DangerFullAccess)
    );
    assert_eq!(
        request.options.approval_policy,
        Some(ApprovalPolicy::FullAccess)
    );
    assert_eq!(request.skill.as_deref(), Some("runtime-skill"));
    let metadata = ArtifactStore::open(&target, waiting.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    // Fresh preparation froze the subtask threshold from project
    // configuration (xHigh when absent); resume preserved that frozen value.
    let mut expected = options;
    expected.subtasks_minimum = crate::harness_config::RefactorMinimum::XHigh;
    assert_eq!(metadata.runtime_options, Some(expected));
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
async fn queued_resume_reruns_failed_step_after_user_abort() {
    let (_temp, target) = temp_git_repo();
    let step = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_automation(StepAutomationMode::Manual);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![
            FakeAction::fail("aborted by user".into()),
            FakeAction::json(plan_value("recovered after resume")),
        ],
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
    let store = ArtifactStore::open(&target, stopped.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("aborted by user"))
    );

    mark_task_queued(&target, stopped.task_id);
    let waiting = runner.resume(&target, stopped.task_id).await.unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::WaitingForUser);
    assert_eq!(step.attempts, 2);
    assert!(step.error.is_none());

    accept_plan_approval(&target, stopped.task_id, "plan").unwrap();
    mark_task_queued(&target, stopped.task_id);
    let completed = runner.resume(&target, stopped.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "plan"]);
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let step = metadata.step("plan").unwrap();
    assert_eq!(step.status, StepStatus::Completed);
    assert!(step.error.is_none());
}

#[tokio::test]
async fn conflict_scope_recovers_saved_resolution_and_stops_before_tests() {
    let (_tmp, target, runner, store, fake) = scope_refresh_fixture("tests", false).await;
    let id = store.task_id();
    let ready = prepare_conflict_review_only(&target, id).unwrap();
    assert_eq!(ready.status, TaskStatus::WaitingForUser);
    assert_eq!(fake.calls().len(), 3);
    assert!(
        conflict_review_text(store.root(), &store.read_metadata().unwrap(), "tests")
            .unwrap()
            .contains("+updated")
    );
    dismiss_plan_approval(&target, id, "tests").unwrap();
    let dismissed = prepare_conflict_review_only(&target, id).unwrap();
    assert_eq!(dismissed.status, TaskStatus::Blocked);
    let metadata = store.read_metadata().unwrap();
    assert!(metadata.worktree_recovery.is_some());
    assert_eq!(
        pending_conflict_checkpoint(store.root(), &metadata),
        Some("tests")
    );
    assert!(
        conflict_review_text(store.root(), &metadata, "tests")
            .unwrap()
            .contains("+updated")
    );
    assert_eq!(fake.calls().len(), 3);
    accept_plan_approval(&target, id, "tests").unwrap();
    let done = runner.resume(&target, id).await.unwrap();
    assert_eq!(
        done.status,
        TaskStatus::Completed,
        "{:?}",
        store.read_metadata().unwrap().step("tests").unwrap().error
    );
    assert_eq!(fake.calls().len(), 3);
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("updated")
    );
    assert_eq!(
        fs::read_to_string(target.join("unrelated.rs")).unwrap(),
        "original\n"
    );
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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_resumes_reconstructed_conflicts_without_reapplying() {
    check_git_step_pause(true).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resumed_git_tests_keep_saved_commands_and_partial_batch_transcript() {
    let fixture = start_manual_git_conflict_checkpoint(false).await;
    let task_id = fixture.waiting.task_id;
    let store = ArtifactStore::open(&fixture.target, task_id).unwrap();
    let mut saved: Value = read_json(store.metadata_path()).unwrap();
    let git = saved["graph"]["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|step| step["id"] == "git")
        .unwrap();
    git["kind"]["tool"]["commands"] = json!([
        passing_test_command(&fixture.target),
        ["forgra-missing-post-conflict-command"]
    ]);
    saved["runtime_options"]["run_test_commands"] = json!({});
    crate::artifacts::write_json(store.metadata_path(), &saved).unwrap();

    accept_plan_approval(&fixture.target, task_id, "git").unwrap();
    fixture
        .runner
        .resume(&fixture.target, task_id)
        .await
        .unwrap();
    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("git", 1)).unwrap();
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .unwrap();
    let tests: Vec<_> = events
        .iter()
        .filter(|event| event.metadata().method.as_deref() == Some("forgra/test-command"))
        .collect();
    assert!(tests.len() >= 4, "{tests:?}");
    assert_eq!(tests[0].status(), Some("running"));
    assert_eq!(tests[1].status(), Some("completed"));
    assert!(tests[1].body().contains("passing check"));
    assert_eq!(
        tests[2].command(),
        Some("forgra-missing-post-conflict-command")
    );
    assert_eq!(tests[2].status(), Some("running"));
    assert_eq!(tests[3].item_id(), tests[2].item_id());
    assert_eq!(tests[3].status(), Some("failed"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn idle_recovery_is_internal_to_invocation_and_preserves_mutating_edits() {
    let (_temp, target) = temp_git_repo();
    let note = "[forgra] Fake Codex idle recovery 1/1: simulated recovery.\n";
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
                [
                    FakeEffect::write_file(
                        "README.md".into(),
                        "changed after idle recovery\n".into(),
                    ),
                    FakeEffect::idle_recovery_note(note.to_owned()),
                ],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake.clone());

    let outcome = runner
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

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "implement", "review"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let audit = store.read_harness_invocations("implement").unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].idle_recoveries, 1);
    assert_eq!(audit[0].idle_recovery_notes, vec![note.trim().to_owned()]);
    let (_stdout, stderr) = store.read_logs("implement").unwrap();
    assert!(stderr.contains("simulated recovery"));
    let transcript = decoded_transcript_text(
        &fs::read_to_string(store.step_transcript_path("implement")).unwrap(),
    );
    assert!(transcript.contains("simulated recovery"));
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("changed after idle recovery"));
}

#[tokio::test]
async fn difficulty_subtasks_failed_publication_keeps_submitted_record() -> Result<()> {
    use crate::artifacts::{PlanClassification, TranscriptStatus};
    let (_temp, target) = temp_git_repo();
    let mut response = difficulty_response("low", "Edit one key. Verify the cache.");
    response["subtasks"] = json!([]);
    response["no_split_reason"] = json!("One local change.");
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("Edit the cache".into())],
        ),
        ("plan_difficulty".into(), vec![FakeAction::json(response)]),
    ]));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let prepared = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "request"),
        1,
        TaskOptions::default(),
    )?;
    let store = ArtifactStore::open(&target, prepared.task_id)?;
    let guard = set_before_persist_fault_hook(|path| {
        if path.ends_with("task.json")
            && let Ok(bytes) = fs::read(path)
            && let Ok(saved) = serde_json::from_slice::<TaskMetadata>(&bytes)
            && let Some(e) = saved.latest_step_execution("plan")
            && e.difficulty == Some(PlanClassification::Submitted)
            && e.transcripts
                .last()
                .is_some_and(|t| t.status == TranscriptStatus::Completed)
        {
            bail!("injected assessment publication failure")
        }
        Ok(())
    });
    let err = runner
        .start_prepared(&target, prepared.task_id, TaskControl::default())
        .await
        .unwrap_err();
    drop(guard);
    assert!(
        format!("{err:#}").contains("injected assessment publication failure"),
        "{err:#}"
    );
    let saved = store.read_metadata()?;
    assert_eq!(
        saved.step_executions[0].difficulty,
        Some(PlanClassification::Submitted)
    );
    assert!(!store.question_path("plan").exists());
    assert_eq!(fake.calls(), ["plan", "plan_difficulty"]);
    Ok(())
}
