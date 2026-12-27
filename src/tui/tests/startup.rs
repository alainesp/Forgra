use super::*;

#[test]
fn startup_opens_welcome_with_focused_composer() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    assert_eq!(app.active_tab, 0);
    assert_eq!(app.next_tab_id, 2);
    assert!(app.command_palette.is_none());
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.selected_workflow, 0);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    let buffer = render_to_buffer(&mut app, 116, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Dashboard"));
    assert!(!text.contains("Architecture"));
    assert!(text.contains("Ask Forgra to work on this repository"));
    assert!(text.contains("Workflow: plan_implement"), "{text}");
    assert!(!text.contains("REPLAN"), "{text}");
    assert!(text.contains("[4 profiles]"));
    assert!(!text.contains("[Workflow]"));
    assert!(!text.contains("[plan_implement_review]"));
    assert!(!text.contains("[Model:"));
    assert!(!text.contains("[Effort:"));
    assert!(!text.contains("Built-in workflows"));
    let composer = app.layout.composer.unwrap();
    let main_content = app.layout.main_content.unwrap();
    let side_panel = app.layout.side_panel.unwrap();
    assert_eq!(composer.x, main_content.x);
    assert_eq!(composer.width, main_content.width);
    assert!(composer.x > side_panel.x.saturating_add(side_panel.width));
    assert_eq!(composer.height, COMPOSER_WORKFLOW_HEIGHT);
    let splitter_x = app.layout.side_splitter_x.unwrap();
    for y in 0..side_panel.height {
        assert_eq!(buffer[(splitter_x, y)].symbol(), " ");
    }
}

#[test]
fn checkout_gate_startup_preserves_running_rework_before_interruption() {
    let (_temp, root) = temp_git_root();
    let mut task = queued_recent_task(&root, "rework", OffsetDateTime::UNIX_EPOCH);
    task.metadata.status = TaskStatus::Running;
    write_json(task_metadata_path(&task.task_dir), &task.metadata).unwrap();
    write_task_delivery_queue_item(&root, task.metadata.id, QueueItemStatus::Reworked);
    assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task.metadata.id)
    );
}

#[test]
fn startup_interruption_appends_to_legacy_classification_transcript_without_new_file() {
    use crate::artifacts::{
        AuxiliaryTranscript, ClassificationFilename, TranscriptRequest, TranscriptStatus,
    };
    let (_temp, root) = temp_git_root();
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Running;
    metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
    let legacy = TranscriptRequest::Classification {
        invocation: 2,
        filename: ClassificationFilename::LegacyTranscript,
    };
    metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: legacy,
            status: TranscriptStatus::Running,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_auxiliary_event(
            execution,
            legacy,
            &TranscriptEvent::agent("Legacy activity\n"),
        )
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
    let recovered = store.read_metadata().unwrap();
    assert_eq!(recovered.status, TaskStatus::Stopped);
    assert_eq!(
        recovered.step_executions[0].transcripts[0].status,
        TranscriptStatus::Interrupted
    );
    let execution_root = store
        .root()
        .join(&metadata.step_executions[0].execution_dir);
    assert!(!execution_root.join("classification.md").exists());
    let source = fs::read_to_string(execution_root.join("classification-transcript.md")).unwrap();
    let text = crate::artifacts::visible_transcript_text(&source);
    assert!(text.contains("Legacy activity"), "{text}");
    assert!(text.contains("Classification interrupted."), "{text}");
}

#[test]
fn refresh_active_tasks_does_not_refresh_project_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let active_id = write_task_with_status(
        &root,
        "active",
        TaskStatus::Running,
        StepStatus::Running,
        OffsetDateTime::UNIX_EPOCH,
    );
    let (task_key, _) = seed_active_task_tab(&mut app, "active");
    {
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.task_id = Some(active_id);
        active.task_dir = Some(task_root(&root, active_id));
    }
    app.explorer.rows.clear();
    app.git_status = GitStatusSnapshot {
        branch: Some("sentinel".to_owned()),
        ..Default::default()
    };
    app.backlog_warning = Some("sentinel backlog".to_owned());
    app.cached_skill_names = vec!["sentinel-skill".to_owned()];

    app.refresh_active_tasks();

    assert!(app.explorer.rows.is_empty());
    assert_eq!(app.git_status.branch.as_deref(), Some("sentinel"));
    assert_eq!(app.backlog_warning.as_deref(), Some("sentinel backlog"));
    assert_eq!(app.cached_skill_names, vec!["sentinel-skill".to_owned()]);
}

#[test]
fn startup_recovery_redacts_unicode_warning_and_enqueues_delivery_once() {
    let (_temp, root) = temp_git_root();
    let mut run = dashboard_recent_task(&root, "review", TaskStatus::CompletedPendingDelivery);
    run.metadata.steps[0]
        .warnings
        .push("Review warning: Authorization: …example".to_owned());
    write_dashboard_final_patch(&run);
    // The crash happened after binding a delivery ID but before persisting its queue item.
    crate::checkout_gate::bind_item(&root, &run.metadata, uuid::Uuid::new_v4()).unwrap();

    let start = || {
        let app = TuiApp::new(root.clone()).unwrap();
        assert!(app.owns_workspace());
        let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
        assert_eq!(metadata.status, TaskStatus::Completed);

        let mut deliveries = QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .into_iter()
            .filter(|item| crate::task_delivery::delivery_queue_item_matches(item, metadata.id));
        let delivery = deliveries.next().expect("pending delivery");
        assert!(deliveries.next().is_none());
        assert_eq!(delivery.status, QueueItemStatus::Pending);
        assert_eq!(
            delivery.warnings,
            ["Review warning: Authorization: [REDACTED]"]
        );
        delivery.id
    };

    let first_delivery = start();
    assert_eq!(start(), first_delivery);
}

#[test]
fn startup_recovery_marks_orphaned_running_tasks_stopped() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "orphan");

    let app = test_app(root.clone());

    assert!(app.owns_workspace());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert_eq!(metadata.steps[0].status, StepStatus::Failed);
    assert_eq!(
        app.recent_task(task_id).unwrap().metadata.status,
        TaskStatus::Stopped
    );
}

#[test]
fn startup_recovery_surfaces_one_orphaned_question_file() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    let invalid_step = Step::harness::<GateResult>(
        "invalid",
        HarnessKind::FakeCodex,
        "invalid",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let first_step = Step::harness::<GateResult>(
        "first",
        HarnessKind::FakeCodex,
        "first",
        vec!["invalid".to_owned()],
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let second_step = Step::harness::<GateResult>(
        "second",
        HarnessKind::FakeCodex,
        "second",
        vec!["first".to_owned()],
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::builder()
        .steps([
            invalid_step.clone(),
            first_step.clone(),
            second_step.clone(),
        ])
        .final_step("second")
        .build()
        .unwrap();
    let mut metadata = TaskMetadata::new(
        "question-recovery",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.id = task_id;
    metadata.status = TaskStatus::Running;
    metadata.set_test_graph(graph);
    metadata.steps = [&invalid_step, &first_step, &second_step]
        .into_iter()
        .map(|step| {
            let mut step_meta = StepTaskMetadata::pending(step);
            step_meta.status = StepStatus::Running;
            step_meta.attempts = 1;
            step_meta
        })
        .collect();
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.question_path("invalid").parent().unwrap()).unwrap();
    fs::write(store.question_path("invalid"), "{not json").unwrap();
    for (step_id, question) in [
        ("first", "First recovered question?"),
        ("second", "Second should stay hidden?"),
    ] {
        store
            .write_question(
                step_id,
                &json!({
                    "task_id": task_id,
                    "step_id": step_id,
                    "question": question,
                    "presentation": UserQuestionPresentation::Question,
                    "options": [
                        {"label": "Proceed", "description": "Continue.", "recommended": true}
                    ],
                    "output_schema": {"type": "object"}
                }),
            )
            .unwrap();
    }
    store
        .write_question(
            "stale",
            &json!({
                "task_id": task_id,
                "step_id": "stale",
                "question": "Stale question",
                "presentation": UserQuestionPresentation::Question,
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root.clone());

    assert!(app.owns_workspace());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert_eq!(
        metadata.step("first").unwrap().status,
        StepStatus::WaitingForUser
    );
    assert_eq!(metadata.step("second").unwrap().status, StepStatus::Running);
    assert_eq!(
        app.recent_task(task_id).unwrap().metadata.status,
        TaskStatus::WaitingForUser
    );

    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First recovered question?"), "{text}");
    assert!(!text.contains("Second should stay hidden?"), "{text}");
    assert_eq!(
        text.matches("First recovered question?").count(),
        1,
        "{text}"
    );
}

#[test]
fn passive_startup_does_not_recover_live_running_tasks() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "live");

    let passive = test_app(root.clone());

    assert!(!passive.owns_workspace());
    assert!(
        passive
            .workspace_owner_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("passive"))
    );
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.status, TaskStatus::Running);
    assert_eq!(metadata.steps[0].status, StepStatus::Running);
    assert_eq!(
        passive.recent_task(task_id).unwrap().metadata.status,
        TaskStatus::Running
    );
}

#[test]
fn passive_startup_does_not_restore_or_start_queued_tasks() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let run = queued_recent_task(&root, "ask", OffsetDateTime::UNIX_EPOCH);
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();
    let (app_tx, _) = test_channels();

    let mut passive = test_app(root.clone());
    passive.restore_queued_tasks(&app_tx);
    passive.try_start_queued_tasks(&app_tx);

    assert!(!passive.owns_workspace());
    assert!(passive.active_tasks.is_empty());
    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(super::super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI"))
    );
}

#[test]
fn async_project_refresh_discards_stale_results_and_gates_pending_worker() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.cached_skill_names = vec!["current".to_owned()];
    let started_at = Instant::now();
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 2,
        started_at,
        warned_stale: false,
        invalidated: false,
    });
    let stale_snapshot = ProjectRefreshSnapshot {
        explorer_rows: Ok(vec![ExplorerRow {
            path: root.join("stale"),
            name: "stale".to_owned(),
            depth: 0,
            is_dir: false,
            expanded: false,
        }]),
        git_status: Ok(GitStatusSnapshot {
            branch: Some("stale".to_owned()),
            ..Default::default()
        }),
        git_history: Ok(GitHistorySnapshot::default()),
        backlog_items: Ok(Vec::new()),
        claude_skills: vec![],
        skill_names: Ok(vec!["stale".to_owned()]),
        worktrees: Ok(WorktreeSnapshot::default()),
        forgra_config: None,
        workflow_target_settings: None,
    };

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::Project {
        request_id: 1,
        result: Box::new(Ok(stale_snapshot)),
    }));

    assert_eq!(app.cached_skill_names, vec!["current".to_owned()]);
    assert_eq!(
        app.project_refresh_pending
            .as_ref()
            .map(|pending| pending.request_id),
        Some(2)
    );
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(!app.start_project_refresh_worker_if_needed(&tx, Instant::now()));

    let warning_at = started_at + Duration::from_secs(30);
    assert!(!app.service_project_refresh_stale_warning(warning_at - Duration::from_millis(1)));
    assert!(app.project_warning.is_none());
    assert!(app.service_project_refresh_stale_warning(warning_at));
    assert_eq!(
        app.project_warning.take().as_deref(),
        Some("Project refresh is still running after 30s")
    );
    assert!(!app.service_project_refresh_stale_warning(warning_at + Duration::from_secs(5)));
    assert!(app.project_warning.is_none());
}

#[test]
fn synchronous_project_refresh_invalidates_pending_async_snapshot() {
    let (_temp, root) = temp_root();
    fs::write(root.join("fresh.txt"), "fresh\n").unwrap();
    let mut app = test_app(root.clone());
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 7,
        started_at: Instant::now(),
        warned_stale: false,
        invalidated: false,
    });
    let stale_snapshot = ProjectRefreshSnapshot {
        explorer_rows: Ok(vec![ExplorerRow {
            path: root.join("stale"),
            name: "stale".to_owned(),
            depth: 0,
            is_dir: false,
            expanded: false,
        }]),
        git_status: Ok(GitStatusSnapshot {
            branch: Some("stale".to_owned()),
            ..Default::default()
        }),
        git_history: Ok(GitHistorySnapshot::default()),
        backlog_items: Ok(Vec::new()),
        claude_skills: vec![],
        skill_names: Ok(vec!["stale".to_owned()]),
        worktrees: Ok(WorktreeSnapshot::default()),
        forgra_config: None,
        workflow_target_settings: None,
    };

    app.refresh_project_state();

    assert!(
        app.project_refresh_pending
            .as_ref()
            .is_some_and(|pending| pending.invalidated)
    );

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::Project {
        request_id: 7,
        result: Box::new(Ok(stale_snapshot)),
    }));

    assert!(app.project_refresh_pending.is_none());
    assert!(
        !app.explorer
            .rows
            .iter()
            .any(|row| row.name.as_str() == "stale")
    );
    assert_ne!(app.git_status.branch.as_deref(), Some("stale"));
    assert_ne!(app.cached_skill_names, vec!["stale".to_owned()]);
}

#[test]
fn startup_recovery_converts_start_manifest_to_resume_and_preserves_run_options() {
    use crate::harness_config::{
        RefactorMinimum, load_validated_forgra_config, update_subtasks_minimum,
    };
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "orphan");
    let input = WorkflowInput {
        user_prompt: "keep original launch settings".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    update_subtasks_minimum(&root, RefactorMinimum::Disabled).unwrap();
    let mut options = TaskOptions::with_runtime_overrides(
        [(
            "step".to_owned(),
            StepHarnessOverride {
                role_selection: None,
                follow_opencode_role: false,
                harness: Some(HarnessKind::Antigravity),
                model: Some("gemini-preserved".to_owned()),
                effort: Some("high".to_owned()),
                codex_service_tier: None,
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                approval_policy: Some(ApprovalPolicy::Auto),
                skill: Some(StepSkillOverride::Skill("reviewer".to_owned())),
            },
        )],
        [(
            "tests".to_owned(),
            vec![vec!["cargo".to_owned(), "check".to_owned()]],
        )],
        BTreeMap::new(),
    )
    .with_step_automation_overrides([("step".to_owned(), StepAutomationMode::Manual)])
    .with_automation(TaskAutomationMode::Automatic)
    .with_serial(true);
    options.subtasks_minimum = load_validated_forgra_config(&root)
        .unwrap()
        .subtasks
        .minimum_difficulty;
    let metadata_path = task_metadata_path(&task_root(&root, task_id));
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    options.apply_to_fresh_metadata(&mut metadata).unwrap();
    write_json(&metadata_path, &metadata).unwrap();
    let manifest = super::super::scheduler::TuiLaunchManifest::start_workflow(
        "orphan".to_owned(),
        input,
        1,
        options,
    );
    let original_manifest = serde_json::to_value(&manifest).unwrap();
    let task_dir = task_root(&root, task_id);
    super::super::scheduler::write_tui_launch_manifest(&task_dir, &manifest).unwrap();
    // A later preference change must not rewrite the prepared launch.
    update_subtasks_minimum(&root, RefactorMinimum::Medium).unwrap();

    let _app = test_app(root.clone());

    let recovered_manifest: serde_json::Value =
        read_json(super::super::scheduler::tui_launch_manifest_path(&task_dir)).unwrap();
    assert_eq!(recovered_manifest["operation"], "resume");
    assert_eq!(recovered_manifest["options"], original_manifest["options"]);
    assert_eq!(
        recovered_manifest["options"]["subtasks_minimum"],
        "disabled"
    );
    let recovered: TaskMetadata = read_json(&metadata_path).unwrap();
    assert_eq!(
        recovered.runtime_options.unwrap().subtasks_minimum,
        RefactorMinimum::Disabled
    );
    assert!(recovered_manifest.get("workflow_id").is_none());
    assert!(recovered_manifest.get("input").is_none());
    assert!(recovered_manifest.get("jobs").is_none());
}

#[test]
fn startup_recovery_preserves_dirty_pooled_worktree_until_cleanup_releases_lease() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "base\n").unwrap();
    commit_all(&root, "initial");
    let repo = GitRepo::require(&root).unwrap();
    let task_id = uuid::Uuid::new_v4();
    let worktree = repo.acquire_pooled_worktree(task_id, "implement").unwrap();
    fs::write(worktree.join("README.md"), "dirty retained change\n").unwrap();
    fs::write(worktree.join("scratch.txt"), "untracked retained note\n").unwrap();
    let slot_id = worktree.file_name().unwrap().to_owned();
    let lease_path = worktree.parent().unwrap().join(format!("{slot_id}.lease"));

    let mut metadata = TaskMetadata::new("interrupted", root.clone(), None, TaskKind::Workflow, 1);
    metadata.id = task_id;
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
        worktree: Some(worktree.clone()),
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
        started_at: Some(OffsetDateTime::UNIX_EPOCH),
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(store.root(), &manifest).unwrap();

    let app = test_app(root.clone());

    let recovered: TaskMetadata = read_json(task_metadata_path(store.root())).unwrap();
    assert_eq!(recovered.status, TaskStatus::Stopped);
    assert_eq!(recovered.steps[0].status, StepStatus::Failed);
    assert_eq!(
        fs::read_to_string(worktree.join("README.md")).unwrap(),
        "dirty retained change\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.join("scratch.txt")).unwrap(),
        "untracked retained note\n"
    );
    assert!(lease_path.exists());
    assert!(super::super::scheduler::tui_launch_manifest_path(store.root()).exists());
    assert!(app.active_tasks.is_empty());

    assert_eq!(
        recovered.steps[0].error.as_deref(),
        Some("Task interrupted before startup recovery.")
    );
    assert_eq!(recovered.steps[0].worktree.as_ref(), Some(&worktree));
    assert_eq!(
        read_json::<serde_json::Value>(&lease_path).unwrap(),
        json!({"task_id": task_id, "step_id": "implement"})
    );

    crate::task_runner::cleanup_task(&root, task_id).unwrap();

    assert!(ArtifactStore::open(&root, task_id).is_err());
    assert!(worktree.exists());
    assert!(!lease_path.exists());
    let reused = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    assert_eq!(reused, worktree);
    assert_eq!(
        fs::read_to_string(reused.join("README.md")).unwrap(),
        "base\n"
    );
    assert!(!reused.join("scratch.txt").exists());
}

#[test]
fn startup_recovers_running_tasks_and_keeps_composer_cursor_with_task_cards() {
    let (_temp, root) = temp_root();
    let old = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1);
    let completed_time = OffsetDateTime::UNIX_EPOCH + time::Duration::days(2);
    let waiting_time = OffsetDateTime::UNIX_EPOCH + time::Duration::days(3);
    let running_a = write_task_with_status(
        &root,
        "running-a",
        TaskStatus::Running,
        StepStatus::Running,
        old,
    );
    let running_b = write_task_with_status(
        &root,
        "running-b",
        TaskStatus::Running,
        StepStatus::Running,
        old,
    );
    let completed = write_task_with_status(
        &root,
        "completed",
        TaskStatus::Completed,
        StepStatus::Completed,
        completed_time,
    );
    let waiting = write_task_with_status(
        &root,
        "waiting",
        TaskStatus::WaitingForUser,
        StepStatus::WaitingForUser,
        waiting_time,
    );
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(&task_root(&root, running_a), &manifest)
        .unwrap();
    super::super::scheduler::write_tui_launch_manifest(&task_root(&root, running_b), &manifest)
        .unwrap();

    let mut app = test_app(root.clone());

    assert!(app.status_message.is_none());
    assert_eq!(
        app.recent_task(running_a).unwrap().metadata.status,
        TaskStatus::Stopped
    );
    assert_eq!(
        app.recent_task(running_b).unwrap().metadata.status,
        TaskStatus::Stopped
    );
    assert_eq!(
        app.recent_task(completed).unwrap().metadata.status,
        TaskStatus::Completed
    );
    assert_eq!(
        app.recent_task(waiting).unwrap().metadata.status,
        TaskStatus::WaitingForUser
    );
    let recovered_a: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, running_a))).unwrap();
    let recovered_b: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, running_b))).unwrap();
    let completed_disk: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, completed))).unwrap();
    let waiting_disk: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, waiting))).unwrap();
    assert_eq!(recovered_a.status, TaskStatus::Stopped);
    assert_eq!(recovered_b.status, TaskStatus::Stopped);
    assert_eq!(recovered_a.steps[0].status, StepStatus::Failed);
    assert_eq!(recovered_b.steps[0].status, StepStatus::Failed);
    assert!(recovered_a.steps[0].completed_at.is_some());
    assert!(recovered_b.steps[0].completed_at.is_some());
    assert_eq!(
        recovered_a.steps[0].completed_at,
        Some(recovered_a.updated_at)
    );
    assert_eq!(
        recovered_b.steps[0].completed_at,
        Some(recovered_b.updated_at)
    );
    assert!(
        recovered_a.steps[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("interrupted"))
    );
    assert!(
        recovered_b.steps[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("interrupted"))
    );
    assert!(recovered_a.updated_at > old);
    assert!(recovered_b.updated_at > old);
    assert_eq!(completed_disk.status, TaskStatus::Completed);
    assert_eq!(completed_disk.updated_at, completed_time);
    assert_eq!(waiting_disk.status, TaskStatus::WaitingForUser);
    assert_eq!(waiting_disk.updated_at, waiting_time);
    assert!(
        super::super::scheduler::tui_launch_manifest_path(&task_root(&root, running_a)).exists()
    );
    assert!(
        super::super::scheduler::tui_launch_manifest_path(&task_root(&root, running_b)).exists()
    );
    assert!(app.recent_tasks[..2].iter().all(|run| {
        [running_a, running_b].contains(&run.metadata.id)
            && run.metadata.status == TaskStatus::Stopped
    }));

    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    let (_buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 140, 30);
    let prompt_area = rendered_composer_prompt_area(&app);
    assert!(cursor_visible);
    assert!(cursor_position.0 >= prompt_area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    assert!(cursor_position.0 < prompt_area.x.saturating_add(prompt_area.width));
    assert!(cursor_position.1 >= prompt_area.y);
    assert!(cursor_position.1 < prompt_area.y.saturating_add(prompt_area.height));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
}

#[test]
fn worker_startup_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (key, _) = seed_active_task_tab(&mut app, "test");
    app.active_tasks.get_mut(&key).unwrap().phase = super::super::ActiveTaskPhase::Queued;
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        assert!(render_to_text(&mut app, 100, 30).contains("when a slot is available"));
    }
    app.active_tasks.get_mut(&key).unwrap().live_answer_sender =
        Some(tokio::sync::mpsc::unbounded_channel().0);
    for _ in 0..2 {
        assert!(render_to_text(&mut app, 100, 30).contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
    }
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .pending_limit_risk_confirmation = Some("risk".into());
    assert!(render_to_text(&mut app, 100, 30).contains("waiting for limit confirmation"));
}

#[tokio::test(flavor = "current_thread")]
async fn worker_startup_folded_and_deferred() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, mut child) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Queued,
    );
    child.metadata.serial = true;
    let key = insert_scheduler_task(&mut app, &child, super::super::ActiveTaskPhase::Queued);
    app.recent_tasks = vec![parent, first, child];
    project_fixture_tasks(&mut app);
    assert_eq!(app.dashboard_cards()[0].status, "SERIAL QUEUED");
    app.active_tasks.get_mut(&key).unwrap().live_answer_sender =
        Some(tokio::sync::mpsc::unbounded_channel().0);
    assert_eq!(app.dashboard_cards()[0].status, "SERIAL STARTING");
    app.runtime_tx = Some(tokio::sync::mpsc::unbounded_channel().0);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Deferred {
        task_key: key,
        reason: "Waiting for Git commit".into(),
    }));
    assert_eq!(app.dashboard_cards()[0].status, "Waiting for Git commit");
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_startup_restore_hydrates_only_bounded_window() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 3;
    let mut runs = (0..8)
        .map(|index| {
            queued_recent_task(
                &root,
                "workflow",
                OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(index),
            )
        })
        .collect::<Vec<_>>();
    for run in &runs {
        write_resume_manifest(run);
    }
    app.recent_tasks = runs.iter().rev().cloned().collect();

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 3);
    let active_task_ids = app
        .active_tasks
        .values()
        .filter_map(|active| active.task_id)
        .collect::<Vec<_>>();
    assert_eq!(
        active_task_ids,
        runs.drain(..3)
            .map(|run| run.metadata.id)
            .collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_startup_restore_skips_dependency_waiting_records_when_runnable_task_fits_window()
{
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
    let dependency_store = ArtifactStore::open(&root, dependency.metadata.id).unwrap();
    let mut dependency_metadata = dependency_store.read_metadata().unwrap();
    dependency_store
        .set_task_status(&mut dependency_metadata, TaskStatus::Running)
        .unwrap();
    let mut waiting = queued_recent_task(
        &root,
        "waiting",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    waiting.metadata.status = TaskStatus::WaitingForDependencies;
    waiting.metadata.depends_on = vec![dependency.metadata.id];
    write_json(task_metadata_path(&waiting.task_dir), &waiting.metadata).unwrap();
    write_resume_manifest(&waiting);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest(&normal);
    app.recent_tasks = vec![normal.clone(), waiting.clone(), dependency];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(normal.metadata.id));
    assert_ne!(active.task_id, Some(waiting.metadata.id));
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_startup_restore_keeps_newly_unblocked_waiting_task_ahead_of_later_task() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
    let dependency_store = ArtifactStore::open(&root, dependency.metadata.id).unwrap();
    let mut dependency_metadata = dependency_store.read_metadata().unwrap();
    dependency_store
        .set_task_status(&mut dependency_metadata, TaskStatus::Completed)
        .unwrap();
    let mut waiting = queued_recent_task(
        &root,
        "waiting",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    waiting.metadata.status = TaskStatus::WaitingForDependencies;
    waiting.metadata.depends_on = vec![dependency.metadata.id];
    write_json(task_metadata_path(&waiting.task_dir), &waiting.metadata).unwrap();
    write_resume_manifest(&waiting);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest(&normal);
    app.recent_tasks = vec![normal.clone(), waiting.clone(), dependency];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(waiting.metadata.id));
    assert_ne!(active.task_id, Some(normal.metadata.id));
    assert_admission_pending(active);
    let waiting_metadata: TaskMetadata = read_json(task_metadata_path(&waiting.task_dir)).unwrap();
    assert_eq!(waiting_metadata.status, TaskStatus::Queued);
}

#[tokio::test]
async fn onboarding_settings_restart_and_omitted_tests_preserve_project_preferences() {
    use crate::workflows::types::ReviewMinimum;
    let (_temp, root) = temp_git_root();
    let path = crate::harness_config::config_path(&root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path,r#"{"automation":{"max_active_tasks":123},"review":{"minimum_impact":"high","max_auto_reworks":2},"queue":{"tests":[["delivery"]]}}"#).unwrap();
    let tui = tui_config_path(&root);
    fs::write(&tui,r#"{"tasks":{"max_active":1,"dashboard_max_age_hours":12},"workflow_overrides":{"plan_implement_review":{"tests":{"commands":[["workflow"]]}}}}"#).unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
        true, false,
    )));
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.max_active, Some(1));
    assert_eq!(wizard.minimum, ReviewMinimum::High);
    assert_eq!(
        wizard.effort,
        crate::harness_config::ReviewReworkEffort::Adaptive
    );
    wizard.max_active = None;
    wizard.minimum = ReviewMinimum::Low;
    wizard.effort = crate::harness_config::ReviewReworkEffort::AlwaysHigher;
    let mut newer: serde_json::Value = serde_json::from_slice(&fs::read(&tui).unwrap()).unwrap();
    newer["workflow_overrides"]["plan_implement_review"]["tests"]["commands"] = json!([["newer"]]);
    fs::write(&tui, newer.to_string()).unwrap();
    app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
    assert_eq!(app.max_active_tasks, default_max_active_tasks());
    assert_eq!(app.forgra_config.review.minimum_impact, ReviewMinimum::Low);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&tui).unwrap()).unwrap();
    assert_eq!(saved["tasks"], json!({"dashboard_max_age_hours":12}));
    assert_eq!(
        saved["workflow_overrides"]["plan_implement_review"]["tests"]["commands"],
        json!([["newer"]])
    );
    let config: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(config["review"]["rework_effort"], "always_higher");
    assert_eq!(config["review"]["max_auto_reworks"], 2);
    assert_eq!(config["queue"]["tests"], json!([["delivery"]]));
    assert_eq!(config["automation"]["max_active_tasks"], 123);
    drop(app);
    let mut app = TuiApp::new(root).unwrap();
    assert!(app.onboarding.is_none());
    app.start_onboarding_from_settings();
    let wizard = app.onboarding.as_mut().unwrap();
    assert_eq!(wizard.minimum, ReviewMinimum::Low);
    assert_eq!(
        wizard.effort,
        crate::harness_config::ReviewReworkEffort::AlwaysHigher
    );
    wizard.effort = crate::harness_config::ReviewReworkEffort::Same;
    assert_eq!(wizard.max_active, None);
    wizard.max_active = Some(1);
    wizard.minimum = ReviewMinimum::High;
    app.skip_onboarding();
    assert_eq!(
        app.forgra_config.review.rework_effort,
        Some(crate::harness_config::ReviewReworkEffort::AlwaysHigher)
    );
    assert_eq!(app.max_active_tasks_config, None);
    assert_eq!(app.forgra_config.review.minimum_impact, ReviewMinimum::Low);
}

#[test]
fn onboarding_project_tests_render_explicit_harness_status() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
            source: "local Cargo.toml heuristic".to_owned(),
            rationale: "Cargo manifest detected.".to_owned(),
            environment_setup: None,
        };
        onboarding.test_commands = onboarding.detection_result.commands.clone();
    }

    let pending_buffer = render_to_buffer(&mut app, 120, 30);
    let pending_text = buffer_to_text(&pending_buffer);
    let defaults_row = row_containing(&pending_buffer, "asking Codex for better test commands...")
        .map(|row| buffer_row_text(&pending_buffer, row, 0, pending_buffer.area.width))
        .expect("pending defaults row");
    assert!(defaults_row.contains("Defaults"), "{defaults_row}");
    assert!(
        defaults_row.contains("asking Codex for better test commands..."),
        "{defaults_row}"
    );
    assert!(
        row_contains_running_status_icon(&defaults_row, app.icon_mode),
        "{pending_text}"
    );
    assert!(pending_text.contains("Source"), "{pending_text}");
    assert!(
        pending_text.contains("local Cargo.toml heuristic"),
        "{pending_text}"
    );
    assert!(
        pending_text.contains("Cargo manifest detected."),
        "{pending_text}"
    );
    assert!(pending_text.contains("Test Commands"), "{pending_text}");
    assert!(pending_text.contains("cargo test"), "{pending_text}");
    assert!(pending_text.contains("[S Stop]"), "{pending_text}");

    app.onboarding.as_mut().unwrap().detection_pending = false;

    let ready_text = render_to_text(&mut app, 120, 30);
    assert!(ready_text.contains("Defaults  ready"), "{ready_text}");
    assert!(
        ready_text.contains("local Cargo.toml heuristic"),
        "{ready_text}"
    );
}

#[tokio::test]
async fn onboarding_project_tests_enter_applies_and_p_does_not() {
    let (_temp, root) = temp_git_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-enter-apply");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.test_commands = vec![check];
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert_eq!(onboarding.step, OnboardingStep::Tests);
        assert!(onboarding.editing_command.is_none());
        assert!(!onboarding.test_run_pending);
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    assert!(app.onboarding.as_ref().unwrap().editing_command.is_some());
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert!(app.onboarding.as_ref().unwrap().editing_command.is_none());

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
}

#[tokio::test]
async fn onboarding_project_tests_enter_accepts_draft_without_applying() {
    let (_temp, root) = temp_git_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let check = passing_onboarding_test_command(&root, "onboarding-enter-draft");
    app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_doctor_report(
        HarnessKind::Codex,
        true,
    )));
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.detection_started = true;
        onboarding.test_commands = vec![check.clone()];
    }

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('\''), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(onboarding.editing_command.is_some());
        assert!(!onboarding.test_run_pending);
        assert_eq!(onboarding.test_commands, vec![check.clone()]);
    }
    assert!(
        render_to_text(&mut app, 80, 24).contains("invalid command syntax"),
        "invalid draft should stay open with an error"
    );

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert!(app.onboarding.as_ref().unwrap().editing_command.is_none());

    app.handle_onboarding_key(
        KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
        &app_tx,
    )
    .unwrap();
    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    {
        let onboarding = app.onboarding.as_ref().unwrap();
        assert!(onboarding.editing_command.is_none());
        assert!(!onboarding.test_run_pending);
        assert_eq!(onboarding.test_commands, vec![check]);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);

    app.handle_onboarding_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx)
        .unwrap();
    assert!(app.onboarding.as_ref().unwrap().test_run_pending);
    receive_and_handle_onboarding_test_run_finished(&mut app, &mut app_rx).await;
    assert!(app.onboarding.is_none(), "{:?}", app.error_message);
}

#[tokio::test]
async fn stale_project_refresh_preserves_two_successive_profile_edits() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(app.start_project_refresh_worker_if_needed(&tx, Instant::now()));
    let stale = rx.recv().await.unwrap();
    let role = HarnessRole::WorkflowAsk;
    let mut first = app.effective_role_profile(role);
    first.model = Some("first-edit".into());
    app.set_role_profile(role, first);
    app.handle_tui_message(stale);
    let mut second = app.effective_role_profile(role);
    second.effort = Some("high".into());
    app.set_role_profile(role, second);
    let (config, _) = crate::harness_config::load_forgra_config(&root);
    let profile = &config.harness_profiles[&config.roles[&role]];
    assert_eq!(profile.model.as_deref(), Some("first-edit"));
    assert_eq!(profile.effort.as_deref(), Some("high"));
}

#[test]
fn chat_draft_legacy_startup_and_pane_switches() {
    let (_temp, root) = temp_root();
    let path = tui_config_path(&root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, r#"{"composer":{"mode":"interactive","workflow":"ask","interactive_harness":"antigravity","interactive_preset":"review"}}"#).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, "ask");
    let dashboard = app.active_pane_id;
    app.composer.focus = ComposerFocus::Mode;
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for key in [
        enter,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        enter,
    ] {
        app.handle_key(key, &tx, &logs).unwrap();
    }
    assert_eq!(
        app.focused_chat().unwrap().harness,
        InteractiveHarness::Antigravity
    );
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
    app.composer.set_prompt("chat text".into());
    render_to_text(&mut app, 180, 40);
    app.split_active_pane_right();
    let chat = app.active_pane_id;
    assert_ne!(chat, dashboard);
    app.focus_pane(dashboard);
    assert_eq!(app.composer.mode, ComposerMode::Workflow);
    assert_eq!(app.composer.workflow_id, "ask");
    app.composer.set_prompt("workflow text".into());
    app.focus_pane(chat);
    assert_eq!(app.composer.prompt, "chat text");
    app.focus_pane(dashboard);
    assert_eq!(app.composer.prompt, "workflow text");
}

#[test]
fn chat_clear_linked_startup_recovers_images_and_cleanup_discards_hidden_input() {
    for harness in InteractiveHarness::all() {
        for cleanup in [false, true] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(vec![]);
            app.open_chat_draft(harness, InteractivePreset::Plan, 0);
            let id = app.active_pane_tab_id().unwrap();
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            app.composer.set_prompt("first".into());
            app.handle_key(enter, &tx, &logs).unwrap();
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
            app.composer.chat_approval = Some(ApprovalPolicy::AskUser);
            app.composer.set_prompt("/fresh second".into());
            app.add_composer_png_attachment(composer_png_attachment("second.png", 2, 1, 8))
                .unwrap();
            app.handle_key(enter, &tx, &logs).unwrap();
            let linked = app.active_pane_tab_id().unwrap();
            assert_ne!(linked, id, "{:?}", app.error_message);
            assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::AskUser));
            assert_eq!(
                app.interactive_harness_options(harness, InteractivePreset::Default)
                    .approval_policy,
                Some(ApprovalPolicy::AskUser)
            );
            let session = app.focused_chat().unwrap().session_id;
            app.clear_chat_in_place();
            app.composer.set_prompt("unrelated".into());
            app.handle_codex_session_event(
                linked,
                CodexSessionEvent::Failed {
                    error: "startup failed".into(),
                },
            );
            assert_eq!(app.composer.prompt, "unrelated");
            if cleanup {
                let draft = app.failed_chat_drafts[&session];
                app.cleanup_interactive_session_card(session);
                assert!(!app.failed_chat_drafts.contains_key(&session));
                assert!(!app.chat_drafts.contains_key(&draft));
                assert!(app.tab_index_by_id(linked).is_none());
            } else {
                app.open_interactive_session_card(session);
                assert_eq!(app.composer.prompt, "second");
                assert_eq!(app.composer.image_attachments.len(), 1);
            }
            assert_eq!(app.captured_chat_launches.unwrap().len(), 2);
        }
    }
}

#[test]
fn side_panel_startup_and_resize_use_saved_width_in_automatic_mode() {
    for (panel_width, cutoff) in [(32, 116), (42, 126)] {
        let (_temp, root) = temp_root();
        for wide in [true, false] {
            save_tui_state(
                &root,
                TuiState {
                    side_panel_width: Some(panel_width),
                    side_panel_visible: Some(!wide),
                    side_panel_auto_hidden: Some(wide),
                    active_side_panel: Some("git".to_owned()),
                    focus_pane: Some("side".to_owned()),
                    ..TuiState::default()
                },
            )
            .unwrap();
            let mut app = test_app(root.clone());
            for (index, visible) in [wide, !wide, wide].into_iter().enumerate() {
                let width = if visible { cutoff } else { cutoff - 1 };
                let buffer = render_to_buffer(&mut app, width, 24);
                assert_eq!(app.layout.activity_rail.unwrap().width, 3);
                assert_eq!(app.layout.side_panel.is_some(), visible);
                assert_eq!(app.active_side_panel, SidePanel::Git);
                assert_eq!(
                    activity_rail_item_is_active(&app, &buffer, ActivityRailItem::Git),
                    visible
                );
                if visible {
                    assert_eq!(app.layout.main_content.unwrap().width, 80);
                }
                if index == 0 && wide {
                    assert_eq!(app.focus_pane, FocusPane::Side);
                } else {
                    assert_eq!(app.focus_pane, FocusPane::Main);
                }
            }
        }
    }
}

#[test]
fn review_during_startup_recovers_both_inputs_independently() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.cached_skill_names = vec!["inspect".into()];
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        let old_id = app.active_pane_tab_id().unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.composer.set_prompt("First message".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        let original = app.focused_chat().unwrap().session_id;
        app.composer.set_prompt("/review ".into());
        app.handle_composer_paste_text("/inspect one\ntwo\nthree");
        let input = app.composer.prompt.clone();
        app.add_composer_png_attachment(composer_png_attachment("new.png", 2, 1, 8))
            .unwrap();
        let images = app.composer.image_attachments.clone();
        app.handle_key(enter, &tx, &logs).unwrap();
        let review_id = app.active_pane_tab_id().unwrap();
        assert_ne!(old_id, review_id);
        let launch = &app.captured_chat_launches.as_ref().unwrap()[1];
        assert_eq!(launch.review, Some(super::super::ReviewTarget::Custom));
        assert_eq!(
            launch.skill.as_deref(),
            (harness != InteractiveHarness::Claude).then_some("inspect")
        );
        if harness == InteractiveHarness::Claude {
            assert!(launch.prompt.contains("/inspect"));
        }
        assert!(launch.prompt.contains("one\ntwo\nthree"));
        assert_eq!(launch.image_attachments.len(), 1);
        assert_eq!(launch.display_prompt.as_deref(), Some(input.as_str()));
        if harness == InteractiveHarness::Antigravity {
            assert_eq!(
                launch.harness_options.model.as_deref(),
                Some("Gemini Hydrogen")
            );
            assert_eq!(launch.harness_options.effort.as_deref(), Some("High"));
        }
        for id in [old_id, review_id] {
            app.handle_codex_session_event(
                id,
                CodexSessionEvent::Failed {
                    error: "startup failed".into(),
                },
            );
        }
        assert!(app.focused_chat().unwrap().is_draft);
        assert_eq!(app.composer.prompt, input);
        assert_eq!(app.composer.collapsed_pastes.len(), 1);
        assert_eq!(app.composer.image_attachments, images);
        assert!(app.composer.prompt_history.is_empty());
        app.open_interactive_session_card(original);
        assert_eq!(app.active_pane_tab_id(), Some(old_id));
        assert_eq!(app.composer.prompt, "First message");
        assert!(app.composer.image_attachments.is_empty());
        assert_eq!(app.captured_chat_launches.unwrap().len(), 2);
    }
}
