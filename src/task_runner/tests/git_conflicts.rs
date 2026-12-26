use super::*;

#[test]
fn blocked_git_conflict_recovery_accepts_existing_resume_path() {
    let (_temp, target) = temp_git_repo();
    let store = create_blocked_git_conflict_checkpoint(&target);
    fs::remove_file(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .update_step("git", |step| {
            step.auxiliary_artifacts
                .push(crate::artifacts::StepAuxiliaryArtifact {
                    label: "conflict_resolution_output.json".to_owned(),
                    path: "artifacts/git-conflict_resolution_output.json".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                });
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    let outcome = accept_plan_approval(&target, store.task_id(), "git").unwrap();
    let metadata = store.read_metadata().unwrap();

    assert_eq!(outcome.status, TaskStatus::Stopped);
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Blocked);
    assert!(!latest_step_execution_file(&store, "git", GIT_CONFLICT_CONTINUATION_FILE).exists());
}

#[test]
fn git_conflict_recovery_recognizes_canonical_and_legacy_resolver_artifacts() {
    let prepare = |target: &Utf8Path| {
        let store = create_blocked_git_conflict_checkpoint(target);
        let mut metadata = store.read_metadata().unwrap();
        let graph = metadata.graph.clone().unwrap();
        metadata
            .update_step("git", |step| {
                step.error = Some("resolver stopped before completion".to_owned());
                step.auxiliary_artifacts.clear();
            })
            .unwrap();
        (store, metadata, graph)
    };
    for canonical in [false, true] {
        let (_temp, target) = temp_git_repo();
        let (store, mut metadata, graph) = prepare(&target);
        if canonical {
            let (_, _, sequence) =
                begin_conflict_resolution_execution(&store, &mut metadata, "git").unwrap();
            record_conflict_resolution_output_artifact(
                &store,
                &mut metadata,
                "git",
                sequence,
                &json!({"resolved": false}),
            )
            .unwrap();
        } else {
            metadata
                .ensure_step_auxiliary_artifact(
                    "git",
                    "conflict_resolution_output.json",
                    "artifacts/git-conflict_resolution_output.json",
                    StepAuxiliaryArtifactKind::Output,
                )
                .unwrap();
        }
        store
            .write_runtime_metadata_preserving_user_fields(&mut metadata)
            .unwrap();
        assert_eq!(
            git_conflict_recovery_step(&store, &metadata, &graph).as_deref(),
            Some("git"),
            "canonical={canonical}"
        );
    }

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let parent = store.latest_execution("git").unwrap();
    for (file_name, kind) in [
        (
            CONFLICT_RESOLUTION_PROMPT_FILE,
            StepAuxiliaryArtifactKind::Prompt,
        ),
        (
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            StepAuxiliaryArtifactKind::Output,
        ),
    ] {
        metadata
            .ensure_step_auxiliary_artifact(
                "git",
                file_name,
                format!("{}/{file_name}", parent.record().execution_dir),
                kind,
            )
            .unwrap();
    }
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);
}

#[test]
fn git_conflict_recovery_rejects_unrelated_and_noncanonical_resolver_artifacts() {
    let prepare = |target: &Utf8Path| {
        let store = create_blocked_git_conflict_checkpoint(target);
        let mut metadata = store.read_metadata().unwrap();
        let graph = metadata.graph.clone().unwrap();
        metadata
            .update_step("git", |step| {
                step.error = Some("resolver stopped before completion".to_owned());
                step.auxiliary_artifacts.clear();
            })
            .unwrap();
        (store, metadata, graph)
    };

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let (_, _, sequence) =
        begin_conflict_resolution_execution(&store, &mut metadata, "other").unwrap();
    record_conflict_resolution_output_artifact(
        &store,
        &mut metadata,
        "git",
        sequence,
        &json!({"resolved": false}),
    )
    .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);

    let (_temp, target) = temp_git_repo();
    let (store, mut metadata, graph) = prepare(&target);
    let (_, _, sequence) =
        begin_conflict_resolution_execution(&store, &mut metadata, "git").unwrap();
    let execution_dir = metadata.execution(sequence).unwrap().execution_dir.clone();
    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            format!("{execution_dir}/nested/{CONFLICT_RESOLUTION_OUTPUT_FILE}"),
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(git_conflict_recovery_step(&store, &metadata, &graph), None);

    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            CONFLICT_RESOLUTION_OUTPUT_FILE,
            format!("{execution_dir}/{CONFLICT_RESOLUTION_OUTPUT_FILE}"),
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store
        .write_runtime_metadata_preserving_user_fields(&mut metadata)
        .unwrap();
    assert_eq!(
        git_conflict_recovery_step(&store, &metadata, &graph).as_deref(),
        Some("git")
    );
}

#[tokio::test]
async fn fix_git_conflict_uses_resolver_and_pauses_for_manual_review() -> Result<()> {
    let fixture = start_manual_git_conflict_checkpoint(false).await;
    let id = fixture.waiting.task_id;
    let root = &fixture.target;
    dismiss_plan_approval(root, id, "git")?;
    let store = ArtifactStore::open(root, id)?;
    let original = store.read_metadata()?;
    let head = GitRepo::head_sha_at(root)?;
    let ask = create_blocked_plan_checkpoint(root);
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "git_conflict_resolution".into(),
        vec![FakeAction::json_with_effects(
            json!({"resolved":true,"remaining_paths":[],"blocker":null,"summary":"Verified README"}),
            [FakeEffect::write_file_and_stage(
                "README.md".into(),
                "resolved again".into(),
            )],
        )],
    )]));
    let runner = fake_builtin_runner(fake.clone());
    let report = fix::repair::resolve(
        &runner,
        &ask,
        &store,
        &original,
        "git",
        &TaskControl::default(),
        &|_| panic!("Unexpected scope"),
        &|_| {},
    )
    .await?;
    assert!(report.contains("Verified README"));
    assert_eq!(fake.calls(), ["git_conflict_resolution"]);
    let saved = store.read_metadata()?;
    assert_eq!(saved.status, TaskStatus::Blocked);
    assert_eq!(GitRepo::head_sha_at(root)?, head);
    assert_eq!(
        fs::read_to_string(saved.worktree_recovery.unwrap().folder.join("README.md"))?,
        "resolved again"
    );
    assert_eq!(
        saved.step_executions.len(),
        original.step_executions.len() + 2
    );
    Ok(())
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_lifecycle_refresh_blocks_when_resolver_leaves_conflicts() {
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
                fs::write(request.cwd.join("README.md"), "implementation\n")?;
                scripted_json_response(json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run"
                }))
            })],
        ),
        (
            "review_worktree_refresh_conflict_resolution".into(),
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
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );

    let waiting = runner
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
    advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let blocked = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review_worktree_refresh_conflict_resolution"
        ]
    );
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Blocked);
    assert!(
        review
            .error
            .as_deref()
            .is_some_and(|error| error.contains("conflicts remain"))
    );
    assert!(review.worktree.is_none());
    let saved = metadata.worktree_recovery.as_ref().unwrap();
    let repo = GitRepo::require(&target).unwrap();
    let restored = repo.create_worktree(Uuid::new_v4(), "verify").unwrap();
    crate::git::recovery::restore(&restored, saved.folder.parent().unwrap()).unwrap();
    assert_eq!(
        GitRepo::conflicted_paths_at(&restored).unwrap(),
        vec!["README.md".to_owned()]
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn implement_preflight_explicit_retry_restores_original_patch_after_resolver_pause() {
    check_implement_preflight_retry(true, false).await;
}

#[test]
fn git_conflict_resolution_checkpoint_records_per_file_line_stats() {
    let (_temp, target) = temp_git_repo();
    fs::write(target.join("modify.txt"), "old\n").unwrap();
    fs::write(target.join("delete.txt"), "one\ntwo\n").unwrap();
    fs::write(target.join("rename-old.txt"), "alpha\nbeta\n").unwrap();
    commit_all(&target, "seed conflict stats");
    fs::write(target.join("modify.txt"), "new\n").unwrap();
    fs::remove_file(target.join("delete.txt")).unwrap();
    crate::git::run_git_status_at(&target, ["mv", "rename-old.txt", "rename-new.txt"]).unwrap();
    fs::write(target.join("rename-new.txt"), "alpha\nchanged\n").unwrap();
    fs::write(target.join("untracked.txt"), "new\n").unwrap();
    fs::write(target.join("staged-add.txt"), "a\nb\n").unwrap();
    crate::git::run_git_status_at(&target, ["add", "staged-add.txt"]).unwrap();
    fs::write(target.join("asset.bin"), [0_u8, 1, 2, 3]).unwrap();
    crate::git::run_git_status_at(&target, ["add", "asset.bin"]).unwrap();
    fs::create_dir_all(target.join("untracked-dir")).unwrap();
    fs::write(target.join("untracked-dir/inside.txt"), "inside\n").unwrap();

    GitRepo::require(&target)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let checkpoint = record_conflict_checkpoint_for_test(&target);
    assert_eq!(checkpoint.summary, "resolved README");
    assert!(
        checkpoint
            .status_porcelain
            .contains("rename-old.txt -> rename-new.txt"),
        "{}",
        checkpoint.status_porcelain
    );
    let stats = checkpoint.file_line_stats.expect("file line stats");
    let by_path = stats
        .iter()
        .map(|stats| {
            (
                stats.path.as_str(),
                (stats.deleted, stats.added, stats.modified),
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(by_path.get("modify.txt"), Some(&(0, 0, 1)));
    assert_eq!(by_path.get("delete.txt"), Some(&(2, 0, 0)));
    assert_eq!(by_path.get("rename-new.txt"), Some(&(0, 0, 1)));
    assert_eq!(by_path.get("untracked.txt"), Some(&(0, 1, 0)));
    assert_eq!(by_path.get("staged-add.txt"), Some(&(0, 2, 0)));
    assert!(!by_path.contains_key("asset.bin"));
    assert!(
        by_path
            .keys()
            .all(|path| !path.starts_with("untracked-dir")),
        "{by_path:?}"
    );
    assert_eq!(stats.len(), 5, "{stats:?}");
}

#[test]
fn git_conflict_resolution_checkpoint_records_empty_stats_for_clean_worktree() {
    let (_temp, target) = temp_git_repo();
    GitRepo::require(&target)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let checkpoint = record_conflict_checkpoint_for_test(&target);
    assert_eq!(checkpoint.status_porcelain, "");
    assert_eq!(checkpoint.file_line_stats, Some(Vec::new()));
}

#[test]
fn git_conflict_resolution_checkpoint_records_none_when_stats_collection_fails() {
    let (_temp, target) = temp_git_repo();
    GitRepo::require(&target)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let store = create_blocked_git_conflict_checkpoint(&target);
    let mut metadata = store.read_metadata().unwrap();
    let step = metadata
        .graph
        .as_ref()
        .unwrap()
        .step("git")
        .unwrap()
        .clone();
    record_git_conflict_resolution_checkpoint_with_collector(
        &store,
        &mut metadata,
        &step,
        &target,
        &ConflictResolutionResult {
            resolved: true,
            summary: "resolved README".to_owned(),
            remaining_paths: Vec::new(),
            blocker: None,
        },
        &["README.md".to_owned()],
        |_, _| Err(anyhow!("stats collection failed")),
    )
    .unwrap();
    let checkpoint: GitConflictResolutionCheckpoint = read_json(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap();
    assert_eq!(checkpoint.summary, "resolved README");
    assert_eq!(checkpoint.file_line_stats, None);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_git_conflict_resolution_queues_result_before_post_tests() {
    let fixture = start_manual_git_conflict_checkpoint(false).await;

    assert_eq!(fixture.waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fixture.fake.calls(),
        ["plan", "implement", "review", "git_conflict_resolution"]
    );
    let marker_runs = fs::read_to_string(&fixture.marker).unwrap();
    assert_eq!(marker_runs.lines().count(), 1);
    let store = ArtifactStore::open(&fixture.target, fixture.waiting.task_id).unwrap();
    assert!(store.question_path("git").exists());
    assert!(!store.artifact_path("git").exists());
    assert!(
        !store
            .read_metadata()
            .unwrap()
            .step("git")
            .unwrap()
            .auxiliary_artifacts
            .iter()
            .any(|artifact| artifact.label == GIT_POST_CONFLICT_TESTS_FILE)
    );
    let queued_question: Value = read_json(store.question_path("git")).unwrap();
    assert_eq!(
        queued_question["presentation"],
        json!({"kind": "git_conflict_resolution", "step": "git"})
    );
    let body: GitConflictResolutionCheckpoint = read_json(latest_step_execution_file(
        &store,
        "git",
        GIT_CONFLICT_RESULT_FILE,
    ))
    .unwrap();
    assert_eq!(body.summary, "resolved README");
    assert_eq!(body.originally_conflicted_paths, ["README.md"]);
    assert!(body.status_porcelain.contains("README.md"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn accepting_manual_git_conflict_resolution_continues_without_rerunning_resolver() {
    let fixture = start_manual_git_conflict_checkpoint(false).await;
    let task_id = fixture.waiting.task_id;

    accept_plan_approval(&fixture.target, task_id, "git").unwrap();
    let completed = fixture
        .runner
        .resume_controlled_with_options(
            &fixture.target,
            task_id,
            TaskControl::default(),
            fixture.options.clone(),
        )
        .await
        .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fixture.fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git"
        ]
    );
    let marker_runs = fs::read_to_string(&fixture.marker).unwrap();
    assert_eq!(marker_runs.lines().count(), 2);
    let store = ArtifactStore::open(&fixture.target, task_id).unwrap();
    assert!(!store.question_path("git").exists());
    assert!(latest_step_execution_file(&store, "git", GIT_CONFLICT_CONTINUATION_FILE).exists());
    let post_conflict_tests: RunTestsResult =
        read_latest_auxiliary_json(&store, "git", "post_conflict_tests.json");
    assert!(post_conflict_tests.passed);
    assert_eq!(
        store.read_artifact("git").unwrap()["subject"],
        "Use manually resolved patch"
    );
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("resolved manually")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn blocking_manual_git_conflict_resolution_marks_run_blocked_and_preserves_state() {
    let fixture = start_manual_git_conflict_checkpoint(false).await;
    let task_id = fixture.waiting.task_id;
    let store = ArtifactStore::open(&fixture.target, task_id).unwrap();
    let worktree = store
        .read_metadata()
        .unwrap()
        .step("git")
        .and_then(|step| step.worktree.clone())
        .expect("git worktree");

    let blocked = dismiss_plan_approval(&fixture.target, task_id, "git").unwrap();

    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert!(worktree.exists());
    assert!(latest_step_execution_file(&store, "git", GIT_CONFLICT_RESULT_FILE).exists());
    assert!(!store.question_path("git").exists());
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::Blocked);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("conflict resolution blocked"))
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_review_does_not_pause_automatic_git_after_conflict_resolution() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join(".forgra/git-default-check-count");
    let command = recording_test_command(&target, "git-default-check", &marker, false);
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
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }),
                [FakeEffect::write_file_and_stage(
                    "README.md".into(),
                    "resolved in default mode\n".into(),
                )],
            )],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Use default resolved patch",
            ))],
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    advance_target(&target, "README.md", "target advanced\n", "advance readme").unwrap();
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();
    let completed = runner
        .resume_controlled_with_options(&target, waiting.task_id, TaskControl::default(), options)
        .await
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_no_git_confirmation(&store);
    let marker_runs = fs::read_to_string(marker).unwrap();
    assert_eq!(marker_runs.lines().count(), 2);
    let post_conflict_tests: RunTestsResult =
        read_latest_auxiliary_json(&store, "git", GIT_POST_CONFLICT_TESTS_FILE);
    assert!(post_conflict_tests.passed);
    assert_eq!(
        store.read_artifact("git").unwrap()["subject"],
        "Use default resolved patch"
    );
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("+resolved in default mode")
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn manual_git_override_can_stop_after_conflict_resolution_with_automatic_review() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join(".forgra/git-manual-check-count");
    let (waiting, adapter) =
        run_conflict_with_manual_git_override(&target, &marker, TaskAutomationMode::Default).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    assert!(matches!(
        read_queued_user_question(&store, "git").unwrap().presentation,
        UserQuestionPresentation::GitConflictResolution { step } if step == "git"
    ));
    let blocked = dismiss_plan_approval(&target, waiting.task_id, "git").unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert_eq!(fs::read_to_string(marker).unwrap().lines().count(), 1);
    assert_eq!(
        adapter.calls(),
        ["plan", "implement", "review", "git_conflict_resolution"]
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn automatic_git_conflict_resolution_skips_result_checkpoint() {
    let (_temp, target) = temp_git_repo();
    let marker = target.join(".forgra/git-auto-check-count");
    let (completed, adapter) =
        run_conflict_with_manual_git_override(&target, &marker, TaskAutomationMode::Automatic)
            .await;

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_no_git_confirmation(&store);
    let marker_runs = fs::read_to_string(marker).unwrap();
    assert_eq!(marker_runs.lines().count(), 2);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn accepted_manual_git_conflict_resolution_queues_tests_when_post_tests_fail() {
    let fixture = start_manual_git_conflict_checkpoint(true).await;
    let task_id = fixture.waiting.task_id;
    let store = ArtifactStore::open(&fixture.target, task_id).unwrap();
    let before = store.read_metadata().unwrap();
    let first = before.step("tests").unwrap();
    let first_path = store.artifact_path("tests");
    let original = fs::read(&first_path).unwrap();

    accept_plan_approval(&fixture.target, task_id, "git").unwrap();
    let waiting = fixture
        .runner
        .resume_controlled_with_options(
            &fixture.target,
            task_id,
            TaskControl::default(),
            fixture.options.clone(),
        )
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        fixture.fake.calls(),
        ["plan", "implement", "review", "git_conflict_resolution"]
    );
    let post_conflict_tests: RunTestsResult =
        read_latest_auxiliary_json(&store, "git", "post_conflict_tests.json");
    assert!(!post_conflict_tests.passed);
    let metadata = store.read_metadata().unwrap();
    let tests = metadata.step("tests").unwrap();
    assert_eq!(tests.attempts, first.attempts + 1);
    assert_eq!(fs::read(first_path).unwrap(), original);
    assert_ne!(tests.artifact, first.artifact);
    assert!(
        fs::read_to_string(store.final_patch_path())
            .unwrap()
            .contains("+resolved manually")
    );
    assert_eq!(
        tests.accumulated_elapsed_ms,
        first.total_elapsed_ms(OffsetDateTime::now_utc())
    );
    assert_eq!(
        crate::task_tests::test_rework_trigger(&metadata, "implement"),
        crate::artifacts::ReworkTrigger::GitTests
    );
    let mut retry = before.clone();
    retry.step_mut("tests").unwrap().reset_for_retry();
    retry.record_step_execution_start("tests", tests.attempts, OffsetDateTime::now_utc());
    assert_eq!(
        crate::task_tests::test_rework_trigger(&retry, "implement"),
        crate::artifacts::ReworkTrigger::Tests
    );
    assert_eq!(
        metadata.step("tests").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(metadata.step("git").unwrap().status, StepStatus::Pending);
    let question: QueuedUserQuestion = read_json(store.question_path("tests")).unwrap();
    assert!(matches!(
        question.presentation,
        UserQuestionPresentation::Checkpoint { step } if step == "tests"
    ));
    assert!(store.test_reworks_for_step("tests").unwrap().is_empty());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_conflict_resolution_failure_retries_once_then_waits_and_persists_usage() {
    let (_temp, target) = temp_git_repo();
    let usage = StepUsageMetrics {
        tool_calls: 3,
        context_window_compactions: 1,
        tokens_read: 120,
        tokens_written: 33,
        tokens_cached: 44,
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
            "git_conflict_resolution".into(),
            vec![scripted_usage_failure(usage, "resolver failed after usage")],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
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
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let waiting = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    assert_eq!(
        adapter.calls(),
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
    assert!(retries[0].error.contains("resolver failed after usage"));
    let invocations = store.read_harness_invocations("git").unwrap();
    assert_eq!(invocations.len(), 2);
    assert_eq!(invocations[0].step_id, "git_conflict_resolution");
    assert_eq!(invocations[0].status, HarnessInvocationStatus::Failed);
    assert_eq!(invocations[0].usage, usage);
    let metadata = store.read_metadata().unwrap();
    let question_bytes = fs::read(store.question_path("git")).unwrap();
    let err = accept_plan_approval(&target, waiting.task_id, "git").unwrap_err();
    assert!(err.to_string().contains("Git failed"));
    assert_eq!(
        serde_json::to_value(store.read_metadata().unwrap()).unwrap(),
        serde_json::to_value(&metadata).unwrap()
    );
    assert_eq!(
        fs::read(store.question_path("git")).unwrap(),
        question_bytes
    );
    assert_eq!(store.failure_retries_for_step("git").unwrap().len(), 1);
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::WaitingForUser);
    assert_eq!(git.usage, usage);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("no scripted action configured"))
            && git
                .error
                .as_deref()
                .is_some_and(|error| error.contains("git_conflict_resolution"))
    );
    reject_plan_approval(&target, waiting.task_id, "git", "try again").unwrap();
    let saved = store.read_metadata().unwrap();
    let patch = saved
        .step("git")
        .unwrap()
        .retry_state
        .git_retry_patch
        .unwrap();
    assert!(
        store
            .root()
            .join(&saved.execution(patch).unwrap().execution_dir)
            .join("original.patch")
            .is_file()
    );
    assert_eq!(store.failure_retries_for_step("git").unwrap().len(), 2);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_conflict_resolution_repairs_invalid_structured_output_once() {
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
            "git_conflict_resolution".into(),
            vec![
                scripted_action(|_| {
                    scripted_json_response(json!({
                        "resolved": true,
                        "remaining_paths": [],
                        "blocker": null
                    }))
                }),
                scripted_action(|request| {
                    assert!(request.prompt.contains("failed validation"));
                    assert!(request.prompt.contains("Rejected model output"));
                    assert!(request.prompt.contains("\"resolved\": true"));
                    let images = request.execution.output.images.as_ref().unwrap();
                    let mut png = std::io::Cursor::new(vec![]);
                    image::DynamicImage::new_rgb8(2, 1)
                        .write_to(&mut png, image::ImageFormat::Png)?;
                    fs::write(request.cwd.join("plot.png"), png.get_ref())?;
                    let capture = images.markdown("progress".into(), "![chart](plot.png)");
                    let id = capture.events[0].item_id().unwrap().parse()?;
                    assert_eq!(images.resolve(id)?.bytes, *png.get_ref());
                    fs::remove_file(request.cwd.join("plot.png"))?;
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    let payload = STANDARD.encode(png.get_ref());
                    fs::write(request.cwd.join("README.md"), "resolved after repair\n")?;
                    crate::git::run_git_status_at(&request.cwd, ["add", "--", "README.md"])?;
                    scripted_json_response(json!({
                        "resolved": true,
                        "remaining_paths": [],
                        "blocker": null,
                        "summary": format!("resolved after structured repair ![chart](data:image/png;base64,{payload})")
                    }))
                }),
            ],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Resolve replay conflict"))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Manual,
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
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git"
        ]
    );
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_no_git_confirmation(&store);
    let invocations = store.read_harness_invocations("git").unwrap();
    assert_eq!(invocations.len(), 3);
    assert_eq!(invocations[0].step_id, "git_conflict_resolution");
    assert_eq!(invocations[1].step_id, "git_conflict_resolution");

    let metadata = store.read_metadata().unwrap();
    let resolvers = metadata
        .step_executions
        .iter()
        .filter(|execution| execution.role == Some(HarnessRole::ConflictResolution))
        .collect::<Vec<_>>();
    assert_eq!(resolvers.len(), 1);
    let resolver = resolvers[0];
    for file_name in [
        "git_apply.log",
        CONFLICT_RESOLUTION_PROMPT_FILE,
        CONFLICT_RESOLUTION_OUTPUT_FILE,
    ] {
        assert_execution_artifact(&store, resolver, file_name);
    }
    let resolver_dir = store.root().join(&resolver.execution_dir);
    let prompt = fs::read_to_string(resolver_dir.join(CONFLICT_RESOLUTION_PROMPT_FILE)).unwrap();
    assert!(prompt.contains("failed validation"));
    assert!(prompt.contains("Rejected model output"));
    assert!(prompt.contains("\"resolved\": true"));
    let output: serde_json::Value =
        read_json(resolver_dir.join(CONFLICT_RESOLUTION_OUTPUT_FILE)).unwrap();
    assert_eq!(output["resolved"], true);
    let id = output["summary"]
        .as_str()
        .unwrap()
        .strip_prefix("resolved after structured repair ![chart](forgra:image/")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .parse()
        .unwrap();
    let images = crate::tui::image_history::ImageStore::execution(
        &store,
        &resolver.step_id,
        resolver.sequence,
    )
    .unwrap();
    assert!(images.resolve(id).is_ok());
    let transcript = fs::read_to_string(
        store
            .execution(resolver.sequence)
            .unwrap()
            .transcript_path(),
    )
    .unwrap();
    assert!(
        crate::artifacts::decode_transcript_events(&transcript)
            .unwrap()
            .unwrap()
            .iter()
            .any(|e| crate::tui::image_history::reference(e) == Some(id))
    );
    assert!(!resolver_dir.join("conflict_resolution_prompt.md").exists());
    assert!(
        !resolver_dir
            .join("conflict_resolution_output.json")
            .exists()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_conflict_automatic_retry_reuses_original_patch() {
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
            vec![
                FakeAction::json(json!({
                    "resolved": false,
                    "remaining_paths": ["README.md"],
                    "blocker": {
                        "kind": "technical",
                        "summary": "The first attempt was incomplete",
                        "question": null
                    },
                    "summary": "not resolved yet"
                })),
                FakeAction::json_with_effects(
                    json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved on resume"
                    }),
                    [FakeEffect::write_file_and_stage(
                        "README.md".into(),
                        "resolved after resume\n".into(),
                    )],
                ),
            ],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Use resumed conflict fix",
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
    let original_patch =
        GitRepo::diff_binary_without_index_mutation(&fake.requests().last().unwrap().cwd).unwrap();
    assert!(original_patch.contains("implementation"));
    assert!(!original_patch.contains("<<<<<<<"));
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let original_patch_path = latest_step_execution_file(&store, "git", "original.patch");
    assert_no_git_confirmation(&store);
    let retries = store.failure_retries_for_step("git").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("reported unresolved conflicts"));
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git"
        ]
    );
    let final_patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(final_patch.contains("resolved after resume"));
    assert!(!final_patch.contains("<<<<<<<"));
    assert_eq!(
        fs::read_to_string(original_patch_path).unwrap(),
        original_patch
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_conflict_automatic_retry_reuses_original_patch_after_unresolved_result() {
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
            vec![
                FakeAction::json(json!({
                    "resolved": false,
                    "remaining_paths": ["README.md"],
                    "blocker": {
                        "kind": "technical",
                        "summary": "The first attempt was incomplete",
                        "question": null
                    },
                    "summary": "legacy failure"
                })),
                FakeAction::json_with_effects(
                    json!({
                        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                        "summary": "resolved legacy failure"
                    }),
                    [FakeEffect::write_file_and_stage(
                        "README.md".into(),
                        "legacy resolved\n".into(),
                    )],
                ),
            ],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value(
                "Use legacy conflict fix",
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
    fs::write(target.join("README.md"), "target advanced\n").unwrap();
    commit_path(&target, "README.md", "advance readme");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_no_git_confirmation(&store);
    let retries = store.failure_retries_for_step("git").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].automatic);
    assert!(retries[0].error.contains("reported unresolved conflicts"));
    assert_eq!(
        fake.calls(),
        [
            "plan",
            "implement",
            "review",
            "git_conflict_resolution",
            "git_conflict_resolution",
            "git"
        ]
    );
    let final_patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(final_patch.contains("legacy resolved"));
    assert!(!final_patch.contains("<<<<<<<"));
}

#[tokio::test]
async fn diagram_attempt_git_failure_reloads_model_after_checkpoint() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let config = target.join(".forgra/tui.json");
    fs::create_dir_all(config.parent().unwrap())?;
    let select = |model: &str| {
        fs::write(
            &config,
            json!({"workflow_overrides":{"review_approval":{
                "git":{"harness":"opencode","model":model,"effort":"high"}
            }}})
            .to_string(),
        )
    };
    let unavailable = "opencode-go/subq-savant-1.4-free";
    let available = "opencode-go/deepseek-v4.1-flash";
    select(unavailable)?;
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
            vec![
                scripted_action(move |request| {
                    assert_eq!(request.options.model.as_deref(), Some(unavailable));
                    anyhow::bail!("model unavailable")
                }),
                scripted_action(move |request| {
                    assert_eq!(request.options.model.as_deref(), Some(unavailable));
                    anyhow::bail!("model unavailable")
                }),
                scripted_action(move |request| {
                    assert_eq!(request.options.model.as_deref(), Some(available));
                    scripted_json_response(commit_message_value("Update README"))
                }),
            ],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter,
    );
    let waiting = runner
        .start_controlled_with_options(
            "review_approval",
            workflow_input(&target, "test"),
            1,
            TaskControl::default(),
            TaskOptions::default().diagram(),
        )
        .await?;
    let store = ArtifactStore::open(&target, waiting.task_id)?;
    let meta = store.read_metadata()?;
    assert_eq!(
        waiting.status,
        TaskStatus::WaitingForUser,
        "{:?}",
        meta.step("git")
    );
    let audits = store.read_harness_invocations("git")?;
    assert_eq!(audits.len(), 2);
    assert!(
        audits
            .iter()
            .all(|a| a.status == HarnessInvocationStatus::Failed
                && a.selection.as_ref().unwrap().selection.model_origin
                    == crate::artifacts::SelectionOrigin::Diagram)
    );
    assert_eq!(store.failure_retries_for_step("git")?.len(), 1);
    assert!(!store.final_patch_path().exists());
    assert!(accept_plan_approval(&target, waiting.task_id, "git").is_err());
    assert_eq!(
        serde_json::to_value(store.read_metadata()?)?,
        serde_json::to_value(&meta)?
    );
    let original = latest_step_execution_file(&store, "git", "original.patch");
    let backup = original.with_extension("backup");
    fs::rename(&original, &backup)?;
    let error = reject_plan_approval(&target, waiting.task_id, "git", "").unwrap_err();
    assert!(error.to_string().contains("original.patch"));
    let error = runner
        .retry_step(&target, waiting.task_id, "git")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("original.patch"));
    assert_eq!(store.failure_retries_for_step("git")?.len(), 1);
    assert!(store.question_path("git").is_file());
    fs::rename(backup, original)?;
    select(available)?;
    reject_plan_approval(&target, waiting.task_id, "git", "")?;
    let done = runner.resume(&target, waiting.task_id).await?;
    assert_eq!(done.status, TaskStatus::Completed);
    assert!(fs::read_to_string(store.final_patch_path())?.contains("implementation"));
    assert_eq!(store.read_harness_invocations("git")?[..2], audits);
    Ok(())
}
