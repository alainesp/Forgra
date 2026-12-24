use super::*;

#[tokio::test]
async fn plan_approval_models_survive_resume_rework_and_retry() -> Result<()> {
    use plan_models::{Change, Submission};
    for (pinned, revised) in [(true, false), (false, false), (false, true)] {
        let (_temp, target) = temp_git_repo();
        if revised {
            crate::harness_config::update_replan_minimum(
                &target,
                crate::harness_config::RefactorMinimum::Low,
            )?;
        }
        let approval = if revised { "replan" } else { "plan" };
        let accepted = if revised {
            "Edit revised file"
        } else {
            "Edit file"
        };
        // Discovery omits the built-in model selected at approval.
        let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
            {"value":"other","efforts":["low"]}
        ]}}}))?;
        crate::harness_catalog::save_tui_model_catalog(&target, &catalog)?;
        crate::harness_config::update_review_effort(
            &target,
            crate::harness_config::ReviewReworkEffort::AlwaysHigher,
        )?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("plan".into(), vec![FakeAction::text("Edit file".into())]),
            ("replan".into(), vec![FakeAction::text(accepted.into())]),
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
                    implementation_edit("new.txt", "first"),
                    implementation_edit("new.txt", "second"),
                ],
            ),
            (
                "review".into(),
                vec![
                    FakeAction::json(
                        json!({"blockers":[{"impact":"high","issue":"Fix the file."}]}),
                    ),
                    FakeAction::json(json!({"blockers":[]})),
                    FakeAction::json(json!({"blockers":[]})),
                ],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone())
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        let options = TaskOptions::default()
            .with_serial(true)
            .with_step_harness_override(
                "implement".into(),
                StepHarnessOverride {
                    harness: Some(HarnessKind::Antigravity),
                    skill: Some(StepSkillOverride::Skill("source-skill".into())),
                    ..Default::default()
                },
            )
            .with_step_harness_override(
                "review".into(),
                StepHarnessOverride {
                    role_selection: Some(crate::task_options::RoleSelection::ByDifficulty),
                    harness: Some(HarnessKind::Codex),
                    model: Some("saved-manual".into()),
                    ..Default::default()
                },
            )
            .with_step_automation_overrides([("implement".into(), StepAutomationMode::Automatic)]);
        let task = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "request"),
                1,
                TaskControl::default(),
                options,
            )
            .await?;
        let id = task.task_id;
        let store = ArtifactStore::open(&target, id)?;
        let initial = store.read_metadata()?;
        let plan = initial.latest_step_execution("plan").unwrap();
        let mut changes: Vec<_> = plan
            .forecast
            .iter()
            .cloned()
            .map(|mut selection| {
                selection.harness = HarnessKind::Codex;
                selection.model = Some("gpt-6.3-astra".into());
                selection.effort = Some("medium".into());
                Change { selection, pinned }
            })
            .collect();
        let mut retained = changes[1].selection.clone();
        retained.model = Some("saved-manual".into());
        plan_models::preview(&target, &initial)
            .unwrap()
            .validate(&retained)?;
        if revised {
            // Commit Review on the original Plan, then edit only Implement on Replan.
            let review = changes.pop().unwrap();
            assert_eq!(review.selection.step, "review");
            accept_with_models(
                &target,
                id,
                "plan",
                CheckpointSource::Command,
                Some(Submission {
                    revision: None,
                    refactor: Some(false),
                    sequence: plan.sequence,
                    markdown: "Edit file",
                    changes: &[review],
                }),
            )?;
            runner.resume(&target, id).await?;
        }
        let before = store.read_metadata()?;
        let accept = |sequence, changes: &[Change]| {
            accept_with_models(
                &target,
                id,
                approval,
                CheckpointSource::Command,
                Some(Submission {
                    revision: before
                        .latest_step_execution("replan")
                        .map(|e| (e.sequence, "Edit file")),
                    refactor: None,
                    sequence,
                    markdown: accepted,
                    changes,
                }),
            )
        };
        let mut choices = plan_models::preview(&target, &before).unwrap();
        if revised {
            let review = choices
                .expected
                .iter()
                .find(|s| s.step == "review")
                .unwrap();
            assert_eq!(review.model.as_deref(), Some("gpt-6.3-astra"));
            assert_eq!(
                before.runtime_options.as_ref().unwrap().refactor_override,
                Some(false)
            );
        }
        for row in choices
            .original
            .iter_mut()
            .chain(&mut choices.expected)
            .chain(&mut choices.defaults)
        {
            row.effort = Some("retired".into());
        }
        for row in choices
            .original
            .iter()
            .chain(&choices.expected)
            .chain(&choices.defaults)
        {
            if !choices.efforts(row).is_empty() {
                assert!(choices.validate(row).is_err());
            }
        }
        assert!(!before.pinned_skill_sources.contains_key("implement"));
        let err = accept(plan.sequence, &changes).unwrap_err();
        assert!(format!("{err:#}").contains("source-skill"), "{err:#}");
        write_test_skill(&target, "source-skill");
        assert!(accept(plan.sequence + 1, &changes).is_err());
        changes[0].selection.model = Some("not-an-offered-model".into());
        assert!(accept(plan.sequence, &changes).is_err());
        changes[0].selection.model = Some("gpt-6.3-astra".into());
        {
            let _fault = set_before_persist_fault_hook(|path| {
                if path.ends_with("task.json") {
                    anyhow::bail!("injected approval failure");
                }
                Ok(())
            });
            assert!(accept(plan.sequence, &changes).is_err());
        }
        let unchanged = store.read_metadata()?;
        assert_eq!(unchanged.runtime_options, before.runtime_options);
        assert!(unchanged.step(approval).unwrap().pending_question.is_some());
        accept(plan.sequence, &changes)?;
        let saved = store.read_metadata()?;
        assert!(saved.step(approval).unwrap().pending_question.is_none());
        assert_eq!(saved.pinned_skill_sources["implement"].name, "source-skill");
        assert!(saved.runtime_options.unwrap().is_serial());
        runner.resume(&target, id).await?;
        let pending = store.read_metadata()?;
        let review = serde_json::from_value(store.read_artifact("review")?)?;
        submit_review_rework(
            &target,
            id,
            "review",
            ReviewSubmission {
                model: None,
                effort: None,
                checkpoint: &ReviewCheckpoint::new(&pending, "review", review).unwrap(),
                selected_indices: &[0],
                feedback: "fix it",
            },
        )?;
        runner.resume(&target, id).await?;
        runner.retry_step(&target, id, "review").await?;
        let requests = fake.requests();
        for step in ["implement", "review", "rework-1"] {
            let calls: Vec<_> = requests.iter().filter(|c| c.step_id == step).collect();
            assert_eq!(calls.len(), if step == "review" { 3 } else { 1 }, "{step}");
            for call in calls {
                assert!(
                    call.prompt.contains(accepted),
                    "{step} lost the accepted plan"
                );
                assert_eq!(call.options.model.as_deref(), Some("gpt-6.3-astra"));
                assert_eq!(
                    call.options.effort.as_deref(),
                    Some(if !pinned && step == "rework-1" {
                        "high"
                    } else {
                        "medium"
                    })
                );
            }
        }
        assert_eq!(
            store
                .read_metadata()?
                .latest_step_execution("plan")
                .unwrap()
                .forecast,
            plan.forecast
        );
    }
    Ok(())
}

#[tokio::test]
async fn fix_verified_rework_respects_manual_and_auto_approval() -> Result<()> {
    for (mode, revert) in [
        (StepAutomationMode::Manual, false),
        (StepAutomationMode::Automatic, false),
        (StepAutomationMode::Manual, true),
        (StepAutomationMode::Automatic, true),
    ] {
        let (_temp, target) = temp_git_repo();
        let baseline = fs::read_to_string(target.join("README.md"))?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("refactor".into(), vec![empty_implementation()]),
            ("plan".into(), vec![FakeAction::text("Edit file".into())]),
            (
                "implement".into(),
                vec![implementation_edit("README.md", "broken")],
            ),
            (
                "rework-1".into(),
                vec![
                    implementation_edit("README.md", "still broken").with_usage(5, 42),
                    if revert {
                        implementation_edit("README.md", &baseline)
                    } else {
                        FakeAction::json_with_effects(
                            json!({"changed_files":[],"summary":"Repaired","validation_summary":"Tests"}),
                            [
                                FakeEffect::write_file("README.md".into(), "fixed".into()),
                                FakeEffect::write_file(
                                    "additional.txt".into(),
                                    "extra change".into(),
                                ),
                            ],
                        )
                    },
                ],
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone());
        let check = if revert {
            write_test_script(
                &target,
                "check-revert",
                "@echo off\r\ngit diff --quiet HEAD -- README.md\r\n",
                "git diff --quiet HEAD -- README.md\n",
            )
        } else {
            write_test_script(
                &target,
                "check-repair",
                "@echo off\r\nfindstr fixed README.md\r\n",
                "grep fixed README.md\n",
            )
        };
        let options = TaskOptions::with_run_test_commands([("tests".into(), vec![check])])
            .with_step_automation_overrides([
                ("plan".into(), StepAutomationMode::Automatic),
                ("implement".into(), mode),
                ("tests".into(), StepAutomationMode::Manual),
            ]);
        let task = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "request"),
                1,
                TaskControl::default(),
                options,
            )
            .await?;
        let store = ArtifactStore::open(&target, task.task_id)?;
        if mode == StepAutomationMode::Manual {
            accept_plan_approval(&target, task.task_id, "implement")?;
            runner.resume(&target, task.task_id).await?;
        }
        dismiss_plan_approval(&target, task.task_id, "tests")?;
        for _ in 0..3 {
            store.append_test_rework_from_value(
                "tests",
                "implement",
                "",
                true,
                store.read_artifact("tests")?,
            )?;
        }
        if mode == StepAutomationMode::Automatic {
            let mut task = store.read_metadata()?;
            task.status = TaskStatus::Failed;
            task.step_mut("tests")?.status = StepStatus::Failed;
            store.replace_metadata(&task)?;
            fs::write(target.join("advance.txt"), "unrelated")?;
            commit_path(&target, "advance.txt", "advance");
        }
        let original = store.read_metadata()?;
        let origin = crate::diagnostic::Origin::workflow(&original).unwrap();
        let diagnostic = fix::local_attempt(
            &target,
            workflow_input(&target, "Fix"),
            &TaskOptions::for_diagnostic(origin),
            &anyhow!("Explain failed"),
        )?;
        let rejected = ArtifactStore::open(&target, diagnostic.task_id)?;
        let failed = fix::recover(
            &runner,
            &rejected,
            &store,
            &original,
            &TaskControl::default(),
            &|_| panic!("Unexpected scope"),
            &|_| {},
        )
        .await;
        let failure = failed.unwrap_err().to_string();
        for expected in [
            "failed verification",
            "Edited file",
            "README.md",
            "Failed",
            "exit 1",
        ] {
            assert!(failure.contains(expected), "{failure}");
        }
        assert_eq!(
            serde_json::to_value(store.read_metadata()?)?,
            serde_json::to_value(&original)?
        );
        let rejected_execution = rejected.latest_execution("rework-1")?;
        assert!(rejected_execution.harness_invocations_path().is_file());
        assert_eq!(
            rejected
                .read_metadata()?
                .step("ask")
                .unwrap()
                .usage
                .tokens_written,
            42
        );
        assert_eq!(store.test_reworks_for_step("tests")?.len(), 3);
        let ask = create_blocked_plan_checkpoint(&target);
        let progress = std::sync::Mutex::new(Vec::new());
        // Change the icon after the original failure, before the staged repair.
        let mode = match mode {
            StepAutomationMode::Manual => StepAutomationMode::Automatic,
            StepAutomationMode::Automatic => StepAutomationMode::Manual,
        };
        let report = fix::recover(
            &runner,
            &ask,
            &store,
            &original,
            &live_control(&[("implement", mode)]),
            &|review| {
                assert!(review.markdown.contains("additional.txt"));
                assert!(review.markdown.contains("extra change"));
                review.approve.try_send(()).unwrap();
            },
            &|stage| progress.lock().unwrap().push(stage),
        )
        .await?;
        assert!(
            (revert || report.contains("Repaired") && report.contains("additional.txt"))
                && report.contains("Passed"),
            "{report}"
        );
        assert_eq!(
            *progress.lock().unwrap(),
            ["Verifying", "Fixing", "Verifying"]
        );
        let saved = store.read_metadata()?;
        assert_eq!(
            fake.calls()
                .iter()
                .filter(|id| id.as_str() == "rework-1")
                .count(),
            2
        );
        assert_eq!(store.test_reworks_for_step("tests")?.len(), 4);
        assert_eq!(saved.active_implementation(), "rework-1");
        assert_eq!(saved.graph, original.graph);
        assert_eq!(saved.runtime_options, original.runtime_options);
        if revert {
            assert!(saved.no_change().is_some());
            assert!(!store.final_patch_path().exists());
            if mode == StepAutomationMode::Manual {
                accept_plan_approval(&target, task.task_id, "rework-1")?;
            }
            assert_eq!(
                runner.resume(&target, task.task_id).await?.status,
                TaskStatus::Completed
            );
            assert_eq!(
                store.read_metadata()?.step("tests").unwrap().status,
                StepStatus::Skipped
            );
            continue;
        }
        assert_eq!(saved.step("tests").unwrap().status, StepStatus::Pending);
        assert_eq!(
            saved.step_executions.len(),
            original.step_executions.len() + 1
        );
        assert_eq!(
            saved.status,
            if mode == StepAutomationMode::Manual {
                TaskStatus::Blocked
            } else {
                TaskStatus::Stopped
            }
        );
        assert_eq!(
            fs::read_to_string(saved.worktree_recovery.unwrap().folder.join("README.md"))?,
            "fixed"
        );
        assert_eq!(
            fs::read_to_string(original.worktree_recovery.unwrap().folder.join("README.md"))?,
            "broken"
        );
        if mode == StepAutomationMode::Manual {
            accept_plan_approval(&target, task.task_id, "rework-1")?;
        }
        runner.resume(&target, task.task_id).await?;
        assert_eq!(store.read_artifact("tests")?["passed"], true);
        assert_eq!(store.read_metadata()?.active_implementation(), "rework-1");
    }
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn auto_review_reworks_interrupted_review_passes_before_limit() -> Result<()> {
    use crate::harness_config::{AutoReviewReworks, update_auto_review_reworks};
    let (_temp, target) = temp_git_repo();
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[3])?;
    let blocked =
        || FakeAction::json(json!({"blockers":[{"impact":"high","issue":"missing tests"}]}));
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        ("refactor".into(), vec![empty_implementation()]),
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "implement".into(),
            vec![
                implementation_edit("README.md", "first"),
                implementation_edit("README.md", "second"),
                implementation_edit("README.md", "third"),
            ],
        ),
        (
            "review".into(),
            vec![
                blocked(),
                FakeAction::wait_until_cancelled(),
                blocked(),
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
    let token = CancellationToken::new();
    let run = runner.start_controlled_with_options(
        "plan_implement_review",
        workflow_input(&target, "request"),
        1,
        TaskControl {
            cancellation_token: token.clone(),
            ..Default::default()
        },
        TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
    );
    tokio::pin!(run);
    let stopped = loop {
        tokio::select! {
            outcome = &mut run => break outcome?,
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if fake.calls().iter().filter(|step| *step == "review").count() == 2 {
                    token.cancel();
                }
            }
        }
    };
    assert_eq!(stopped.status, TaskStatus::Stopped);
    let store = ArtifactStore::open(&target, stopped.task_id)?;
    let mut metadata = store.read_metadata()?;
    metadata.set_status(TaskStatus::Running);
    metadata.update_step("review", |step| {
        step.status = StepStatus::Running;
        step.error = None;
    })?;
    store.replace_metadata(&metadata)?;
    update_auto_review_reworks(&target, AutoReviewReworks::ALL[0])?;
    let completed = runner.resume(&target, stopped.task_id).await?;
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(store.review_reworks_for_step("implement")?.len(), 2);
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn auto_review_reworks_numbered_limits_and_manual_resume() -> Result<()> {
    use crate::harness_config::{AutoReviewReworks, update_auto_review_reworks};
    for limit in AutoReviewReworks::ALL {
        let (_temp, target) = temp_git_repo();
        update_auto_review_reworks(&target, limit)?;
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            ("refactor".into(), vec![empty_implementation()]),
            ("plan".into(), vec![FakeAction::text("Edit file".into())]),
            (
                "implement".into(),
                (0..limit.count() + 2)
                    .map(|i| implementation_edit("README.md", &format!("edit {i}")))
                    .collect(),
            ),
            (
                "review".into(),
                (0..limit.count() + 2)
                    .map(|_| {
                        FakeAction::json(
                            json!({"blockers":[{"impact":"high","issue":"missing tests"}]}),
                        )
                    })
                    .collect(),
            ),
        ]));
        let runner = fake_builtin_runner(fake.clone())
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        let task = runner
            .start_controlled_with_options(
                "plan_implement_review",
                workflow_input(&target, "request"),
                1,
                TaskControl::default(),
                TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
            )
            .await?;
        let id = task.task_id;
        let store = ArtifactStore::open(&target, id)?;
        let before = store.read_metadata()?;
        assert_eq!(
            before.step("review").unwrap().status,
            StepStatus::WaitingForUser
        );
        let records = store.review_reworks_for_step("implement")?;
        assert_eq!(records.len(), limit.count());
        assert!(records.iter().all(|r| r.automatic));
        for i in 1..=limit.count() {
            assert!(fake.calls().contains(&format!("rework-{i}")));
        }
        update_auto_review_reworks(&target, AutoReviewReworks::ALL[3])?;
        let review = serde_json::from_value(store.read_artifact("review")?)?;
        submit_review_rework(
            &target,
            id,
            "review",
            ReviewSubmission {
                model: None,
                effort: None,
                checkpoint: &ReviewCheckpoint::new(&before, "review", review).unwrap(),
                selected_indices: &[0],
                feedback: "",
            },
        )?;
        runner.resume(&target, id).await?;
        let after = store.read_metadata()?;
        assert_eq!(
            after.step("review").unwrap().status,
            StepStatus::WaitingForUser
        );
        let records = store.review_reworks_for_step("implement")?;
        assert_eq!(records.len(), limit.count() + 1);
        assert_eq!(
            records.iter().filter(|r| r.automatic).count(),
            limit.count()
        );
    }
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn review_automatic_reworks_once_then_continues() {
    let (_temp, target) = temp_git_repo();
    crate::harness_config::update_review_effort(
        &target,
        crate::harness_config::ReviewReworkEffort::AlwaysHigher,
    )
    .unwrap();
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
                        "fixed review\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(
                    json!({"blockers": [{"impact":"low","issue":"optional defect"}, {"impact": "medium", "issue": "README.md:1 still describes the blocked behavior."}]}),
                ),
                FakeAction::json(json!({"blockers": [{"impact":"low","issue":"optional defect"}]})),
            ],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Use review fix"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let completed = runner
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

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "review", "implement", "review", "git"]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let review_reworks = store.review_reworks_for_step("implement").unwrap();
    assert_eq!(review_reworks.len(), 1);
    assert!(review_reworks[0].automatic);
    assert_eq!(
        review_reworks[0].feedback,
        "[MEDIUM] README.md:1 still describes the blocked behavior."
    );
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert_eq!(
        prompt
            .matches("README.md:1 still describes the blocked behavior.")
            .count(),
        1
    );
    assert!(prompt.contains("blocked"));
    assert!(prompt.contains("Limit edits to the supplied feedback"));
    assert!(!prompt.contains("Fix confirmed variants"));
    assert!(!prompt.contains("optional defect"));
    assert_eq!(review_reworks[0].selected_indices, Some(vec![1]));
    let decision = review_reworks[0].effort.as_ref().unwrap();
    assert_eq!(decision.baseline.as_deref(), Some("medium"));
    assert_eq!(decision.requested.as_deref(), Some("high"));
    let metadata = store.read_metadata().unwrap();
    let exec = metadata.latest_step_execution("implement").unwrap();
    assert_eq!(exec.review_effort.as_deref(), Some(decision));
    assert_eq!(
        exec.invocation.as_ref().unwrap().requested_effort,
        decision.requested
    );
    let requests = fake.requests();
    assert_eq!(requests[2].options.effort, requests[4].options.effort);
    assert_eq!(
        review_reworks[0].review["blockers"][0]["issue"],
        "optional defect"
    );
    assert!(!prompt.contains("Past review feedback to avoid repeating"));
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("fixed review")
    );
    assert_archived_attempt_contains(&store, "implement", 1, "prompt.md", "## Plan");
    assert_archived_attempt_contains(&store, "implement", 1, "output.json", "not run");
    assert_archived_attempt_contains(&store, "implement", 1, "patch.patch", "needs review");
    assert_archived_attempt_contains(&store, "review", 1, "output.json", "blocked");
    assert_archived_attempt_label(&store, "implement", 1, "patch.patch");
    let git_audit = store.read_harness_invocations("git").unwrap();
    assert_eq!(git_audit.len(), 1);
    assert_eq!(git_audit[0].step_id, "git");
    assert_eq!(git_audit[0].role, Some(HarnessRole::Git));
    assert_eq!(
        git_audit[0].requested_model.as_deref(),
        Some("gpt-6.3-astra")
    );
    assert_eq!(git_audit[0].requested_effort.as_deref(), Some("low"));
    assert_eq!(git_audit[0].status, HarnessInvocationStatus::Completed);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn cargo_fmt_check_failure_automatically_reworks_unformatted_rust() {
    let (_temp, target, options) = crate_with_format_check();
    let corrected = "pub fn answer() -> u8 {\n    42\n}\n";
    let (runner, fake) = builtin_with_edits(vec![
        implementation_edit("src/lib.rs", UNFORMATTED_RUST),
        implementation_edit("src/lib.rs", corrected),
    ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "add function"),
            1,
            TaskControl::default(),
            options.with_automation(TaskAutomationMode::Automatic),
        )
        .await
        .unwrap();
    assert_eq!(task.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "plan_difficulty",
            "implement",
            "rework-1",
            "review",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    assert_archived_attempt_contains(&store, "implement", 1, "patch.patch", UNFORMATTED_RUST);
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 1);
    assert!(reworks[0].automatic);
    assert_eq!(reworks[0].tests["passed"], false);
    let stdout = reworks[0].tests["commands"][0]["stdout"].as_str().unwrap();
    assert!(stdout.contains(UNFORMATTED_RUST.trim_end()), "{stdout}");
    let patch = fs::read_to_string(store.patch_path("rework-1")).unwrap();
    let expected = "+pub fn answer() -> u8 {\n+    42\n+}";
    assert!(patch.contains(expected), "{patch}");
    assert_eq!(store.read_artifact("tests").unwrap()["passed"], true);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn failed_tests_automatically_rework_implementation_once() {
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
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "first implementation\n".into(),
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
                        "tests fixed\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Fix tests"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let completed = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![flaky_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "implement", "review", "git"]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 1);
    assert!(reworks[0].automatic);
    assert_eq!(reworks[0].tests["passed"], false);
    assert!(
        reworks[0].tests["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("first failed stdout"))
    );
    assert!(reworks[0].feedback.is_empty());
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert!(prompt.contains("## Rework feedback"));
    assert!(prompt.contains("first failed stderr"));
    assert_eq!(store.read_artifact("tests").unwrap()["passed"], true);
    assert_archived_attempt_contains(&store, "implement", 1, "prompt.md", "## Plan");
    assert_archived_attempt_contains(&store, "implement", 1, "output.json", "not run");
    assert_archived_attempt_contains(
        &store,
        "implement",
        1,
        "patch.patch",
        "first implementation",
    );
    assert_archived_attempt_contains(&store, "tests", 1, "output.json", "first failed stdout");
    assert_archived_attempt_label(&store, "tests", 1, "output.json");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn failed_tests_automatically_rework_twice_then_pass_without_confirmation() {
    let (_temp, target) = temp_git_repo();
    let implementation = |text: &str| {
        FakeAction::json_with_effects(
            json!({
                "changed_files": [],
                "summary": "implementation complete",
                "validation_summary": "not run"
            }),
            [FakeEffect::write_file("README.md".into(), text.into())],
        )
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                implementation("initial implementation\n"),
                implementation("clippy fixed\n"),
                implementation("formatting fixed\n"),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Fix clippy and formatting",
            ))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let completed = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![consecutive_failure_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "implement",
            "implement",
            "review",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 2);
    assert!(reworks.iter().all(|rework| rework.automatic));
    assert!(
        reworks[0].tests["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("clippy failed stdout"))
    );
    assert!(
        reworks[1].tests["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("formatting failed stdout"))
    );
    assert!(!store.question_path("tests").exists());
    assert_eq!(store.read_artifact("tests").unwrap()["passed"], true);
    let requests = fake.requests();
    assert!(requests[2].prompt.contains("clippy failed stderr"));
    assert!(requests[3].prompt.contains("formatting failed stderr"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn failed_tests_automatic_rework_allows_three_then_opens_one_checkpoint() {
    let (_temp, target) = temp_git_repo();
    let implementation = |text: &str| {
        FakeAction::json_with_effects(
            json!({
                "changed_files": [],
                "summary": "implementation complete",
                "validation_summary": "not run"
            }),
            [FakeEffect::write_file("README.md".into(), text.into())],
        )
    };
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            vec![
                implementation("implementation 1\n"),
                implementation("implementation 2\n"),
                implementation("implementation 3\n"),
                implementation("implementation 4\n"),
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
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![always_failing_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        ["plan", "implement", "implement", "implement", "implement"]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 3);
    assert!(reworks.iter().all(|rework| rework.automatic));
    let question: QueuedUserQuestion = read_json(store.question_path("tests")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { ref step } if step == "tests"
    ));
    assert!(
        question
            .question
            .split("\n\n")
            .any(|paragraph| paragraph == AUTOMATIC_TEST_REWORK_PAUSED_NOTICE),
        "{}",
        question.question
    );
    let question_files = metadata
        .step_executions
        .iter()
        .filter(|execution| execution.step_id == "tests")
        .map(|execution| {
            fs::read_dir(store.root().join(&execution.execution_dir))
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("question-"))
                .count()
        })
        .sum::<usize>();
    assert_eq!(question_files, 1);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_implement_retry_context_preserves_tests_rework_feedback() {
    let (_temp, target) = temp_git_repo();
    const PLAN: &str =
        "# Approved plan for 70458735\nPreserve the literal Implementation retry context: heading.";
    let plan = markdown_plan_step("plan", HarnessKind::FakeCodex, Vec::new()).unwrap();
    let mut implement = mutating_step::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        vec!["plan".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    implement.retries.process_retries = 1;
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let fix = |text: &str| {
        FakeAction::json_with_effects(
            json!({
                "changed_files": [], "summary": "updated readme", "validation_summary": "checked"
            }),
            [FakeEffect::write_file("README.md".into(), text.into())],
        )
    };
    let adapter = Arc::new(FakeHarnessAdapter::with_actions([
        ("plan".into(), vec![FakeAction::text(PLAN.into())]),
        (
            "implement".into(),
            vec![
                fix("initial edit"),
                FakeAction::fail("rework process disconnected".into()),
                fix("tests fixed"),
            ],
        ),
    ]));
    let runner = fake_runner(
        Box::new(StepsWorkflow {
            steps: vec![plan, implement, tests],
        }),
        adapter.clone(),
    );

    let completed = runner
        .start_controlled_with_options(
            "steps",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![passing_test_command(&target), flaky_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        ["plan", "implement", "implement", "implement"]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let requests = adapter.requests();
    let catalog = PromptCatalog::load_for_target(&target).unwrap();
    let (_, contract) = catalog
        .definition("workflow.plan_implement_review.implement")
        .unwrap()
        .default_template
        .split_once("## Output Contract\n")
        .unwrap();
    let initial = &requests[1].prompt;
    assert!(initial.starts_with(&format!("{PLAN}\n\n## Output Contract\n{contract}")));
    for attempt in [2, 3] {
        let saved = fs::read_to_string(archived_attempt_file(
            &store,
            "implement",
            attempt,
            "prompt.md",
        ))
        .unwrap();
        for prompt in [&saved, &requests[attempt as usize].prompt] {
            let mut previous = None;
            for text in [
                PLAN,
                "## Output Contract",
                contract,
                "## Rework feedback",
                "1 of 2 workflow test command(s) failed",
                "flaky-check.",
                "(exit 1)",
                "first failed stdout",
                "first failed stderr",
            ] {
                assert_eq!(prompt.matches(text).count(), 1, "{text} in {prompt}");
                let pos = prompt.find(text).unwrap();
                assert!(previous.is_none_or(|prev| prev < pos));
                previous = Some(pos);
            }
            assert!(!prompt.contains("passing check"));
            assert!(!prompt.contains("passing-check"));
            assert_eq!(
                prompt.matches("rework process disconnected").count(),
                usize::from(attempt == 3)
            );
            if attempt == 3 {
                assert!(prompt.find("rework process disconnected") > previous);
            }
        }
    }
    let rework = store.latest_test_rework("implement").unwrap().unwrap();
    assert!(
        rework.tests["commands"][0]["stdout"]
            .as_str()
            .unwrap()
            .contains("passing check")
    );
}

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

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn retrying_tests_checkpoint_reworks_implementation_with_failed_test_feedback() {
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
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "first implementation\n".into(),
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
                        "still failing\n".into(),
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
                        "second automatic rework\n".into(),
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
                        "third automatic rework\n".into(),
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
                        "retry tests fix\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Fix tests retry"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "tests".to_owned(),
                vec![failing_test_command_until_pass(
                    &target,
                    "budget-exhausting-check",
                    4,
                )],
            )]),
        )
        .await
        .unwrap();
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    reject_plan_approval(&target, waiting.task_id, "tests", "retry failed tests").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "implement",
            "implement",
            "implement",
            "implement",
            "review",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 4);
    assert!(reworks[0].automatic);
    assert!(reworks[1].automatic);
    assert!(reworks[2].automatic);
    assert!(!reworks[3].automatic);
    assert_eq!(reworks[3].feedback, "retry failed tests");
    assert!(
        reworks[3].tests["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("persistent failed stdout"))
    );
    let prompt = fs::read_to_string(store.prompt_path("implement")).unwrap();
    assert!(prompt.contains("## Rework feedback"));
    assert!(prompt.contains("persistent failed stderr"));
    assert_eq!(store.read_artifact("tests").unwrap()["passed"], true);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn delivery_test_rework_replays_submitted_patch_and_preserves_interrupted_edits() -> Result<()>
{
    exercise_delivery_test_rework().await
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn conflict_scope_post_tests_cannot_change_original_conflicted_file() {
    let f = start_git_resolution(false, true).await;
    let id = f.waiting.task_id;
    let store = ArtifactStore::open(&f.target, id).unwrap();
    write_test_script(
        &f.target,
        "manual-git-conflict-check",
        "@echo off\r\necho changed>README.md\r\nexit /b 0\r\n",
        "echo changed > README.md\nexit 0\n",
    );
    accept_plan_approval(&f.target, id, "git").unwrap();
    let blocked = f.runner.resume(&f.target, id).await.unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    let metadata = store.read_metadata().unwrap();
    assert!(
        metadata
            .step("git")
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("resolution changed after review")
    );
    assert!(!store.final_patch_path().exists());
    assert!(accept_plan_approval(&f.target, id, "git").is_err());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_post_conflict_tests_rework_once_then_waits() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join(".forgra/git-check-first-pass");
    let command = recording_test_command(&target, "git-post-conflict-fail", &marker, true);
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
                        "implementation\n".into(),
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
                        "post-conflict test rework\n".into(),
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
                        "post-conflict test rework 2\n".into(),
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
                        "post-conflict test rework 3\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git_conflict_resolution".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }),
                [FakeEffect::write_file_and_stage(
                    "README.md".into(),
                    "resolved but failing tests\n".into(),
                )],
            )],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
        }),
        fake.clone(),
    );
    let options = TaskOptions::with_run_test_commands([("tests".to_owned(), vec![command])]);

    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options.clone(),
        )
        .await
        .unwrap();
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "implement",
            "implement",
            "implement"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let tests = metadata.step("tests").unwrap();
    assert_eq!(tests.status, StepStatus::WaitingForUser);
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::Pending);
    assert!(
        git.auxiliary_artifacts
            .iter()
            .any(|artifact| artifact.label == "post_conflict_tests.json")
    );
    let post_conflict_tests: RunTestsResult =
        read_latest_auxiliary_json(&store, "git", "post_conflict_tests.json");
    assert!(!post_conflict_tests.passed);
    let question: QueuedUserQuestion = read_json(store.question_path("tests")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { step } if step == "tests"
    ));
    assert!(
        question
            .question
            .contains(AUTOMATIC_TEST_REWORK_PAUSED_NOTICE)
    );
    let reworks = store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 3);
    assert!(reworks.iter().all(|rework| rework.automatic));
    assert!(
        reworks[0].tests["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("second run failed"))
    );
    assert!(!store.artifact_path("git").exists());
}

#[test]
fn review_selection_validates_inherited_opencode_before_recording_rework() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_review_checkpoint(&target);
    let mut meta = store.read_metadata()?;
    meta.runtime_options = Some(TaskOptions::with_step_harness_overrides([(
        "implement".into(),
        StepHarnessOverride {
            harness: Some(HarnessKind::OpenCode),
            model: Some("provider/custom".into()),
            ..Default::default()
        },
    )]));
    let mut input = workflow_input(&target, "inspect");
    input.image_attachments.push(HarnessImageAttachment {
        name: "image.png".into(),
        path: "attachments/image.png".into(),
        mime_type: "image/png".into(),
        width: 1,
        height: 1,
        size_bytes: 1,
    });
    meta.input = Some(input);
    store.replace_metadata(&meta)?;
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
                selected_indices: &[],
                feedback: "note",
            },
        )
    };
    let catalog = |model, modality| {
        crate::harness_catalog::save_tui_model_catalog(
            &target,
            &serde_json::from_value(json!({"harnesses":{"opencode":{"models":[
                {"value":model,"efforts":["low"],"input_modalities":[modality]}
            ]}}}))?,
        )
    };
    catalog("provider/other", "image")?;
    assert!(
        submit(None)
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
    catalog("provider/custom", "text")?;
    assert!(submit(None).unwrap_err().to_string().contains("text-only"));
    catalog("provider/custom", "image")?;
    for effort in [None, Some("low")] {
        let error = submit(effort).unwrap_err();
        assert!(
            error.to_string().contains("forgra trust opencode"),
            "{error:#}"
        );
    }
    assert!(store.latest_review_rework("implement")?.is_none());
    assert_eq!(store.read_metadata()?.runtime_options, meta.runtime_options);
    crate::opencode_trust::trust_opencode_repository_only(&target)?;
    submit(Some("low"))?;
    Ok(())
}

#[test]
fn numbered_rework_recovers_before_history_and_respects_acceptance() -> Result<()> {
    for (source, value) in [
        (
            "tests",
            json!({"passed":false,"summary":"failed","commands":[]}),
        ),
        (
            "review",
            json!({"blockers":[{"impact":"high","issue":"fix"}]}),
        ),
    ] {
        let (_temp, target) = temp_git_repo();
        let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::default()));
        let task = runner.prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskOptions::default()
                .with_step_automation_overrides([(source.into(), StepAutomationMode::Manual)]),
        )?;
        let control = live_control(&[
            (source, StepAutomationMode::Automatic),
            ("implement", StepAutomationMode::Automatic),
        ]);
        let store = ArtifactStore::open(&target, task.task_id)?;
        let mut metadata = store.read_metadata()?;
        let choice = crate::task_options::RepairModel {
            harness: HarnessKind::Antigravity,
            model: "Gemini Argon".into(),
        };
        metadata
            .runtime_options
            .as_mut()
            .unwrap()
            .repair_models
            .insert("implement".into(), choice.clone());
        store.replace_metadata(&metadata)?;
        let output = HarnessOutput::Json(value);
        let budget = if source == "tests" { 3 } else { 1 };
        for attempt in 1..=budget + 1 {
            let active = metadata.active_implementation().to_owned();
            let graph = metadata.runtime_graph().unwrap();
            metadata.step_mut(&active)?.status = StepStatus::Completed;
            metadata.step_mut(&active)?.attempts = 1;
            metadata.record_step_execution_start(&active, 1, OffsetDateTime::now_utc());
            metadata.set_status(TaskStatus::Stopped);
            let step = graph.step(source).unwrap();
            mark_step_running(&store, &mut metadata, step, &target, None)?;
            complete_step(&store, &mut metadata, step, &output)?;
            // Interrupt before the runner decides between rework and approval.
            let (_, saved, _, _) =
                runner.load_existing_workflow(&target, task.task_id, &control)?;
            let expected = format!("rework-{}", attempt.min(budget));
            assert_eq!(saved.active_implementation(), expected);
            let opts = restore_task_options(&saved);
            let runtime = saved.runtime_graph().unwrap();
            let repair = runtime.step(&expected).unwrap();
            let resolve = |control: &TaskControl, options: &TaskOptions| {
                control
                    .decision(&saved.workflow_id, repair, options)
                    .automation
            };
            assert_eq!(resolve(&control, &opts), StepAutomationMode::Automatic);
            assert_eq!(
                resolve(&TaskControl::default(), &opts),
                StepAutomationMode::Manual
            );
            assert_eq!(
                resolve(
                    &control,
                    &opts.clone().with_automation(TaskAutomationMode::Manual)
                ),
                StepAutomationMode::Manual
            );
            assert_eq!(
                resolve(
                    &live_control(&[("implement", StepAutomationMode::Manual)]),
                    &opts.clone().with_automation(TaskAutomationMode::Automatic)
                ),
                StepAutomationMode::Automatic
            );
            let role = selected_role(repair, &opts, &saved);
            let mut original = opts.clone();
            original.repair_models.clear();
            assert_eq!(role, selected_role(repair, &original, &saved));
            let profile = resolved_step_harness_profile(
                repair,
                role,
                &opts,
                &ForgraConfig::default(),
                &HarnessCatalog::with_static_fallbacks(),
            );
            assert_eq!(profile.harness, choice.harness);
            assert_eq!(profile.model.as_ref(), Some(&choice.model));
            metadata = saved;
        }
        assert_eq!(metadata.status, TaskStatus::WaitingForUser);
        if source == "tests" {
            assert_eq!(store.automatic_test_reworks_with_sequence()?.len(), budget);
            accept_plan_approval(&target, task.task_id, source)?;
        } else {
            assert_eq!(store.review_reworks_for_step("implement")?.len(), 1);
            override_blocking_review_approval(&target, task.task_id, source)?;
        }
        let (_, saved, _, _) = runner.load_existing_workflow(&target, task.task_id, &control)?;
        assert_eq!(saved.active_implementation(), format!("rework-{budget}"));
        assert_eq!(saved.step(source).unwrap().status, StepStatus::Completed);
    }
    Ok(())
}

#[tokio::test]
async fn numbered_rework_recovers_automatic_send_backs_and_pending_failure() -> Result<()> {
    use crate::artifacts::ReworkTrigger;

    let (_temp, target) = temp_git_repo();
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::default()));
    let task = runner.prepare_start_with_options(
        "plan_implement_review",
        workflow_input(&target, "request"),
        1,
        TaskOptions::default().with_automation(TaskAutomationMode::Automatic),
    )?;
    let store = ArtifactStore::open(&target, task.task_id)?;
    let mut metadata = store.read_metadata()?;
    let frozen = metadata.graph.clone();
    for (source, trigger, next) in [
        ("tests", ReworkTrigger::Tests, "rework-1"),
        ("review", ReworkTrigger::Review, "rework-2"),
    ] {
        let active = metadata.active_implementation().to_owned();
        for id in [active.as_str(), source] {
            metadata.step_mut(id)?.status = StepStatus::Completed;
            metadata.step_mut(id)?.attempts = 1;
            metadata.record_step_execution_start(id, 1, OffsetDateTime::now_utc());
        }
        metadata.set_status(TaskStatus::Stopped);
        store.replace_metadata(&metadata)?;
        let sequence = metadata.latest_step_execution(source).unwrap().sequence;
        // Leave only the append-only request, as if the reset write was interrupted.
        if source == "tests" {
            store.append_test_rework_from_value(
                source,
                &active,
                "",
                true,
                json!({"passed":false,"summary":"failed","commands":[]}),
            )?;
        } else {
            store.record_review_rework(
                source,
                &active,
                "fix",
                true,
                json!({"blockers":[{"impact":"high","issue":"fix"}]}),
                None,
                None,
            )?;
            let error = runner
                .retry_step(&target, task.task_id, &active)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("historical rework step"));
        }
        for _ in 0..2 {
            let (_, saved, graph, _) =
                runner.load_existing_workflow(&target, task.task_id, &TaskControl::default())?;
            assert_eq!(saved.graph, frozen);
            assert_eq!(saved.active_implementation(), next);
            assert!(graph.step(next).is_some());
            assert_eq!(saved.step(source).unwrap().status, StepStatus::Pending);
            let origin = saved.step(next).unwrap().retry_state.rework.unwrap();
            assert_eq!((origin.trigger, origin.execution), (trigger, sequence));
            metadata = saved;
        }
    }
    assert_eq!(store.automatic_test_reworks_with_sequence()?.len(), 1);
    assert_eq!(store.review_reworks_for_step("implement")?.len(), 1);

    let graph = metadata.runtime_graph().unwrap();
    let step = graph.step("rework-2").unwrap();
    mark_step_running(&store, &mut metadata, step, &target, None)?;
    queue_failure_checkpoint(&store, &mut metadata, step, "failed")?;
    // Simulate losing the status write after the question pointer was saved.
    metadata.step_mut(&step.id)?.status = StepStatus::Running;
    metadata.set_status(TaskStatus::Stopped);
    store.replace_metadata(&metadata)?;
    let (_, saved, _, _) =
        runner.load_existing_workflow(&target, task.task_id, &TaskControl::default())?;
    assert_eq!(saved.status, TaskStatus::WaitingForUser);
    assert_eq!(
        saved.step(&step.id).unwrap().status,
        StepStatus::WaitingForUser
    );
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn numbered_rework_checkpoint_rejection_preserves_previous_rounds() -> Result<()> {
    let (_temp, target) = temp_git_repo();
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
                implementation_edit("README.md", "legacy attempt"),
                implementation_edit("README.md", "one"),
            ],
        ),
        (
            "rework-1".into(),
            vec![implementation_edit("README.md", "two")],
        ),
        (
            "rework-2".into(),
            vec![implementation_edit("README.md", "three")],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone());
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            TaskOptions::default(),
        )
        .await?;
    let id = task.task_id;
    accept_plan_approval(&target, id, "plan")?;
    runner.resume(&target, id).await?;
    let store = ArtifactStore::open(&target, id)?;
    store.append_step_retry_feedback("implement", "obsolete feedback")?;
    runner.retry_step(&target, id, "implement").await?;
    let initial = store.read_metadata()?;
    assert_eq!(initial.active_implementation(), "implement");
    reject_plan_approval(&target, id, "implement", "")?;
    let first = store.read_metadata()?;
    assert_eq!(first.active_implementation(), "rework-1");
    assert_eq!(first.step("rework-1").unwrap().attempts, 0);
    runner.resume(&target, id).await?;
    assert!(
        !fake
            .requests()
            .last()
            .unwrap()
            .prompt
            .contains("obsolete feedback")
    );
    dismiss_plan_approval(&target, id, "rework-1")?;
    let dismissed = store.read_metadata()?;
    assert!(dismissed.step("rework-1").unwrap().error.is_some());
    reject_plan_approval(&target, id, "rework-1", "fix the second version")?;
    let saved = store.read_metadata()?;
    let previous = saved.step("rework-1").unwrap();
    assert_eq!(previous.status, StepStatus::Completed);
    assert!(previous.error.is_none());
    assert_eq!(saved.graph, initial.graph);
    assert_eq!(saved.active_implementation(), "rework-2");
    assert!(runner.retry_step(&target, id, "rework-1").await.is_err());
    assert!(answer_user_step(&target, id, "rework-1", json!("stale")).is_err());
    runner.resume(&target, id).await?;
    let latest = store.read_metadata()?;
    assert_eq!(
        latest.step("rework-2").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(
        latest.step("implement").unwrap().usage,
        initial.step("implement").unwrap().usage
    );
    for (step, attempts) in [("implement", 2), ("rework-1", 1), ("rework-2", 1)] {
        assert_eq!(latest.step(step).unwrap().attempts, attempts);
        assert!(store.patch_path(step).is_file());
    }
    assert!(
        fake.requests()
            .last()
            .unwrap()
            .prompt
            .contains("fix the second version")
    );
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn review_rework_waits_for_implement_approval_before_tests_and_fresh_review() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan_difficulty".into(),
            vec![FakeAction::json(difficulty_response(
                "low",
                "Edit a file. Verify it.",
            ))],
        ),
        ("refactor".into(), vec![empty_implementation()]),
        ("plan".into(), vec![FakeAction::text("Edit file".into())]),
        (
            "implement".into(),
            vec![
                implementation_edit("README.md", "first"),
                FakeAction::fail("unsupported effort low".into()),
                implementation_edit("README.md", "revised"),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(json!({"blockers": [
                    {"impact":"low","issue":"skipped issue"},
                    {"impact":"high","issue":"selected issue"}
                ]})),
                FakeAction::json(json!({"blockers":[]})),
            ],
        ),
    ]));
    let runner = fake_builtin_runner(fake.clone())
        .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "request"),
            1,
            TaskControl::default(),
            TaskOptions::with_step_harness_overrides([(
                "implement".to_owned(),
                StepHarnessOverride {
                    approval_policy: Some(ApprovalPolicy::ProviderAuto),
                    effort: Some("medium".to_owned()),
                    ..Default::default()
                },
            )]),
        )
        .await?;
    let id = task.task_id;
    for step in ["plan", "implement"] {
        accept_plan_approval(&target, id, step)?;
        runner.resume(&target, id).await?;
    }
    let store = ArtifactStore::open(&target, id)?;
    let before = store.read_metadata()?;
    let review = serde_json::from_value(store.read_artifact("review")?)?;
    // Simulate capabilities changing after a valid submission.
    let mut catalog = HarnessCatalog::with_static_fallbacks();
    let mut models = catalog
        .selectable_models_for_harness(HarnessKind::Codex, Some(HarnessRole::ImplementMedium));
    for m in &mut models {
        m.efforts.push("obsolete".into());
    }
    catalog
        .harnesses
        .entry(HarnessKind::Codex)
        .or_default()
        .models = models;
    crate::harness_catalog::save_tui_model_catalog(&target, &catalog)?;
    submit_review_rework(
        &target,
        id,
        "review",
        ReviewSubmission {
            model: Some(&crate::task_options::RepairModel {
                harness: HarnessKind::Codex,
                model: "gpt-6.2-sol".into(),
            }),
            effort: Some("obsolete"),
            checkpoint: &ReviewCheckpoint::new(&before, "review", review).unwrap(),
            selected_indices: &[1],
            feedback: "operator note",
        },
    )?;
    crate::harness_catalog::save_tui_model_catalog(
        &target,
        &HarnessCatalog::with_static_fallbacks(),
    )?;
    assert!(automatic_review_rework_budget_available(
        &store,
        "implement",
        "review",
        1
    )?);
    runner.resume(&target, id).await?;
    let question = read_queued_user_question(&store, "rework-1")?;
    assert_eq!(question.options[0].label, "Auto");
    assert!(question.options.iter().any(|o| o.label == "low"));
    answer_user_step(&target, id, "implement", json!({"answer":"low"}))?;
    runner.resume(&target, id).await?;
    let question = read_queued_user_question(&store, "rework-1")?;
    assert_eq!(question.options[0].label, "Auto");
    assert!(!question.options.iter().any(|o| o.label == "low"));
    answer_user_step(&target, id, "rework-1", json!({"answer":"Auto"}))?;
    assert_eq!(
        store.step_user_answers("rework-1")?.last().unwrap().kind,
        StepUserAnswerKind::ReviewEffort
    );
    runner.resume(&target, id).await?;
    let pending = store.read_metadata()?;
    assert_eq!(
        pending.step("rework-1").unwrap().status,
        StepStatus::WaitingForUser
    );
    for step in ["tests", "review"] {
        assert_eq!(pending.step(step).unwrap().status, StepStatus::Pending);
    }
    let calls = fake.requests();
    let edit = calls.last().unwrap();
    for call in calls.iter().filter(|call| call.step_id == "rework-1") {
        assert_eq!(
            call.options.approval_policy,
            Some(ApprovalPolicy::ProviderAuto)
        );
        assert_eq!(call.effective_approval, ApprovalPolicy::ProviderAuto);
    }
    assert_eq!(edit.options.model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(edit.options.effort.as_deref(), Some("medium"));
    assert_eq!(edit.harness_role, Some(HarnessRole::ImplementMedium));
    let repair = pending.latest_step_execution("rework-1").unwrap();
    let request = repair.requests.last().unwrap();
    assert_eq!(request.selection.role, edit.harness_role);
    assert_eq!(request.selection.effort, edit.options.effort);
    assert_eq!(request.selection.rework, repair.review_effort);
    assert!(request.selection.manual);
    assert!(!edit.prompt.contains("selected effort unavailable"));
    assert!(edit.prompt.contains("[HIGH] selected issue\noperator note"));
    assert!(edit.prompt.contains("Limit edits to the supplied feedback"));
    assert!(!edit.prompt.contains("skipped issue"));
    accept_plan_approval(&target, id, "rework-1")?;
    runner.resume(&target, id).await?;
    let after = store.read_metadata()?;
    let rerun: Vec<_> = after.step_executions[before.step_executions.len()..]
        .iter()
        .map(|e| e.step_id.as_str())
        .collect();
    assert_eq!(rerun, ["rework-1", "tests", "review"]);
    assert_eq!(store.read_artifact("review")?, json!({"blockers":[]}));
    Ok(())
}

#[test]
fn repeated_manual_review_rework_prompt_uses_current_round() {
    let (_temp, target) = temp_utf8_dir();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let review = read_only_step::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        vec!["implement".into()],
    )
    .unwrap();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests { commands: vec![] },
        vec!["implement".into()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement.clone(), tests, review]).unwrap();
    let mut metadata =
        TaskMetadata::new("review_prompt", target.clone(), None, TaskKind::Workflow, 1);
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact(
            "review",
            &json!({"blockers": [{"impact":"high","issue":"older full review JSON should stay out"}]}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .append_review_rework("review", "implement", "first manual reviewer feedback")
        .unwrap();
    let tests = json!({
        "passed": false, "summary": "two failed tests", "commands": [
            {"command": ["build"], "status_code": 3, "success": false, "stdout": "", "stderr": "build failed"},
            {"command": ["lint"], "status_code": null, "success": false, "stdout": "lint failed", "stderr": ""},
            {"command": ["pass"], "status_code": 0, "success": true, "stdout": "history only", "stderr": ""}
        ]
    });
    store
        .write_artifact("tests", &tests, &json!({"type": "object"}))
        .unwrap();
    store
        .append_test_rework("tests", "implement", "check operator note", false)
        .unwrap();
    let prompt = render_prompt(&implement, &graph, &store).unwrap();
    assert!(prompt.ends_with("## Rework feedback\ncheck operator note\n\ntwo failed tests\n\nbuild (exit 3)\nstderr:\nbuild failed\n\nlint (no exit code)\nstdout:\nlint failed"));
    assert!(!prompt.contains("first manual reviewer feedback"));
    assert!(!prompt.contains("history only"));
    store
        .write_artifact(
            "review",
            &json!({"blockers": [{"impact":"high","issue":"latest full review JSON should appear"}]}),
            &json!({"type": "object"}),
        )
        .unwrap();
    store
        .append_review_rework("review", "implement", "second manual reviewer feedback")
        .unwrap();

    let prompt = render_prompt(&implement, &graph, &store).unwrap();
    assert_eq!(prompt.matches("## Rework feedback").count(), 1);
    assert!(prompt.contains("Fix confirmed variants"));
    assert_eq!(prompt.matches("second manual reviewer feedback").count(), 1);
    assert_eq!(
        prompt
            .matches("latest full review JSON should appear")
            .count(),
        1
    );
    assert!(!prompt.contains("first manual reviewer feedback"));
    assert!(!prompt.contains("older full review JSON should stay out"));
    assert!(!prompt.contains("two failed tests"));

    let mut catalog = PromptCatalog::load_for_target(&target).unwrap();
    let test_id = "callsite.task.tests_rework";
    let review_id = "callsite.task.review_rework";
    let save = |catalog: &mut PromptCatalog, id, template: &str| {
        let warnings = catalog.validate_draft(id, template).unwrap();
        catalog
            .save_override(
                id,
                template.to_owned(),
                crate::prompt_catalog::warning_acknowledgments(template, &warnings),
            )
            .unwrap();
    };
    save(
        &mut catalog,
        test_id,
        "{{prompt}}\nSaved tests: {{tests_result}}",
    );
    save(
        &mut catalog,
        review_id,
        "{{prompt}}\nSaved review: {{review_result}}\nHistory: {{review_history}}",
    );
    let snapshot = catalog.snapshot_for_steps("review_prompt", graph.steps());
    metadata = store.read_metadata().unwrap();
    metadata.prompt_snapshot = Some(Box::new(snapshot.clone()));
    store.replace_metadata(&metadata).unwrap();
    save(&mut catalog, review_id, "{{prompt}}\nLater project edit");
    let frozen = render_prompt(&implement, &graph, &store).unwrap();
    assert!(frozen.contains("Saved review: {"));
    assert!(frozen.contains("### Review rework #1\nfirst manual reviewer feedback"));
    assert!(!frozen.contains("Later project edit"));
    assert!(!frozen.contains("Saved tests:"));
    store
        .append_test_rework("tests", "implement", "", true)
        .unwrap();
    let frozen = render_prompt(&implement, &graph, &store).unwrap();
    assert!(frozen.contains("Saved tests: {"));
    assert!(frozen.contains("history only"));
    assert!(!frozen.contains("Saved review:"));
}

#[tokio::test]
async fn run_options_run_tests_command_override_executes_override() {
    let (_temp, target) = temp_git_repo();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(CommandWorkflow) as Box<dyn Workflow>]).unwrap(),
        HarnessAdapterMap::new(),
    );
    let test_binary = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let outcome = runner
        .start_controlled_with_options(
            "command_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "run_tests".to_owned(),
                vec![vec![test_binary, "--help".to_owned()]],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let result = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_artifact("run_tests")
        .unwrap();
    assert_eq!(result["commands"][0]["command"][1], "--help");
    assert_eq!(result["passed"], true);
}

#[tokio::test]
async fn run_tests_artifact_redacts_command_stdout_stderr() {
    let (_temp, target) = temp_git_repo();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(CommandWorkflow) as Box<dyn Workflow>]).unwrap(),
        HarnessAdapterMap::new(),
    );
    let mut command = write_test_script(
        &target,
        "secret-run-test",
        r#"@echo off
echo stdout SERVICE_TOKEN=workflow-secret-value
echo stderr Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz1234567890 1>&2
exit /b 1
"#,
        r#"echo "stdout SERVICE_TOKEN=workflow-secret-value"
echo "stderr Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz1234567890" >&2
exit 1
"#,
    );
    command.push("--auth-token=workflow-arg-secret".to_owned());

    let outcome = runner
        .start_controlled_with_options(
            "command_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([("run_tests".to_owned(), vec![command])]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let result = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_artifact("run_tests")
        .unwrap();
    let command = result["commands"][0]["command"].as_array().unwrap();
    assert_eq!(
        command.last().unwrap().as_str(),
        Some("--auth-token=[REDACTED]")
    );
    assert!(
        result["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("SERVICE_TOKEN=[REDACTED]"))
    );
    assert!(
        result["commands"][0]["stderr"]
            .as_str()
            .is_some_and(|stderr| stderr.contains("Authorization: Bearer [REDACTED]"))
    );
    let persisted = serde_json::to_string(&result).unwrap();
    for secret in [
        "workflow-secret-value",
        "workflow-arg-secret",
        "ghp_abcdefghijklmnopqrstuvwxyz1234567890",
    ] {
        assert!(!persisted.contains(secret), "{persisted}");
    }
}

#[tokio::test]
async fn run_tests_zero_timeout_uses_default_deadline() {
    let (_temp, target) = temp_git_repo();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(CommandWorkflow) as Box<dyn Workflow>]).unwrap(),
        HarnessAdapterMap::new(),
    );

    let outcome = runner
        .start_controlled_with_options(
            "command_workflow",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "run_tests".to_owned(),
                vec![passing_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let result = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_artifact("run_tests")
        .unwrap();
    assert_eq!(result["passed"], true);
    assert!(
        result["commands"][0]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("passing check"))
    );
}

#[tokio::test]
async fn run_tests_timeout_retries_once_then_waits_and_kills_command() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join("timeout-marker.txt");
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(TestTimeoutWorkflow {
            timeout: Duration::from_secs(1),
        }) as Box<dyn Workflow>])
        .unwrap(),
        HarnessAdapterMap::new(),
    );

    let outer_timeout = if cfg!(windows) {
        // The workflow intentionally launches and times out this test command twice. Under full
        // Windows suite load, process creation can consume enough wall time that a 30s
        // guard flakes before the workflow reaches its user-waiting state.
        Duration::from_secs(90)
    } else {
        Duration::from_secs(30)
    };

    let outcome = tokio::time::timeout(
        outer_timeout,
        runner.start_controlled_with_options(
            "test_timeout",
            WorkflowInput {
                user_prompt: "test".into(),
                target: target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            TaskOptions::with_run_test_commands([(
                "run_tests".to_owned(),
                vec![delayed_marker_test_command(
                    &target,
                    "timeout-check",
                    &marker,
                    5,
                )],
            )]),
        ),
    )
    .await
    .expect("runner returned before outer test timeout")
    .unwrap();

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    assert!(!marker.exists());
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let question: QueuedUserQuestion = read_json(store.question_path("run_tests")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Failure { step } if step == "run_tests"
    ));
    let retries = store.failure_retries_for_step("run_tests").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("workflow tests timed out"));
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("run_tests").unwrap();
    assert_eq!(step.status, StepStatus::WaitingForUser);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("workflow tests timed out"))
    );
}

#[cfg(windows)]
#[tokio::test]
async fn run_tests_timeout_kills_windows_descendant_process() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join("timeout-descendant-marker.txt");
    let command = windows_descendant_marker_test_command(
        &target,
        "timeout-descendant-check",
        &marker,
        1300,
        Some(2500),
    );
    let commands = vec![command];
    let cancellation_token = CancellationToken::new();

    let error = tokio::time::timeout(
        Duration::from_secs(3),
        run_test_commands(
            &target,
            &commands,
            &cancellation_token,
            &ProjectCommandEnvironment::default(),
            TestRunOptions::workflow(Duration::from_secs(1)),
            |_| Ok(()),
        ),
    )
    .await
    .expect("test command timeout should return before outer timeout")
    .unwrap_err();

    assert!(error.to_string().contains("workflow tests timed out"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!marker.exists());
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

#[tokio::test]
async fn run_tests_cancellation_stops_run_and_drops_command() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join("cancel marker.txt");
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(CommandWorkflow) as Box<dyn Workflow>]).unwrap(),
        HarnessAdapterMap::new(),
    );
    let cancellation_token = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: cancellation_token.clone(),
        ..TaskControl::default()
    };
    let (script, body, interpreter) = if cfg!(windows) {
        (
            target.join("cancel check.ps1"),
            "param($Marker)\n\
             Set-Content -LiteralPath $Marker -Value started\n\
             Start-Sleep -Seconds 30\n\
             Set-Content -LiteralPath $Marker -Value finished\n",
            vec![
                "powershell",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ],
        )
    } else {
        (
            target.join("cancel check.sh"),
            "echo started > \"$1\"\nsleep 30\necho finished > \"$1\"\n",
            vec!["sh"],
        )
    };
    fs::write(&script, body).unwrap();
    let mut command: Vec<String> = interpreter.into_iter().map(str::to_owned).collect();
    command.push(script.to_string());
    command.push(marker.to_string());
    let run = runner.start_controlled_with_options(
        "command_workflow",
        WorkflowInput {
            user_prompt: "test".into(),
            target: target.clone(),
            input: None,
            image_attachments: Vec::new(),
        },
        1,
        control,
        TaskOptions::with_run_test_commands([("run_tests".to_owned(), vec![command])]),
    );
    tokio::pin!(run);
    let wait_for_command = async {
        while !fs::read_to_string(&marker).is_ok_and(|state| state.trim() == "started") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        result = &mut run => panic!("workflow returned before cancellation: {result:?}"),
        ready = tokio::time::timeout(Duration::from_secs(30), wait_for_command) => {
            ready.expect("test command started");
        }
    }
    cancellation_token.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("runner returned after cancellation")
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(fs::read_to_string(marker).unwrap().trim(), "started");
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let step = metadata.step("run_tests").unwrap();
    let transcript = fs::read_to_string(store.attempt_transcript_artifact_path("run_tests", 1))
        .expect("tests step wrote semantic transcript");
    let events = crate::artifacts::decode_transcript_events(&transcript)
        .unwrap()
        .expect("semantic transcript events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].status(), Some("running"));
    assert_eq!(events[1].status(), Some("failed"));
    assert!(events[1].body().contains("aborted by user"));
    assert_eq!(step.status, StepStatus::Failed);
    assert!(
        step.error
            .as_deref()
            .is_some_and(|error| error.contains("aborted by user"))
    );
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
