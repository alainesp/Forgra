use super::*;

#[test]
fn completing_git_role_commit_message_persists_v2_subject() {
    let (_temp, root) = temp_utf8_dir();
    let step = git_tool_step_with_retries().unwrap();
    let mut metadata = TaskMetadata::new("single", root.clone(), None, TaskKind::Workflow, 1);
    metadata.title = "Original prompt title".to_owned();
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let output = commit_message_value("Fix task");

    complete_step(&store, &mut metadata, &step, &HarnessOutput::Json(output)).unwrap();

    assert_eq!(metadata.title, "Fix task");
    assert_eq!(store.read_metadata().unwrap().title, "Fix task");
    let artifact: CommitMessage = read_json(store.artifact_path("git")).unwrap();
    assert_eq!(artifact.subject, "Fix task");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[test]
fn blocked_worktree_restore_preserves_other_tasks_cache_and_uses_a_clean_slot() {
    for replace_directory in [false, true] {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target).unwrap();
        advance_target(&target, ".gitignore", "cache/\n", "ignore cache").unwrap();
        let store = create_blocked_plan_checkpoint(&target);
        let mut task = store.read_metadata().unwrap();
        let source = repo.acquire_pooled_worktree(task.id, "plan").unwrap();
        task.steps[0].worktree = Some(source.clone());
        let config = WorktreeConfig { reuse: true };
        assert_eq!(run_worktree(&task, &repo, &config).unwrap(), source);
        if replace_directory {
            fs::write(source.join("cache"), "saved file").unwrap();
        } else {
            fs::remove_file(source.join(".gitignore")).unwrap();
        }
        blocked_worktree::block(&store, &mut task, None).unwrap();
        assert!(task.worktree_recovery_error.is_none());
        let other = Uuid::new_v4();
        assert_eq!(repo.acquire_pooled_worktree(other, "run").unwrap(), source);
        fs::create_dir(source.join("cache")).unwrap();
        fs::write(source.join("cache/other-task"), "cache data").unwrap();
        repo.release_pooled_worktree(&source, other, "run").unwrap();
        let bad_lease = source.with_file_name("unrelated.lease");
        fs::write(&bad_lease, "{").unwrap();

        let restored = blocked_worktree::acquire(&store, &mut task, &repo, &config).unwrap();
        assert_ne!(restored, source);
        assert_eq!(fs::read_to_string(&bad_lease).unwrap(), "{");
        assert_eq!(
            fs::read_to_string(source.join("cache/other-task")).unwrap(),
            "cache data"
        );
        assert!(!restored.join("cache/other-task").exists());
        if replace_directory {
            assert_eq!(
                fs::read_to_string(restored.join("cache")).unwrap(),
                "saved file"
            );
        } else {
            assert!(!restored.join(".gitignore").exists());
            assert!(
                crate::git::run_git_at(&restored, ["ls-files", "--others", "--exclude-standard"])
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn blocked_worktree_first_step_preparation_failure_releases_recorded_checkout() {
    for reuse in [false, true] {
        let (_temp, target) = temp_git_repo();
        let repo = GitRepo::require(&target).unwrap();
        fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
        crate::artifacts::write_json(
            config_path(&target),
            &json!({"worktrees": {"reuse": reuse}}),
        )
        .unwrap();
        let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::new()));
        let prepared = runner
            .prepare_start_with_options(
                "ask",
                workflow_input(&target, "ask"),
                1,
                TaskOptions::default(),
            )
            .unwrap();
        let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
        let mut task = store.read_metadata().unwrap();
        task.input
            .as_mut()
            .unwrap()
            .image_attachments
            .push(HarnessImageAttachment {
                name: "missing.png".into(),
                path: "attachments/missing.png".into(),
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
                size_bytes: 1,
            });
        store
            .write_runtime_metadata_preserving_user_fields(&mut task)
            .unwrap();
        assert_eq!(
            runner.resume(&target, task.id).await.unwrap().status,
            TaskStatus::WaitingForUser
        );
        task = store.read_metadata().unwrap();
        let source = task.steps[0].worktree.clone().unwrap();
        assert!(repo.owns_task_worktree(&source, task.id, "run").unwrap());
        fs::write(source.join("progress"), "first step").unwrap();
        store
            .write_runtime_metadata_preserving_user_fields(&mut task)
            .unwrap();
        dismiss_plan_approval(&target, task.id, "ask").unwrap();
        task = store.read_metadata().unwrap();
        assert_eq!(task.status, TaskStatus::Blocked);
        assert!(!repo.owns_task_worktree(&source, task.id, "run").unwrap());
        assert_eq!(
            fs::read_to_string(task.worktree_recovery.unwrap().folder.join("progress")).unwrap(),
            "first step"
        );
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[test]
fn blocked_worktree_partial_dedicated_removal_uses_a_new_registration() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let store = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata().unwrap();
    let config = WorktreeConfig { reuse: false };
    let source = run_worktree(&task, &repo, &config).unwrap();
    fs::write(source.join("saved"), "recover me").unwrap();
    task.steps[0].worktree = Some(source.clone());
    crate::git::run_git_status_at(&target, ["worktree", "lock", source.as_str()]).unwrap();
    blocked_worktree::block(&store, &mut task, None).unwrap();
    assert!(
        task.worktree_recovery
            .as_ref()
            .unwrap()
            .pending_release
            .is_some()
    );
    crate::git::run_git_status_at(&target, ["worktree", "unlock", source.as_str()]).unwrap();
    fs::remove_file(source.join(".git")).unwrap();
    fs::write(source.join("saved"), "ambiguous remnant").unwrap();
    let restored = blocked_worktree::acquire(&store, &mut task, &repo, &config).unwrap();
    assert_ne!(restored, source);
    assert_eq!(
        fs::read_to_string(source.join("saved")).unwrap(),
        "ambiguous remnant"
    );
    assert_eq!(
        fs::read_to_string(restored.join("saved")).unwrap(),
        "recover me"
    );
    assert_eq!(run_worktree(&task, &repo, &config).unwrap(), restored);
    blocked_worktree::block(&store, &mut task, None).unwrap();
    assert!(!restored.exists());
    assert!(source.exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[test]
fn blocked_worktree_failed_restore_retains_snapshot_and_skips_broken_slot() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let store = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata().unwrap();
    let config = WorktreeConfig { reuse: true };
    let path = run_worktree(&task, &repo, &config).unwrap();
    task.steps[0].worktree = Some(path.clone());
    blocked_worktree::block(&store, &mut task, None).unwrap();
    let folder = task.worktree_recovery.as_ref().unwrap().folder.clone();
    let partial = run_worktree(&task, &repo, &config).unwrap();
    assert_eq!(partial, path);
    let index_lock =
        crate::git::run_git_at(&path, ["rev-parse", "--git-path", "index.lock"]).unwrap();
    fs::write(path.join(index_lock.trim()), "held").unwrap();
    let error = blocked_worktree::acquire(&store, &mut task, &repo, &config).unwrap_err();
    assert!(format!("{error:#}").contains("index.lock"));
    assert!(folder.is_dir());
    let inventory = repo.worktree_inventory(false).unwrap();
    let slot = inventory
        .pooled_slots
        .iter()
        .find(|s| s.path == path)
        .unwrap();
    assert_eq!(slot.status, crate::git::WorktreeSlotStatus::Retained);
    assert!(!slot.has_lease);
    let other = repo.acquire_pooled_worktree(Uuid::new_v4(), "run").unwrap();
    assert_ne!(other, path);
    let restored = blocked_worktree::acquire(&store, &mut task, &repo, &config).unwrap();
    assert_ne!(restored, path);
    assert_ne!(restored, other);
}

#[test]
fn blocked_worktree_capture_failure_retains_lease_and_reports_error() {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target).unwrap();
    let store = create_blocked_plan_checkpoint(&target);
    let mut task = store.read_metadata().unwrap();
    let source = repo
        .acquire_pooled_worktree(task.id, TASK_WORKTREE_STEP_ID)
        .unwrap();
    task.steps[0].worktree = Some(source.clone());
    // An embedded repository needs its own recovery; preserve it intact.
    fs::create_dir(source.join("nested")).unwrap();
    crate::test_support::init_git_repo(&source.join("nested"));
    crate::git::run_git_status_at(
        &source.join("nested"),
        ["commit", "--allow-empty", "-m", "nested"],
    )
    .unwrap();
    blocked_worktree::block(&store, &mut task, None).unwrap();
    assert!(task.worktree_recovery.is_none());
    assert!(task.worktree_recovery_error.is_some());
    assert_eq!(task.steps[0].worktree.as_ref(), Some(&source));
    assert!(
        repo.owns_task_worktree(&source, task.id, TASK_WORKTREE_STEP_ID)
            .unwrap()
    );
    assert!(source.join("nested/.git").exists());
    assert!(!blocked_worktree::needs_reconciliation(&task));
    fs::rename(source.join("nested"), target.join("repaired-nested")).unwrap();
    blocked_worktree::reconcile(&store).unwrap();
    assert!(store.read_metadata().unwrap().worktree_recovery.is_none());
    // An explicit checkpoint action after repair retries capture.
    dismiss_plan_approval(&target, task.id, "plan").unwrap();
    assert!(store.read_metadata().unwrap().worktree_recovery.is_some());
}

#[tokio::test]
async fn rate_limit_reached_blocks_nested_git_provider_without_invoking_harness() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::new());
    let reader = Arc::new(ScriptedRateLimitReader::with_checks([reached_rate_limit(
        HarnessKind::Codex,
    )]));
    let mut git = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: Vec::new(),
        },
        vec!["tests".to_owned()],
        StepMode::Mutating,
    )
    .unwrap()
    .with_harness_role(HarnessRole::Git);
    git.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    let runner = fake_runner(
        Box::new(StepsWorkflow {
            steps: vec![
                Step::tool::<RunTestsResult>(
                    "tests",
                    ToolSpec::RunTests { commands: vec![] },
                    Vec::new(),
                    StepMode::ReadOnly,
                )
                .unwrap(),
                git,
            ],
        }),
        fake.clone(),
    )
    .with_rate_limit_reader(reader.clone());

    let stopped = runner
        .start("steps", workflow_input(&target, "test"), 1)
        .await
        .unwrap();

    assert_eq!(stopped.status, TaskStatus::Stopped);
    assert!(fake.calls().is_empty());
    let metadata = ArtifactStore::open(&target, stopped.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::Blocked);
    assert!(
        git.error
            .as_deref()
            .is_some_and(|error| error.contains("Codex rate limit reached"))
    );
    assert_eq!(
        reader.calls(),
        [RateLimitCheckCall {
            step_id: "git".to_owned(),
            harness: HarnessKind::Codex,
            harness_role: Some(HarnessRole::Git),
        }]
    );
}

#[tokio::test]
async fn parallel_subtask_restores_its_original_inherited_patch_after_plan() {
    for inherited in [false, true] {
        let (_temp, target) = temp_git_repo();
        let edit = implementation_edit("child.txt", "child\n");
        let (runner, _) = builtin_with_edits(vec![edit]);
        let child = SubtaskSpec::new(
            "child",
            "plan_implement_review",
            workflow_input(&target, "child edit"),
        );
        let children = vec![child.clone(), child];
        let group = runner
            .prepare_parallel_subtask_group("parent", target.clone(), children)
            .unwrap();
        let parent = ArtifactStore::open(&target, group.parent.task_id).unwrap();
        let readme = target.join("README.md");
        let original = fs::read(&readme).unwrap();
        if inherited {
            fs::write(&readme, "inherited\n").unwrap();
        }
        let baseline = GitRepo::diff_binary(&target).unwrap();
        parent.write_final_patch(&baseline).unwrap();
        fs::write(&readme, "later sibling\n").unwrap();
        let sibling_patch = GitRepo::diff_binary(&target).unwrap();
        fs::write(&readme, original).unwrap();

        let id = group.children[0].task_id;
        let plan = runner.resume(&target, id).await.unwrap();
        assert_eq!(plan.status, TaskStatus::WaitingForUser);
        let store = ArtifactStore::open(&target, id).unwrap();
        let snapshot = fs::read_to_string(store.inherited_patch_path()).unwrap();
        assert_eq!(snapshot, baseline);

        // Force recovery to restore the snapshot even if the checkout was retained.
        let metadata = store.read_metadata().unwrap();
        let worktree = metadata.step("plan").unwrap().worktree.as_ref().unwrap();
        fs::write(worktree.join("README.md"), "discard this edit\n").unwrap();
        parent.write_final_patch(&sibling_patch).unwrap();
        accept_plan_approval(&target, id, "plan").unwrap();
        let implement = runner.resume(&target, id).await.unwrap();
        assert_eq!(implement.status, TaskStatus::WaitingForUser);
        let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
        assert!(patch.contains("+child\n"), "{patch}");
        assert!(!patch.contains("later sibling"), "{patch}");
        if inherited {
            assert!(patch.contains("+inherited\n"), "{patch}");
        } else {
            assert!(!patch.contains("README.md"), "{patch}");
        }
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn subtask_children_use_cumulative_patches_and_queue_parent_only_when_complete() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                FakeAction::json(plan_value("first plan")),
                FakeAction::json(plan_value("second plan")),
            ],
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
                    [FakeEffect::write_file("README.md".into(), "first\n".into())],
                ),
                FakeAction::json_with_effects(
                    json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }),
                    [FakeEffect::write_file(
                        "README.md".into(),
                        "first\nsecond\n".into(),
                    )],
                ),
            ],
        ),
        (
            "review".into(),
            vec![
                FakeAction::json(json!({"blockers": []})),
                FakeAction::json(json!({"blockers": []})),
            ],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);
    let prepared = runner
        .prepare_subtask_group(
            "parent task",
            target.clone(),
            vec![
                SubtaskSpec::new("first child", "mutating", workflow_input(&target, "one")),
                SubtaskSpec::new("second child", "mutating", workflow_input(&target, "two")),
            ],
        )
        .unwrap();

    let first = runner
        .start_prepared_with_options(
            &target,
            prepared.children[0].task_id,
            TaskControl::default(),
            TaskOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(first.status, TaskStatus::Completed);
    let parent_store = ArtifactStore::open(&target, prepared.parent.task_id).unwrap();
    let parent_after_first = parent_store.read_metadata().unwrap();
    assert_eq!(
        parent_after_first.status,
        TaskStatus::WaitingForDependencies
    );
    assert!(
        QueueStore::new(target.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );

    let second = runner
        .start_prepared_with_options(
            &target,
            prepared.children[1].task_id,
            TaskControl::default(),
            TaskOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(second.status, TaskStatus::Completed);
    let parent_after_second = parent_store.read_metadata().unwrap();
    assert_eq!(parent_after_second.status, TaskStatus::Completed);

    let second_patch = fs::read_to_string(
        ArtifactStore::open(&target, second.task_id)
            .unwrap()
            .final_patch_path(),
    )
    .unwrap();
    let parent_patch = fs::read_to_string(parent_store.final_patch_path()).unwrap();
    assert_eq!(parent_patch, second_patch);
    assert!(parent_patch.contains("+first"));
    assert!(parent_patch.contains("+second"));

    let queue_items = QueueStore::new(target.clone()).list_items().unwrap();
    assert!(queue_items.iter().any(|item| {
        matches!(
            item.kind,
            QueueItemKind::TaskDelivery { task_id, .. } if task_id == prepared.parent.task_id
        )
    }));
    assert!(queue_items.iter().all(|item| {
        !matches!(
            item.kind,
            QueueItemKind::TaskDelivery { task_id, .. }
                if task_id == prepared.children[0].task_id
                    || task_id == prepared.children[1].task_id
        )
    }));

    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Codex,
        Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".into(),
            vec![FakeAction::json(commit_message_value("Deliver group"))],
        )])),
    );
    let report = QueueExecutor::new(target.clone(), adapters)
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    let delivered = parent_store.read_metadata().unwrap().git_commit.unwrap();
    let child = ArtifactStore::open(&target, second.task_id).unwrap();
    let mut retry = child.read_metadata().unwrap();
    child
        .set_task_status(&mut retry, TaskStatus::Running)
        .unwrap();
    child.write_final_patch("replacement patch").unwrap();
    child
        .set_task_status(&mut retry, TaskStatus::Completed)
        .unwrap();
    finalize_completed_subtask_parent_delivery(&target, &retry).unwrap();
    let replacement = parent_store.read_metadata().unwrap();
    assert!(replacement.git_commit.is_none());
    assert_eq!(replacement.previous_deliveries[0].commit, delivered);
    assert!(
        crate::checkout_gate::live_owner_ids(&target, &target)
            .unwrap()
            .contains(&replacement.id)
    );
    assert!(
        QueueStore::new(target)
            .list_items()
            .unwrap()
            .iter()
            .any(|item| {
                item.status == crate::queue::QueueItemStatus::Pending
                    && crate::task_delivery::delivery_queue_item_matches(item, replacement.id)
            })
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn lifecycle_refresh_orders_subtask_parent_patch_and_replays_progressed_child() {
    let (_temp, target) = temp_git_repo();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![
                scripted_action(|_| scripted_json_response(plan_value("first plan"))),
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("README.md"))?,
                        "first\n"
                    );
                    assert!(!request.cwd.join("scratch.txt").exists());
                    scripted_json_response(plan_value("second plan"))
                }),
            ],
        ),
        (
            "implement".into(),
            vec![
                scripted_action(|request| {
                    fs::write(request.cwd.join("README.md"), "first\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("README.md"))?,
                        "first\n"
                    );
                    fs::write(request.cwd.join("README.md"), "first\nsecond\n")?;
                    scripted_json_response(json!({
                        "changed_files": [],
                        "summary": "implementation complete",
                        "validation_summary": "not run"
                    }))
                }),
            ],
        ),
        (
            "review".into(),
            vec![
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("README.md"))?,
                        "first\n"
                    );
                    scripted_json_response(json!({"blockers": []}))
                }),
                scripted_action(|request| {
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("target.txt"))?,
                        "advanced target\n"
                    );
                    assert_eq!(
                        fs::read_to_string(request.cwd.join("README.md"))?,
                        "first\nsecond\n"
                    );
                    scripted_json_response(json!({"blockers": []}))
                }),
            ],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: manual_implement_review_steps(),
        }),
        adapter.clone(),
    );
    let prepared = runner
        .prepare_subtask_group(
            "parent task",
            target.clone(),
            vec![
                SubtaskSpec::new("first child", "steps", workflow_input(&target, "one")),
                SubtaskSpec::new("second child", "steps", workflow_input(&target, "two")),
            ],
        )
        .unwrap();

    let first_waiting = runner
        .start_prepared_with_options(
            &target,
            prepared.children[0].task_id,
            TaskControl::default(),
            TaskOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(first_waiting.status, TaskStatus::WaitingForUser);
    accept_plan_approval(&target, first_waiting.task_id, "implement").unwrap();
    let first_completed = runner.resume(&target, first_waiting.task_id).await.unwrap();
    assert_eq!(first_completed.status, TaskStatus::Completed);

    let repo = GitRepo::require(&target).unwrap();
    let second_worktree = repo
        .create_worktree(prepared.children[1].task_id, TASK_WORKTREE_STEP_ID)
        .unwrap();
    fs::write(second_worktree.join("README.md"), "accidental child dirt\n").unwrap();
    fs::write(second_worktree.join("scratch.txt"), "scratch\n").unwrap();
    let second_store = ArtifactStore::open(&target, prepared.children[1].task_id).unwrap();
    let mut second_metadata = second_store.read_metadata().unwrap();
    second_metadata
        .update_step("plan", |step| {
            step.worktree = Some(second_worktree.clone());
        })
        .unwrap();
    second_store
        .write_runtime_metadata_preserving_user_fields(&mut second_metadata)
        .unwrap();

    let second_waiting = runner
        .start_prepared_with_options(
            &target,
            prepared.children[1].task_id,
            TaskControl::default(),
            TaskOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(second_waiting.status, TaskStatus::WaitingForUser);

    advance_target(
        &target,
        "target.txt",
        "advanced target\n",
        "advance before child review",
    )
    .unwrap();
    accept_plan_approval(&target, second_waiting.task_id, "implement").unwrap();
    let second_completed = runner
        .resume(&target, second_waiting.task_id)
        .await
        .unwrap();

    assert_eq!(second_completed.status, TaskStatus::Completed);
    assert_eq!(
        adapter.calls(),
        ["plan", "implement", "review", "plan", "implement", "review"]
    );
    let patch = fs::read_to_string(second_store.final_patch_path()).unwrap();
    assert!(patch.contains("+first"));
    assert!(patch.contains("+second"));
    assert!(!patch.contains("target.txt"));
}

#[tokio::test]
async fn fix_failed_git_replays_original_and_preserves_live_checkout() -> Result<()> {
    let (_temp, target) = temp_git_repo();
    let repo = GitRepo::require(&target)?;
    let store = create_blocked_git_conflict_checkpoint(&target);
    let mut task = store.read_metadata()?;
    let path = repo.create_worktree(task.id, TASK_WORKTREE_STEP_ID)?;
    fs::write(path.join("README.md"), "saved changes")?;
    let patch = GitRepo::diff_binary(&path)?;
    fs::write(path.join("README.md"), "unfinished conflict")?;
    task.status = TaskStatus::Failed;
    let step = task.step_mut("git")?;
    step.status = StepStatus::Failed;
    step.worktree = Some(path.clone());
    store.replace_metadata(&task)?;
    fs::remove_file(git_conflict_resolution_result_path(&store, "git"))?;
    store.write_execution_patch_file("git", "original.patch", &patch)?;
    let runner = fake_builtin_runner(Arc::new(FakeHarnessAdapter::default()));
    let ask = create_blocked_plan_checkpoint(&target);
    let mut invalid = store.read_metadata()?;
    invalid.runtime_options = None;
    assert!(TaskRunner::validated_resume_graph(&store, &invalid).is_err());
    invalid = store.read_metadata()?;
    invalid.prompt_snapshot = None;
    assert!(TaskRunner::validated_resume_graph(&store, &invalid).is_err());
    let summary = fix::recover(
        &runner,
        &ask,
        &store,
        &store.read_metadata()?,
        &TaskControl::default(),
        &|_| panic!(),
        &|_| {},
    )
    .await?;
    assert!(summary.contains("replays cleanly"));
    assert_eq!(
        fs::read_to_string(path.join("README.md"))?,
        "unfinished conflict"
    );
    let mut incomplete = store.read_metadata()?;
    incomplete
        .prompt_snapshot
        .as_mut()
        .unwrap()
        .templates
        .clear();
    store.replace_metadata(&incomplete)?;
    let origin = crate::diagnostic::Origin::workflow(&incomplete).unwrap();
    let attempt = fix::local_attempt(
        &target,
        workflow_input(&target, "Fix"),
        &TaskOptions::for_diagnostic(origin),
        &anyhow!("Explain failed"),
    )?;
    crate::artifacts::write_json(
        attempt.task_dir.join("fix-source.json"),
        &(origin, incomplete.updated_at),
    )?;
    fix::finish(
        &target,
        attempt.task_id,
        origin,
        &target,
        &TaskControl::default(),
        |_| {},
        &|_| panic!("Unexpected review"),
    )
    .await?;
    assert!(!store.root().join("fix-ready.json").exists());
    assert!(fs::read_to_string(attempt.task_dir.join(fix::REPORT))?.contains("missing prompt"));
    Ok(())
}

#[test]
fn claude_difficulty_routing_pins_each_providers_skill_before_mutation() -> Result<()> {
    use crate::claude_trust::{Action, Scope, update};
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "same");
    let claude = target.join(".claude/skills/same/SKILL.md");
    fs::create_dir_all(claude.parent().unwrap())?;
    fs::write(&claude, "---\nname: same\n---\nClaude only\n")?;
    update(&target, Action::Grant, Some(Scope::Repository))?;
    let config = crate::harness_config::parse_forgra_config(
        r#"{"harness_profiles":{"native":{"harness":"claude"}},
            "roles":{"implement_low":"native"}}"#,
    )?;
    let graph = WorkflowGraph::new(vec![
        markdown_plan_step("plan", HarnessKind::Codex, vec![])?,
        mutating_step::<ImplementationResult>(
            "implement",
            HarnessKind::Codex,
            vec!["plan".into()],
        )?
        .with_harness_role(HarnessRole::WorkflowImplement)
        .with_skill("same"),
    ])?;
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        target.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    assert!(reconcile_pinned_skill_sources(
        Some(&target),
        &graph,
        &TaskOptions::default(),
        &config,
        &HarnessCatalog::default(),
        &mut metadata,
        None,
    )?);
    let step = graph.step("implement").unwrap();
    let pin = |kind| request_skill_source(&metadata, step, kind, Some("same")).unwrap();
    assert_eq!(pin(HarnessKind::Claude).path, claude.canonicalize_utf8()?);
    assert_eq!(
        pin(HarnessKind::Codex).path,
        target
            .join(".agents/skills/same/SKILL.md")
            .canonicalize_utf8()?
    );
    assert_eq!(pin(HarnessKind::Muse), pin(HarnessKind::Codex));
    fs::write(&claude, "changed")?;
    assert!(verified_skill_pin(&metadata, step, "same", SkillRoots::Claude).is_err());
    assert!(verified_skill_pin(
        &metadata,
        step,
        "same",
        SkillRoots::Shared
    )?);
    Ok(())
}

#[test]
fn git_tool_codex_skill_is_pinned_on_prepare() {
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "source-skill");
    let runner = fake_runner(
        Box::new(GitSkillWorkflow),
        Arc::new(FakeHarnessAdapter::new()),
    );

    let prepared = runner
        .prepare_start_with_options(
            "git_skill_workflow",
            workflow_input(&target, "test"),
            1,
            TaskOptions::default(),
        )
        .unwrap();

    let store = ArtifactStore::open(&target, prepared.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let pin = metadata
        .pinned_skill_sources
        .get("git")
        .expect("git tool skill source pin");
    assert_eq!(pin.name, "source-skill");
    assert_eq!(
        pin.path,
        target
            .join(".agents/skills/source-skill/SKILL.md")
            .canonicalize_utf8()
            .unwrap()
    );
    assert!(!metadata.pinned_skill_sources.contains_key("implement"));
    assert!(!metadata.pinned_skill_sources.contains_key("tests"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn downstream_codex_step_uses_pinned_skill_source_when_worktree_shadows_skill() {
    let (_temp, target) = temp_git_repo();
    write_test_skill(&target, "source-skill");
    let original_skill = target
        .join(".agents/skills/source-skill/SKILL.md")
        .canonicalize_utf8()
        .unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [".agents/skills/source-skill/SKILL.md"],
                    "file_line_stats": null,
                    "summary": "implementation complete",
                    "validation_summary": "shadowed skill",
                    "patch_artifact": null
                }),
                [FakeEffect::write_file(
                    ".agents/skills/source-skill/SKILL.md".to_owned(),
                    "---\nname: source-skill\n---\nshadow\n".to_owned(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(SkillShadowWorkflow), fake.clone());

    let outcome = runner
        .start_controlled(
            "skill_shadow",
            workflow_input(&target, "test"),
            1,
            TaskControl::default(),
        )
        .await
        .unwrap();

    assert!(matches!(
        outcome.status,
        TaskStatus::Completed | TaskStatus::CompletedPendingDelivery
    ));
    let requests = fake.requests();
    let review = requests
        .iter()
        .find(|request| request.step_id == "review")
        .expect("review request");
    assert_eq!(review.skill.as_deref(), Some("source-skill"));
    assert_eq!(
        review
            .skill_source
            .as_ref()
            .expect("pinned review skill source")
            .path,
        original_skill
    );
    assert!(
        review
            .cwd
            .join(".agents/skills/source-skill/SKILL.md")
            .exists()
    );
}

#[tokio::test]
async fn mutating_step_can_allow_no_changes_without_patch() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap()
            .with_allow_no_changes(true);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|_| {
            scripted_json_response(json!({
                "summary": "No high-confidence lessons",
                "changed_files": ["harness-value-is-ignored.md"],
                "patch_artifact": "stale.patch",
                "validation_summary":"Existing docs already cover the evidence"
            }))
        })],
    )]));
    let runner = scripted_runner(Box::new(SingleStepWorkflow { step: implement }), adapter);

    let outcome = runner
        .start(
            "single",
            WorkflowInput {
                user_prompt: "update docs".into(),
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
    assert!(implement.patch.is_none());
    assert!(!store.patch_path("implement").exists());
    assert!(!store.final_patch_path().exists());
    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(artifact["changed_files"], json!([]));
    assert!(artifact["patch_artifact"].is_null());
    assert_eq!(
        artifact["validation_summary"],
        "Existing docs already cover the evidence"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_rejects_final_patch_outside_allowed_paths() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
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
        vec!["implement".into(), "tests".into()],
    )
    .unwrap();
    let mut git = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: vec![],
        },
        vec!["implement".into(), "tests".into(), "review".into()],
        StepMode::Mutating,
    )
    .unwrap()
    .with_harness_role(HarnessRole::Git)
    .with_allowed_changed_paths(["docs/**/*.md".to_owned()])
    .with_automation(StepAutomationMode::Manual);
    git.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([
        (
            "implement".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("src.rs"), "source change\n")?;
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
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Document lesson"))
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: vec![implement, tests, review, git],
        }),
        adapter,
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

    assert_eq!(outcome.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    assert!(!store.final_patch_path().exists());
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::WaitingForUser);
    assert!(
        git.error.as_deref().is_some_and(|error| error
            .contains("mutating step 'git' edited paths outside its allowed scope: src.rs")),
        "{git:?}"
    );
}

#[tokio::test]
async fn implementation_result_file_line_stats_come_from_worktree_diff() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
            .unwrap();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "implement".into(),
        vec![scripted_action(|request| {
            fs::write(request.cwd.join("README.md"), "changed\nsecond\n")?;
            fs::create_dir_all(request.cwd.join("src"))?;
            fs::write(request.cwd.join("src").join("new.rs"), "one\ntwo\n")?;
            scripted_json_response(json!({
                "changed_files": ["bogus.rs"],
                "file_line_stats": "harness stats must be ignored",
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
                user_prompt: "implement".into(),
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
    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(
        artifact["changed_files"],
        json!(["README.md", "src/new.rs"])
    );
    assert_eq!(
        artifact["file_line_stats"],
        json!([
            {
                "path": "README.md",
                "deleted": 0,
                "added": 1,
                "modified": 1
            },
            {
                "path": "src/new.rs",
                "deleted": 0,
                "added": 2,
                "modified": 0
            }
        ])
    );
}

#[tokio::test]
async fn workflows_require_git_targets_even_when_readonly() {
    let (_temp, non_git_target) = temp_utf8_dir();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "plan".into(),
        vec![FakeAction::json(plan_value("## Plan\n- one"))],
    )]));

    let readonly = fake_runner(Box::new(TestWorkflow { mutating: false }), fake.clone());
    let error = readonly
        .start(
            "readonly",
            WorkflowInput {
                user_prompt: "test".into(),
                target: non_git_target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("workflow tasks require a git target"));

    let (_temp, git_target) = temp_git_repo();
    assert_eq!(
        fake_runner(Box::new(TestWorkflow { mutating: false }), fake)
            .start(
                "readonly",
                WorkflowInput {
                    user_prompt: "test".into(),
                    target: git_target,
                    input: None,
                    image_attachments: Vec::new(),
                },
                1,
            )
            .await
            .unwrap()
            .status,
        TaskStatus::Completed
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_plan_preflight_syncs_retained_worktree_to_latest_target_head() {
    let (_temp, target) = temp_git_repo();
    let expected_head = Arc::new(Mutex::new(None::<String>));
    let expected_head_for_plan = expected_head.clone();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(move |request| {
            let expected_head = expected_head_for_plan
                .lock()
                .expect("expected head lock")
                .clone()
                .expect("expected head set before plan runs");
            assert_eq!(GitRepo::require(&request.cwd)?.head_sha()?, expected_head);
            assert_eq!(
                fs::read_to_string(request.cwd.join("README.md"))?,
                "advanced\n"
            );
            Ok(scripted_markdown_response("## Plan\n- advanced"))
        })],
    )]));
    let runner = scripted_runner(Box::new(AskThenPlanWorkflow), adapter.clone());
    let initial_head = GitRepo::require(&target).unwrap().head_sha().unwrap();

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
    let retained_worktree = recorded_step_worktree(&target, waiting.task_id, "confirm");
    assert_eq!(
        GitRepo::require(&retained_worktree)
            .unwrap()
            .head_sha()
            .unwrap(),
        initial_head
    );

    advance_target(&target, "README.md", "advanced\n", "advance target").unwrap();
    let target_head = GitRepo::require(&target).unwrap().head_sha().unwrap();
    assert_ne!(initial_head, target_head);
    *expected_head.lock().expect("expected head lock") = Some(target_head.clone());

    answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "continue"}),
    )
    .unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let transcript =
        decoded_transcript_text(&fs::read_to_string(store.step_transcript_path("plan")).unwrap());
    assert!(
        transcript.contains(&format!(
            "workflow plan preflight: resetting worktree to target HEAD {target_head}"
        )),
        "{transcript:?}"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn workflow_plan_preflight_cleans_dirty_retained_worktree_before_planning() {
    let (_temp, target) = temp_git_repo();
    let expected_head = GitRepo::require(&target).unwrap().head_sha().unwrap();
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(move |request| {
            assert_eq!(GitRepo::require(&request.cwd)?.head_sha()?, expected_head);
            assert_eq!(
                fs::read_to_string(request.cwd.join("README.md"))?,
                "initial\n"
            );
            assert!(!request.cwd.join("scratch.txt").exists());
            assert!(!request.cwd.join("scratch-dir").exists());
            Ok(scripted_markdown_response("## Plan\n- clean"))
        })],
    )]));
    let runner = scripted_runner(Box::new(AskThenPlanWorkflow), adapter.clone());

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
    let retained_worktree = recorded_step_worktree(&target, waiting.task_id, "confirm");
    fs::write(retained_worktree.join("README.md"), "dirty tracked\n").unwrap();
    fs::write(retained_worktree.join("scratch.txt"), "dirty untracked\n").unwrap();
    fs::create_dir(retained_worktree.join("scratch-dir")).unwrap();
    fs::write(
        retained_worktree.join("scratch-dir").join("nested.txt"),
        "dirty nested\n",
    )
    .unwrap();

    answer_user_step(
        &target,
        waiting.task_id,
        "confirm",
        json!({"passed": true, "summary": "continue"}),
    )
    .unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan"]);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn lifecycle_refresh_replays_mutating_edits_and_updates_final_patch() {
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
            vec![scripted_action(|request| {
                assert_eq!(
                    fs::read_to_string(request.cwd.join("target.txt"))?,
                    "advanced target\n"
                );
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "implementation\n"
                );
                scripted_json_response(json!({"blockers": []}))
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
    assert_eq!(waiting.status, TaskStatus::WaitingForUser);

    advance_target(&target, "target.txt", "advanced target\n", "advance target").unwrap();
    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(adapter.calls(), ["plan", "implement", "review"]);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("implementation"));
    assert!(!patch.contains("target.txt"));
    let stdout = fs::read_to_string(store.stdout_path("review")).unwrap();
    assert!(stdout.contains("workflow lifecycle refresh"));
    assert!(
        store
            .read_metadata()
            .unwrap()
            .step("review")
            .unwrap()
            .auxiliary_artifacts
            .iter()
            .any(|artifact| artifact.label == WORKTREE_REFRESH_GIT_APPLY_LOG)
    );
}

#[test]
fn render_workflow_git_prompt_supplies_implementation_artifact_to_frozen_template() {
    let (_temp, target) = temp_git_repo();
    let implement =
        mutating_step::<ImplementationResult>("implement", HarnessKind::FakeCodex, Vec::new())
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
        vec!["implement".into(), "tests".into()],
    )
    .unwrap();
    let mut git = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: vec![],
        },
        vec!["implement".into(), "tests".into(), "review".into()],
        StepMode::Mutating,
    )
    .unwrap()
    .with_harness_role(HarnessRole::Git);
    git.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    let graph = WorkflowGraph::new(vec![
        implement.clone(),
        tests.clone(),
        review.clone(),
        git.clone(),
    ])
    .unwrap();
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
    metadata.steps = vec![
        StepTaskMetadata::pending(&implement),
        StepTaskMetadata::pending(&tests),
        StepTaskMetadata::pending(&review),
        StepTaskMetadata::pending(&git),
    ];
    metadata.set_test_graph(graph.clone());
    let store = ArtifactStore::create(&target, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "changed_files": ["src/main.rs"],
                "summary": "implementation summary sentinel",
                "validation_summary": "implementation validation sentinel",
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
                "summary": "tests body sentinel",
                "commands": []
            }),
            &tests.output_schema,
        )
        .unwrap();
    store
        .write_artifact(
            "review",
            &json!({"blockers": [{"impact":"high","issue":"review body sentinel"}]}),
            &review.output_schema,
        )
        .unwrap();

    let prompt = render_prompt(&git, &graph, &store).unwrap();

    assert!(prompt.contains("subject must agree"));
    assert!(prompt.contains("implementation summary sentinel"));

    let mut snapshot = PromptCatalog::load_for_target(&target)
        .unwrap()
        .snapshot_for_workflow("plan_implement_review");
    let id = "workflow.plan_implement_review.git";
    snapshot.templates.get_mut(id).unwrap().template = "Frozen\n{{commit_context}}".to_owned();
    let mut persisted_metadata = store.read_metadata().unwrap();
    persisted_metadata.prompt_snapshot = Some(Box::new(snapshot.clone()));
    store.replace_metadata(&persisted_metadata).unwrap();

    let prompt = render_prompt(&git, &graph, &store).unwrap();
    assert!(prompt.starts_with("Frozen\nScope: completed implementation"));
    assert!(prompt.contains("## implement"));
    assert!(prompt.contains("implementation summary sentinel"));
    assert!(prompt.contains("implementation validation sentinel"));
    assert!(!prompt.contains("## tests"));
    assert!(!prompt.contains("tests body sentinel"));
    assert!(!prompt.contains("## review"));
    assert!(!prompt.contains("review body sentinel"));

    snapshot.templates.get_mut(id).unwrap().template =
        "legacy artifacts:{{required_artifacts}}".to_owned();
    persisted_metadata.prompt_snapshot = Some(Box::new(snapshot));
    store.replace_metadata(&persisted_metadata).unwrap();

    let error = render_prompt(&git, &graph, &store).unwrap_err();
    assert!(format!("{error:#}").contains("unknown template variable 'required_artifacts'"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_commit_message_repair_archives_previous_attempt() {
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
                FakeAction::invalid_json("not a commit message".into()),
                FakeAction::json(commit_message_value("Use repaired commit message")),
            ],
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
    assert_eq!(fake.calls(), ["plan", "implement", "review", "git", "git"]);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert_archived_attempt_contains(&store, "git", 1, "prompt.md", "Write the commit message");
    assert_archived_attempt_contains(&store, "git", 1, "stdout.log", "not a commit message");
    assert_archived_attempt_label(&store, "git", 1, "stdout.log");
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_commit_message_preserves_full_adapter_logs() {
    let (_temp, target) = temp_git_repo();
    let stdout_full = format!(
        "adapter stdout start\n{}\nadapter stdout tail\n",
        "x".repeat(HARNESS_OUTPUT_TAIL_CAP + 8192)
    );
    let stderr_full = format!(
        "adapter stderr start\n{}\nadapter stderr tail\n",
        "y".repeat(HARNESS_OUTPUT_TAIL_CAP + 8192)
    );
    let stdout_tail = "adapter stdout tail\n".to_owned();
    let stderr_tail = "adapter stderr tail\n".to_owned();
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
                image::DynamicImage::new_rgb8(2, 3).save(request.cwd.join("progress.png"))?;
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
            vec![scripted_action({
                let stdout_full = stdout_full.clone();
                let stderr_full = stderr_full.clone();
                let stdout_tail = stdout_tail.clone();
                let stderr_tail = stderr_tail.clone();
                move |request| {
                    let store = request.execution.output.images.as_ref().unwrap();
                    let capture = store.markdown("git-progress".into(), "![plot](progress.png)");
                    let id = crate::tui::image_history::reference(&capture.events[0]).unwrap();
                    assert_eq!(
                        store.resolve(id)?.bytes,
                        fs::read(request.cwd.join("progress.png"))?
                    );
                    if let Some(path) = &request.execution.output.stdout_log_path {
                        let mut file = fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)?;
                        file.write_all(stdout_full.as_bytes())?;
                    }
                    if let Some(path) = &request.execution.output.stderr_log_path {
                        let mut file = fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)?;
                        file.write_all(stderr_full.as_bytes())?;
                    }
                    Ok(HarnessResponse {
                        stdout: stdout_tail.clone(),
                        stderr: stderr_tail.clone(),
                        final_prompt: None,
                        output: Some(HarnessOutput::Json(commit_message_value(
                            "Preserve adapter logs",
                        ))),
                        user_question: None,
                        actual_invocation: None,
                        usage: crate::artifacts::StepUsageMetrics::default(),
                        request_usage: Vec::new(),
                    })
                }
            })],
        ),
    ]));
    let runner = scripted_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        adapter,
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
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    let first_execution = store.step_execution("git", 1).unwrap();
    let stdout = fs::read_to_string(first_execution.stdout_path()).unwrap();
    let stderr = fs::read_to_string(first_execution.stderr_path()).unwrap();
    assert!(
        first_execution
            .root()
            .join("images/manifest.json")
            .is_file()
    );
    assert!(stdout.contains("adapter stdout start"));
    assert!(stdout.contains("adapter stdout tail"));
    assert!(stdout.len() > HARNESS_OUTPUT_TAIL_CAP);
    assert!(stderr.contains("adapter stderr start"));
    assert!(stderr.contains("adapter stderr tail"));
    assert!(stderr.len() > HARNESS_OUTPUT_TAIL_CAP);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_replays_patch_onto_advanced_target_head() {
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
            vec![FakeAction::json(commit_message_value("Use rebased patch"))],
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
    fs::write(target.join("target.txt"), "advanced\n").unwrap();
    commit_path(&target, "target.txt", "advance target");
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["plan", "implement", "review", "git"]);
    let store = ArtifactStore::open(&target, completed.task_id).unwrap();
    assert!(store.patch_path("git").exists());
    assert!(store.final_patch_path().exists());
    assert_eq!(
        store.read_artifact("git").unwrap()["subject"],
        "Use rebased patch"
    );
    QueueExecutor::new(target.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(target.join("README.md")).unwrap(),
        "implementation\n"
    );
    assert_eq!(
        fs::read_to_string(target.join("target.txt")).unwrap(),
        "advanced\n"
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_resolves_replay_conflict_runs_tests_and_writes_message() {
    check_git_step_pause(false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_git_post_conflict_tests_waiting_run_waits_for_user_action() {
    resume_git_post_conflict_tests_waiting_run_waits_for_user_action(false).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn resuming_queued_git_post_conflict_tests_waiting_run_waits_for_user_action() {
    resume_git_post_conflict_tests_waiting_run_waits_for_user_action(true).await;
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn git_step_ignores_dirty_target_but_queue_blocks_later() {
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
            vec![FakeAction::json(commit_message_value(
                "Use dirty target patch",
            ))],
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
    fs::write(target.join("README.md"), "dirty target\n").unwrap();
    accept_plan_approval(&target, waiting.task_id, "review").unwrap();

    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let report = QueueExecutor::new(target.clone(), HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();
    let blocked = report.blocked.unwrap();
    assert_eq!(blocked.status, crate::queue::QueueItemStatus::Blocked);
    assert!(
        blocked
            .error
            .as_deref()
            .is_some_and(|error| error.contains("uncommitted changes"))
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn mutating_run_creates_patch_and_apply_is_explicit() {
    let (_temp, target) = temp_git_repo();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(plan_value("## Plan\n- one"))],
        ),
        (
            "implement".into(),
            ["changed\n", "second\n"]
                .into_iter()
                .map(|contents| {
                    FakeAction::json_with_effects(
                        json!({
                            "changed_files": [],
                            "summary": "implementation complete",
                            "validation_summary": "not run"
                        }),
                        [FakeEffect::write_file("README.md".into(), contents.into())],
                    )
                })
                .collect(),
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);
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
    assert_eq!(
        fs::read_to_string(target.join("README.md")).unwrap(),
        "initial\n"
    );
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Completed);
    let queue_items = QueueStore::new(target.clone()).list_items().unwrap();
    assert!(queue_items.iter().any(|item| {
        matches!(
            item.kind,
            QueueItemKind::TaskDelivery { task_id, .. } if task_id == outcome.task_id
        )
    }));
    assert!(
        metadata
            .step("implement")
            .is_some_and(|step| step.worktree.is_none())
    );

    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Codex,
        Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".into(),
            vec![FakeAction::json(commit_message_value("Update README"))],
        )])),
    );
    let report = QueueExecutor::new(target.clone(), adapters)
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        fs::read_to_string(target.join("README.md")).unwrap(),
        "changed\n"
    );

    let retried = runner
        .retry_step(&target, outcome.task_id, "implement")
        .await
        .unwrap();
    assert_eq!(retried.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let pending = store.read_metadata().unwrap();
    assert!(pending.git_commit.is_none());
    assert_eq!(pending.previous_deliveries.len(), 1);
    assert!(
        crate::checkout_gate::live_owner_ids(&target, &target)
            .unwrap()
            .contains(&pending.id)
    );
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Codex,
        Arc::new(FakeHarnessAdapter::with_actions([(
            "queue_commit_message".into(),
            vec![FakeAction::json(commit_message_value(
                "Update README again",
            ))],
        )])),
    );
    let report = QueueExecutor::new(target.clone(), adapters)
        .drain()
        .await
        .unwrap();
    assert!(report.blocked.is_none(), "{report:?}");
    assert_eq!(
        fs::read_to_string(target.join("README.md")).unwrap(),
        "second\n"
    );
    assert!(
        !crate::checkout_gate::live_owner_ids(&target, &target)
            .unwrap()
            .contains(&pending.id)
    );
    crate::checkout_gate::check_snapshot(&target, &target).unwrap();
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn mutating_run_emits_step_started_when_worktree_exists() {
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
                    "changed\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();

    let outcome = runner
        .start_controlled(
            "mutating",
            WorkflowInput {
                user_prompt: "test".into(),
                target,
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl {
                event_sender: Some(event_tx),
                ..TaskControl::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    assert!(matches!(
        event_rx.try_recv().unwrap(),
        TaskEvent::Started { task_id, .. } if task_id == outcome.task_id
    ));
    let mut plan_worktree = None;
    let mut implement_worktree = None;
    while let Ok(event) = event_rx.try_recv() {
        if let TaskEvent::StepStarted {
            task_id,
            step_id,
            worktree,
            ..
        } = event
        {
            assert_eq!(task_id, outcome.task_id);
            if step_id == "plan" {
                plan_worktree = worktree;
            } else if step_id == "implement" {
                implement_worktree = worktree;
                break;
            }
        }
    }

    let plan_worktree = plan_worktree.expect("read-only plan step reports task worktree");
    let worktree = implement_worktree.expect("mutating step reports worktree");
    assert_eq!(plan_worktree, worktree);
    assert!(
        worktree
            .components()
            .any(|component| component.as_str() == "worktrees")
    );
    assert!(worktree.exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn run_scoped_worktree_is_used_for_all_flagship_steps_when_retained() {
    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
    fs::write(config_path(&target), r#"{"worktrees":{"reuse":false}}"#).unwrap();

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
            vec![FakeAction::json(commit_message_value("Implement plan"))],
        ),
    ]));
    let runner = fake_runner(
        Box::new(ReviewApprovalWorkflow {
            review_automation: StepAutomationMode::Automatic,
        }),
        fake.clone(),
    );

    let outcome = runner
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
                vec![passing_test_command(&target)],
            )]),
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let worktrees = ["plan", "implement", "tests", "review", "git"]
        .into_iter()
        .map(|step_id| {
            metadata
                .step(step_id)
                .and_then(|step| step.worktree.clone())
                .unwrap_or_else(|| panic!("{step_id} retained worktree metadata"))
        })
        .collect::<Vec<_>>();
    assert!(worktrees.iter().all(|worktree| worktree == &worktrees[0]));
    assert_eq!(worktrees[0].file_name(), Some(TASK_WORKTREE_STEP_ID));
    let task_id = outcome.task_id.to_string();
    assert_eq!(
        worktrees[0].parent().and_then(Utf8Path::file_name),
        Some(task_id.as_str())
    );
    assert!(worktrees[0].exists());

    let requests = fake.requests();
    for step_id in ["plan", "implement", "review", "git"] {
        let request = requests
            .iter()
            .find(|request| request.step_id == step_id)
            .unwrap_or_else(|| panic!("{step_id} request recorded"));
        assert_eq!(request.cwd, worktrees[0], "{step_id} cwd");
    }
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn completed_pooled_run_clears_all_step_worktree_metadata() {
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
                    "changed\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);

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
    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(
        metadata.steps.iter().all(|step| step.worktree.is_none()),
        "pooled worktree path should be cleared from all completed steps"
    );
    assert_eq!(pooled_worktree_dir_count(&target), 1);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn strict_read_only_preflight_discards_dirt_and_replays_durable_patch() {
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
                fs::write(request.cwd.join("README.md"), "durable implementation\n")?;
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
                assert!(!request.cwd.join("target-review").exists());
                assert_eq!(
                    fs::read_to_string(request.cwd.join("README.md"))?,
                    "durable implementation\n"
                );
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|_| {
                scripted_json_response(commit_message_value("Keep durable patch"))
            })],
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
                vec![passing_test_command(&target)],
            )])
            .with_step_automation_overrides([("implement".to_owned(), StepAutomationMode::Manual)]),
        )
        .await
        .unwrap();

    assert_eq!(waiting.status, TaskStatus::WaitingForUser);
    let store = ArtifactStore::open(&target, waiting.task_id).unwrap();
    let worktree = store
        .read_metadata()
        .unwrap()
        .step("implement")
        .and_then(|step| step.worktree.clone())
        .expect("implementation checkpoint retained worktree");
    fs::create_dir(worktree.join("target-review")).unwrap();
    fs::write(
        worktree.join("target-review").join("partial.txt"),
        "nondurable review output\n",
    )
    .unwrap();

    accept_plan_approval(&target, waiting.task_id, "implement").unwrap();
    let completed = runner.resume(&target, waiting.task_id).await.unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let patch = fs::read_to_string(store.final_patch_path()).unwrap();
    assert!(patch.contains("durable implementation"));
    assert!(!patch.contains("target-review"));
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn readonly_commit_message_mutation_stops_before_final_patch_or_queue() {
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
            vec![scripted_action(|_| {
                scripted_json_response(json!({"blockers": []}))
            })],
        ),
        (
            "git".into(),
            vec![scripted_action(|request| {
                fs::write(request.cwd.join("commit-message-mutated.txt"), "changed\n")?;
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
    assert_eq!(adapter.calls(), ["plan", "implement", "review", "git"]);
    let store = ArtifactStore::open(&target, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let git = metadata.step("git").unwrap();
    assert_eq!(git.status, StepStatus::Failed);
    assert_read_only_violation_path(
        &store,
        &metadata,
        "git",
        1,
        "created",
        "commit-message-mutated.txt",
    );
    assert!(!store.final_patch_path().exists());
    let worktree = git.worktree.as_ref().expect("retained worktree");
    assert!(!worktree.join("commit-message-mutated.txt").exists());
    assert_eq!(
        fs::read_to_string(worktree.join("README.md")).unwrap(),
        "implemented\n"
    );
    assert!(
        QueueStore::new(target.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn oversized_legacy_read_only_edits_block_live_capture() {
    let (_temp, target) = temp_git_repo();
    let plan = read_only_step::<GateResult>("plan", HarnessKind::FakeCodex, Vec::new())
        .unwrap()
        .with_allow_read_only_mutations(true);
    let implement = mutating_step::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        vec!["plan".into()],
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    let adapter = Arc::new(ScriptedHarnessAdapter::with_actions([(
        "plan".into(),
        vec![scripted_action(|request| {
            write_untracked_paths_with_measured_size(&request.cwd, 24 * 1024 + 1);
            scripted_json_response(plan_value("legacy edits"))
        })],
    )]));
    let runner = scripted_runner(
        Box::new(StepsWorkflow {
            steps: vec![plan, implement],
        }),
        adapter,
    );

    let blocked = runner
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

    assert_eq!(blocked.status, TaskStatus::Blocked);
    let store = ArtifactStore::open(&target, blocked.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.step("plan").unwrap().warnings.len(), 1);
    assert!(
        metadata
            .step("implement")
            .unwrap()
            .error
            .as_deref()
            .is_some_and(|error| error.contains("patch capture rejected"))
    );
    assert!(
        store
            .failure_retries_for_step("implement")
            .unwrap()
            .is_empty()
    );
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn disabled_worktree_reuse_keeps_per_run_worktree_metadata() {
    let (_temp, target) = temp_git_repo();
    fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
    fs::write(config_path(&target), r#"{"worktrees":{"reuse":false}}"#).unwrap();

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
                    "changed\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);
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

    let metadata = ArtifactStore::open(&target, outcome.task_id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let worktree = metadata
        .step("implement")
        .and_then(|step| step.worktree.as_ref())
        .expect("per-task worktree metadata remains");
    assert!(worktree.as_str().contains(&outcome.task_id.to_string()));
    assert!(worktree.exists());
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn disabled_worktree_reuse_leaves_existing_idle_pool_slots() {
    let (_temp, target) = temp_git_repo();
    seed_idle_pooled_worktrees(&target, 2);
    write_tui_config(&target, r#"{"tasks":{"max_active":1}}"#);
    fs::create_dir_all(config_path(&target).parent().unwrap()).unwrap();
    fs::write(config_path(&target), r#"{"worktrees":{"reuse":false}}"#).unwrap();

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
                    "changed\n".into(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let runner = fake_runner(Box::new(TestWorkflow { mutating: true }), fake);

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
    assert_eq!(pooled_worktree_dir_count(&target), 2);
}

#[cfg_attr(not(feature = "full-test-suite"), ignore = "run with cargo test-all")]
#[tokio::test]
async fn nested_git_target_records_worktree_root_but_runs_harness_from_mirrored_cwd() {
    let (_temp, repo_root) = temp_git_repo();
    let nested_target = repo_root.join("generated/pkg");
    fs::create_dir_all(&nested_target).unwrap();
    fs::create_dir_all(config_path(&repo_root).parent().unwrap()).unwrap();
    fs::write(config_path(&repo_root), r#"{"worktrees":{"reuse":false}}"#).unwrap();
    let expected_target = normalize_existing_dir(&nested_target, "target").unwrap();
    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::json(json!({
                "passed": true,
                "summary": "planned"
            }))],
        ),
        (
            "implement".into(),
            vec![FakeAction::json_with_effects(
                json!({
                    "changed_files": [],
                    "summary": "implementation complete",
                    "validation_summary": "not run",
                    "patch_artifact": null
                }),
                [FakeEffect::write_file(
                    "README.md".to_owned(),
                    "after\n".to_owned(),
                )],
            )],
        ),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::FakeCodex, fake.clone());
    adapters.insert(HarnessKind::FakeAntigravity, fake.clone());
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![
            Box::new(TestWorkflow { mutating: true }) as Box<dyn Workflow>
        ])
        .unwrap(),
        adapters,
    );

    let outcome = runner
        .start(
            "mutating",
            WorkflowInput {
                user_prompt: "Update nested file".into(),
                target: nested_target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&repo_root, outcome.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.target, expected_target);
    let worktree = metadata
        .step("implement")
        .and_then(|step| step.worktree.clone())
        .expect("implement worktree");
    let requests = fake.requests();
    let plan_request = requests
        .iter()
        .find(|request| request.step_id == "plan")
        .expect("plan request");
    assert_eq!(plan_request.cwd, worktree.join("generated/pkg"));
    let implement_request = requests
        .iter()
        .find(|request| request.step_id == "implement")
        .expect("implement request");
    assert_eq!(implement_request.cwd, worktree.join("generated/pkg"));
    assert_ne!(implement_request.cwd, worktree);
    assert_eq!(
        implement_request.workspace_writable_root.as_ref(),
        Some(&worktree)
    );

    let artifact = store.read_artifact("implement").unwrap();
    assert_eq!(
        artifact["changed_files"],
        json!(["generated/pkg/README.md"])
    );
    assert_eq!(
        artifact["file_line_stats"][0]["path"],
        json!("generated/pkg/README.md")
    );
    let patch_artifact = artifact["patch_artifact"].as_str().expect("patch artifact");
    assert!(store.root().join(patch_artifact).exists());
}

#[tokio::test]
async fn nested_git_target_test_commands_run_from_created_mirrored_cwd() {
    let (_temp, repo_root) = temp_git_repo();
    let nested_target = repo_root.join("generated/subdir");
    fs::create_dir_all(&nested_target).unwrap();
    let runner = TaskRunner::new(
        WorkflowRegistry::new(vec![Box::new(CommandWorkflow) as Box<dyn Workflow>]).unwrap(),
        HarnessAdapterMap::new(),
    );
    let options =
        TaskOptions::with_run_test_commands([("run_tests".to_owned(), vec![pwd_command()])]);

    let outcome = runner
        .start_controlled_with_options(
            "command_workflow",
            WorkflowInput {
                user_prompt: "Run tests".into(),
                target: nested_target.clone(),
                input: None,
                image_attachments: Vec::new(),
            },
            1,
            TaskControl::default(),
            options,
        )
        .await
        .unwrap();

    assert_eq!(outcome.status, TaskStatus::Completed);
    let store = ArtifactStore::open(&repo_root, outcome.task_id).unwrap();
    let result: RunTestsResult =
        serde_json::from_value(store.read_artifact("run_tests").unwrap()).unwrap();
    assert!(result.passed);
    let cwd = result.commands[0].stdout.trim().replace('\\', "/");
    assert!(cwd.contains("/.forgra/worktrees/"), "{cwd}");
    assert!(cwd.ends_with("/generated/subdir"), "{cwd}");
}
