use super::*;

#[test]
fn parent_task_subtask_detail_lists_ordered_children_and_parent_card_opens_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::WaitingForUser,
    );
    let parent_id = parent.metadata.id;
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    app.recent_tasks = vec![parent, first, second];
    app.selected_task_card = Some(TaskCardSelection::Recent(parent_id));

    let parent_run = app.recent_task(parent_id).expect("parent task");
    let subtask_text = subtask_detail_lines(&app, parent_run)
        .expect("subtask detail lines")
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(subtask_text.contains("1. completed  first child"));
    assert!(subtask_text.contains(&short_task_id(first_id)));
    assert!(subtask_text.contains("2. waiting-for-user  second child"));
    assert!(subtask_text.contains(&short_task_id(second_id)));

    app.open_selected_dashboard_task();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == parent_id
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn checkout_gate_capacity_holds_unrelated_task_then_starts_when_slot_frees() {
    use crate::checkout_gate as gate;
    let (_temp, root) = temp_git_root();
    let owner = queued_recent_task(&root, "owner", OffsetDateTime::UNIX_EPOCH);
    gate::register(&root, &owner.metadata).unwrap();
    let running = queued_recent_task(
        &root,
        "running",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    let unrelated = queued_recent_task(
        &root,
        "unrelated",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest(&unrelated);

    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    app.recent_tasks = vec![running.clone(), unrelated.clone(), owner.clone()];
    super::super::project_fixture_tasks(&mut app);
    assert!(
        app.dashboard_task_projections
            .get(&unrelated.metadata.id)
            .unwrap()
            .git_wait
            .is_none()
    );
    let running_key = insert_scheduler_task(
        &mut app,
        &running,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let unrelated_key = insert_scheduler_task(
        &mut app,
        &unrelated,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);
    assert_eq!(
        app.active_tasks[&unrelated_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert!(
        app.active_tasks[&unrelated_key]
            .live_answer_sender
            .is_none()
    );
    assert!(gate::owns(&root, &owner.metadata).unwrap());

    app.active_tasks.remove(&running_key);
    app.try_start_queued_tasks(&app_tx);
    assert_admission_pending(&app.active_tasks[&unrelated_key]);
    assert!(gate::owns(&root, &owner.metadata).unwrap());
}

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
fn task_status_palette_tracks_retries_and_delivery_transitions() {
    for attempts in [1, 2] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        app.palette = ThemePalette::light();
        app.set_side_panel_visible(false);
        let mut run = dashboard_recent_task(&root, "palette", TaskStatus::Running);
        let id = run.metadata.id;
        run.metadata.steps[0].attempts = attempts;
        run.metadata.steps[0].status = StepStatus::Running;
        app.recent_tasks = vec![run];
        app.selected_task_card = Some(TaskCardSelection::Recent(id));
        let running = if attempts == 1 {
            FooterTone::Accent
        } else {
            FooterTone::Warning
        };
        let completed = if attempts == 1 {
            FooterTone::Success
        } else {
            FooterTone::Warning
        };
        assert_task_status_palette(&mut app, "RUNNING", running, true);
        app.recent_tasks[0].metadata.status = TaskStatus::Completed;
        app.recent_tasks[0].metadata.steps[0].status = StepStatus::Completed;
        assert_task_status_palette(&mut app, "COMPLETED", completed, false);
        app.dashboard_task_projections
            .entry(id)
            .or_default()
            .final_patch_ready = true;
        assert_task_status_palette(&mut app, "COMMIT-READY", completed, false);
        write_task_delivery_queue_item(&root, id, QueueItemStatus::Pending);
        app.refresh_queue();
        assert_task_status_palette(&mut app, "GIT-QUEUED", completed, false);
        app.queue_items[0].status = QueueItemStatus::Running;
        assert_task_status_palette(&mut app, "APPLYING", FooterTone::Accent, true);
        app.queue_items[0].status = QueueItemStatus::Blocked;
        assert_task_status_palette(&mut app, "QUEUE-BLOCKED", FooterTone::Error, false);
        app.queue_items[0].status = QueueItemStatus::Running;
        assert_task_status_palette(&mut app, "APPLYING", FooterTone::Accent, true);
        app.queue_items[0].status = QueueItemStatus::Succeeded;
        mark_recent_task_committed(&mut app.recent_tasks[0]);
        assert_task_status_palette(&mut app, "COMMITTED", completed, false);
        app.recent_tasks[0]
            .metadata
            .git_commit
            .as_mut()
            .unwrap()
            .branch = Some("task/test".into());
        assert_task_status_palette(&mut app, "TASK-BRANCH", completed, false);
        mark_recent_task_pr_created(&mut app.recent_tasks[0]);
        assert_task_status_palette(&mut app, "PR-CREATED", completed, false);
    }
}

#[test]
fn task_step_executor_label_uses_graph_step_kind_over_legacy_harness_metadata() {
    let (_temp, root) = temp_root();
    let tests = reworkable_tests_blocked_task(&root);

    assert_eq!(
        task_step_executor_label(&tests, tests.metadata.step("implement").unwrap()),
        "FakeCodex"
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
fn task_label_editor_saves_active_task_labels_and_reports_errors() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "label edit", TaskStatus::Running);
    let task_id = run.metadata.id;
    ArtifactStore::create(&root, &run.metadata).unwrap();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "label edit");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);

    app.open_label_editor_for_task_selection(TaskCardSelection::Active(task_key));
    assert!(app.task_label_editor.is_some());
    app.handle_paste("review, blocked Review").unwrap();
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.task_label_editor.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.labels, vec!["review", "blocked"]);
    assert_eq!(
        app.recent_tasks[0].metadata.labels,
        vec!["review", "blocked"]
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {task_id} labels: #review #blocked").as_str())
    );

    app.open_task_label_editor(task_id);
    if let Some(editor) = app.task_label_editor.as_mut() {
        editor.edit.text = "bad=value".to_owned();
        editor.edit.cursor = editor.edit.text.len();
    }
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(app.task_label_editor.is_some());
    assert!(app.error_message.as_deref().unwrap().contains("equals"));
    app.handle_task_label_editor_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.task_label_editor.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.labels, vec!["review", "blocked"]);
}

#[test]
fn keyed_run_events_update_independent_active_tasks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (first_key, first_tab) = seed_active_task_tab(&mut app, "first");
    let (second_key, _) = seed_active_task_tab(&mut app, "second");
    let first_task_id = uuid::Uuid::new_v4();

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key: first_key,
        event: crate::task_runner::TaskEvent::Started {
            task_id: first_task_id,
            task_dir: task_root(&root, first_task_id),
        },
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key: first_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "first log".to_owned(),
            },
        ),
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key: second_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stderr {
                step_id: "review".to_owned(),
                chunk: "second log".to_owned(),
            },
        ),
    }));

    let first = app.active_tasks.get(&first_key).unwrap();
    let second = app.active_tasks.get(&second_key).unwrap();
    assert_eq!(first.task_id, Some(first_task_id));
    assert!(first.log_tail.join("").contains("first log"));
    assert!(second.log_tail.join("").contains("second log"));
    assert!(!second.log_tail.join("").contains("first log"));
    assert!(matches!(
        app.tabs.iter().find(|tab| tab.id == first_tab).map(|tab| &tab.kind),
        Some(MainTabKind::ActiveTask(tab)) if tab.task_id == Some(first_task_id)
    ));
}

#[test]
fn step_started_event_refreshes_tasks_and_footer_without_log_text() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let worktree = forgra_root(&root)
        .join("worktrees")
        .join(task_id.to_string())
        .join("implement");
    fs::create_dir_all(&worktree).unwrap();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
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
        started_at: None,
        completed_at: None,
    }];
    let task_dir = task_root(&root, task_id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::StepStarted {
            task_id,
            step_id: "implement".to_owned(),
            worktree: Some(worktree),
            transcript_path: None,
            transcript_boundary: 0,
        },
    }));

    let recent = app
        .recent_task(task_id)
        .expect("step event refreshed tasks");
    assert_eq!(
        recent.metadata.step("implement").unwrap().status,
        StepStatus::Running
    );
    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.task_id, Some(task_id));
    assert_eq!(active.task_dir, Some(task_dir));
    assert!(active.log_tail.is_empty());
    assert!(active.terminal.raw_bytes().is_empty());
    assert_eq!(
        app.footer_field(FooterField::Worktrees).unwrap(),
        ("worktrees 1/1".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn usage_only_harness_event_resets_active_task_activity() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let old_activity = OffsetDateTime::UNIX_EPOCH;
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .last_activity_at = Some(old_activity);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Usage {
                step_id: "plan".to_owned(),
                usage: StepUsageMetrics::default(),
                request_usage: Vec::new(),
            },
        ),
    }));

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(
        active
            .last_activity_at
            .is_some_and(|last_activity| last_activity > old_activity)
    );
    assert!(active.log_tail.is_empty());
    assert!(active.terminal.raw_bytes().is_empty());
}

#[test]
fn lifecycle_run_events_seed_active_task_activity() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .last_activity_at
            .is_none()
    );

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Started {
            task_id,
            task_dir: task_root(&root, task_id),
        },
    }));

    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .last_activity_at
            .is_some()
    );
    let old_activity = OffsetDateTime::UNIX_EPOCH;
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .last_activity_at = Some(old_activity);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::StepStarted {
            task_id,
            step_id: "implement".to_owned(),
            worktree: None,
            transcript_path: None,
            transcript_boundary: 0,
        },
    }));

    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .last_activity_at
            .is_some_and(|last_activity| last_activity > old_activity)
    );
}

#[test]
fn step_start_keeps_detached_run_hidden_by_default() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let dashboard_id = app.active_tab_id().unwrap();
    let (task_key, task_id) = seed_detached_active_task(&mut app, &root, "test");

    send_step_started(&mut app, task_key, task_id);

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(active_task_tab_count(&app, task_key), 0);
}

#[test]
fn step_start_keeps_existing_tab_visible_without_focusing_it() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "test");
    let task_dir = task_root(&root, task_id);
    if let Some(active) = app.active_tasks.get_mut(&task_key) {
        active.task_id = Some(task_id);
        active.task_dir = Some(task_dir);
    }
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let source_pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != app.active_pane_id)
        .unwrap()
        .id;
    app.focus_pane(source_pane);
    assert_ne!(app.active_pane_tab_id(), Some(tab_id));

    send_step_started(&mut app, task_key, task_id);

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, Some(tab_id));
    assert!(!active.detached);
    assert_ne!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(active_task_tab_count(&app, task_key), 1);
}

#[test]
fn step_start_keeps_existing_tab_visible_from_background() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "test");
    if let Some(active) = app.active_tasks.get_mut(&task_key) {
        active.task_id = Some(task_id);
        active.task_dir = Some(task_root(&root, task_id));
    }
    app.open_core_tab(MainView::Dashboard);
    let dashboard_id = app.active_tab_id().unwrap();

    send_step_started(&mut app, task_key, task_id);

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, Some(tab_id));
    assert!(!active.detached);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert_eq!(active_task_tab_count(&app, task_key), 1);
    assert!(app.tab_by_id(tab_id).is_some());
}

#[test]
fn keyed_run_completion_removes_only_finished_active_task() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (first_key, _) = seed_active_task_tab(&mut app, "first");
    let (second_key, _) = seed_active_task_tab(&mut app, "second");
    let task_id = uuid::Uuid::new_v4();
    app.active_tasks.get_mut(&first_key).unwrap().task_id = Some(task_id);
    write_task_with_id(&root, task_id, "first", TaskStatus::Completed);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key: first_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id,
            status: TaskStatus::Completed,
            task_dir: task_root(&root, task_id),
        }),
    }));

    assert!(!app.active_tasks.contains_key(&first_key));
    assert!(app.active_tasks.contains_key(&second_key));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.id == task_id)
    );
}

#[test]
fn active_task_refresh_reloads_metadata_while_run_remains_active() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: StepStatus::Pending,
        pending_question: None,
        attempts: 0,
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
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    {
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.task_id = Some(metadata.id);
        active.task_dir = Some(store.root().to_path_buf());
    }

    metadata.status = TaskStatus::Running;
    let worktree = forgra_root(&root)
        .join("worktrees")
        .join(metadata.id.to_string())
        .join("implement");
    metadata
        .update_step("implement", |step| {
            step.mark_running(Some(worktree.clone()));
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    app.refresh_active_tasks();

    assert!(app.active_tasks.contains_key(&task_key));
    let refreshed = app.recent_task(metadata.id).unwrap();
    assert_eq!(refreshed.metadata.status, TaskStatus::Running);
    assert_eq!(refreshed.metadata.steps[0].status, StepStatus::Running);
    assert_eq!(refreshed.metadata.steps[0].worktree, Some(worktree));
}

#[test]
fn refresh_active_tasks_updates_known_active_metadata_without_recovering_orphans() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let active_id = write_task_with_status(
        &root,
        "active",
        TaskStatus::Running,
        StepStatus::Running,
        OffsetDateTime::UNIX_EPOCH,
    );
    let orphan_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, orphan_id, "orphan");
    let (task_key, _) = seed_active_task_tab(&mut app, "active");
    {
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.task_id = Some(active_id);
        active.task_dir = Some(task_root(&root, active_id));
    }

    let metadata_path = task_metadata_path(&task_root(&root, active_id));
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.title = "active changed".to_owned();
    metadata.updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(30);
    write_json(&metadata_path, &metadata).unwrap();

    app.refresh_active_tasks();

    assert_eq!(
        app.recent_task(active_id).unwrap().metadata.title,
        "active changed"
    );
    let orphan: TaskMetadata = read_json(task_metadata_path(&task_root(&root, orphan_id))).unwrap();
    assert_eq!(orphan.status, TaskStatus::Running);
    assert_eq!(orphan.steps[0].status, StepStatus::Running);
}

#[test]
fn task_refresh_and_active_upsert_update_chart_loc_cache_from_patch_signature() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.charts.filters.time = ChartsTimeFilter::All;
    let task_id = write_task_with_status(
        &root,
        "chart-cache",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let task_dir = task_root(&root, task_id);
    let write_final_patch = |lines| {
        fs::write(task_dir.join("final.patch"), large_added_lines_patch(lines)).unwrap();
    };

    write_final_patch(4);
    reset_chart_loc_load_count();
    app.refresh_tasks();
    assert_eq!(chart_loc_load_count(), 0);
    app.refresh_chart_cache();
    assert_eq!(chart_loc_load_count(), 1);
    assert_eq!(
        app.charts.cached_aggregation().unwrap().totals.loc.total(),
        4
    );

    write_final_patch(9);
    app.refresh_tasks();
    assert_eq!(chart_loc_load_count(), 1);
    app.refresh_chart_cache();
    assert_eq!(chart_loc_load_count(), 2);
    assert_eq!(
        app.charts.cached_aggregation().unwrap().totals.loc.total(),
        9
    );

    let (task_key, _) = seed_active_task_tab(&mut app, "chart-cache");
    {
        let active = app.active_tasks.get_mut(&task_key).unwrap();
        active.task_id = Some(task_id);
        active.task_dir = Some(task_dir.clone());
    }
    write_final_patch(12);
    app.refresh_active_tasks();
    assert_eq!(chart_loc_load_count(), 2);
    app.refresh_chart_cache();
    assert_eq!(chart_loc_load_count(), 3);
    assert_eq!(
        app.charts.cached_aggregation().unwrap().totals.loc.total(),
        12
    );
}

#[test]
fn refresh_tasks_preserves_aborted_blocked_task_metadata() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let task_id = write_task_with_status(
        &root,
        "legacy aborted",
        TaskStatus::Blocked,
        StepStatus::Failed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let metadata_path = task_metadata_path(&task_root(&root, task_id));
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.steps[0].error = Some("aborted by user".to_owned());
    write_json(&metadata_path, &metadata).unwrap();

    app.refresh_tasks();

    let recent = app.recent_task(task_id).unwrap();
    assert_eq!(recent.metadata.status, TaskStatus::Blocked);
    assert_eq!(recent.metadata.steps[0].status, StepStatus::Failed);
    assert!(!task_resume_action_available(recent));
    let persisted: TaskMetadata = read_json(&metadata_path).unwrap();
    assert_eq!(persisted.status, TaskStatus::Blocked);
    assert_eq!(persisted.steps[0].status, StepStatus::Failed);
}

#[test]
fn refresh_tasks_keeps_ordinary_failed_blocked_task_non_resumable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let task_id = write_task_with_status(
        &root,
        "ordinary blocked",
        TaskStatus::Blocked,
        StepStatus::Failed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let metadata_path = task_metadata_path(&task_root(&root, task_id));
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.steps[0].error =
        Some("harness headless pty timed out after 30s\nterminal tail: aborted by user".to_owned());
    write_json(&metadata_path, &metadata).unwrap();

    app.refresh_tasks();

    let recent = app.recent_task(task_id).unwrap();
    assert_eq!(recent.metadata.status, TaskStatus::Blocked);
    assert!(!task_resume_action_available(recent));
    let persisted: TaskMetadata = read_json(&metadata_path).unwrap();
    assert_eq!(persisted.status, TaskStatus::Blocked);
}

#[test]
fn apply_confirmation_enqueues_task_delivery_item() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let run = persist_dashboard_recent_task(
        &root,
        dashboard_recent_task(&root, "apply confirmation", TaskStatus::Completed),
    );
    write_dashboard_final_patch(&run);
    let task_id = run.metadata.id;
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    let should_quit = app
        .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
        .unwrap();

    assert!(!should_quit);
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn apply_shortcut_blocks_existing_task_delivery_items() {
    for status in [
        QueueItemStatus::Pending,
        QueueItemStatus::Running,
        QueueItemStatus::Succeeded,
        QueueItemStatus::Failed,
        QueueItemStatus::Blocked,
        QueueItemStatus::Conflict,
        QueueItemStatus::ConfirmationRequired,
        QueueItemStatus::Interrupted,
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        let run =
            dashboard_recent_task(&root, &format!("blocked-{status:?}"), TaskStatus::Completed);
        let task_id = run.metadata.id;
        write_dashboard_final_patch(&run);
        write_task_delivery_queue_item(&root, task_id, status);
        app.refresh_queue();
        app.recent_tasks = vec![run];
        app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

        drive_core_tab_key(
            &mut app,
            MainView::Dashboard,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
            &app_tx,
        );

        assert!(app.confirmation.is_none(), "{status:?}");
        assert_eq!(
            app.error_message.as_deref(),
            Some("task is already in the git queue"),
            "{status:?}"
        );

        let should_quit = app
            .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
            .unwrap();
        assert!(!should_quit);
        assert_eq!(
            QueueStore::new(root.clone()).list_items().unwrap().len(),
            1,
            "{status:?}"
        );
    }
}

#[test]
fn step_failure_dialog_drag_copy_uses_exact_text_range() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "failed",
        TaskStatus::Failed,
        &[("build", Some("alpha beta gamma\nsecond line"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 20);
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");

    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        body.text_area.x.saturating_add(6),
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        body.text_area.x.saturating_add(9),
        body.text_area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        body.text_area.x.saturating_add(9),
        body.text_area.y,
    ));
    let (app_tx, log_tx) = test_channels();
    render_to_text(&mut app, 42, 16);
    render_to_text(&mut app, 200, 60);
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("beta"));
}

#[test]
fn step_failure_dialog_button_focus_right_enter_dismisses_default_enter_opens_output() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (open_task_id, open_task_dir) = write_step_error_task(
        &root,
        "open failure",
        TaskStatus::Failed,
        &[("implement", Some("open this failure"))],
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, open_task_id, open_task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        open_task_id,
        open_task_dir,
        TaskStatus::Failed,
    );
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        step_failure_button_hit(&app, StepFailureDialogButton::OpenRun).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == open_task_id
    ));

    let (dismiss_task_id, _) = write_step_error_task(
        &root,
        "dismiss failure",
        TaskStatus::Failed,
        &[("review", Some("dismiss this failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(dismiss_task_id);
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        step_failure_button_hit(&app, StepFailureDialogButton::Dismiss).area,
    );
    assert_eq!(
        app.focused_step_failure_dialog_button(),
        StepFailureDialogButton::Dismiss
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == dismiss_task_id
    ));
}

#[test]
fn step_failure_dialog_escape_and_dismiss_click_close_it() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "dismiss failure",
        TaskStatus::Failed,
        &[("implement", Some("first failure"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "dismiss click failure",
        TaskStatus::Failed,
        &[("review", Some("second failure"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let dismiss = step_failure_button_hit(&app, StepFailureDialogButton::Dismiss);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        dismiss.area.x,
        dismiss.area.y,
    ));

    assert!(app.pending_step_failure_dialog().is_none());
}

#[test]
fn step_failure_dialog_only_comes_from_current_session_failed_finish() {
    let (_temp, root) = temp_root();
    write_step_error_task(
        &root,
        "historical failure",
        TaskStatus::Failed,
        &[("implement", Some("old failure"))],
    );
    let mut app = test_app(root.clone());

    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!render_to_text(&mut app, 100, 24).contains("Step failed"));

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "clean current finish",
        TaskStatus::Completed,
        &[("implement", None)],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    assert!(app.pending_step_failure_dialog().is_none());

    let (task_id, task_dir) = write_step_error_task(
        &root,
        "waiting current finish",
        TaskStatus::WaitingForUser,
        &[("plan", Some("should not notify while waiting"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        task_id,
        task_dir,
        TaskStatus::WaitingForUser,
    );
    assert!(app.pending_step_failure_dialog().is_none());
}

#[test]
fn step_failure_dialogs_queue_in_finish_order_and_allow_repeated_task_ids() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (run_a, dir_a) = write_step_error_task(
        &root,
        "failure a",
        TaskStatus::Failed,
        &[("implement", Some("first failure"))],
    );
    let (run_b, dir_b) = write_step_error_task(
        &root,
        "failure b",
        TaskStatus::Failed,
        &[("review", Some("second failure"))],
    );

    let key_a = seed_active_task_for_finished_task(&mut app, run_a, dir_a.clone());
    finish_task_ok(&mut app, key_a, run_a, dir_a.clone(), TaskStatus::Failed);
    let key_b = seed_active_task_for_finished_task(&mut app, run_b, dir_b.clone());
    finish_task_ok(&mut app, key_b, run_b, dir_b, TaskStatus::Failed);
    let key_a_retry = seed_active_task_for_finished_task(&mut app, run_a, dir_a.clone());
    finish_task_ok(&mut app, key_a_retry, run_a, dir_a, TaskStatus::Failed);

    let queued = app
        .step_failure_dialogs
        .iter()
        .map(|dialog| (dialog.task_id, dialog.reason.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        queued,
        vec![
            (run_a, "first failure"),
            (run_b, "second failure"),
            (run_a, "first failure")
        ]
    );
}

#[test]
fn step_failure_dialog_reason_wraps_at_word_boundaries() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let reason = "alpha beta gamma delta epsilon zeta eta theta iota kappa UnbrokenWord tail";
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "word failure",
        TaskStatus::Failed,
        &[("implement", Some(reason))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 70, 24);
    let body = app
        .layout
        .step_failure_body_hit
        .as_ref()
        .expect("failure body");

    assert!(text_position(&buffer, "UnbrokenWord").is_some());
    assert!(body.row_count > 1);
    for button in &app.layout.step_failure_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
    }
}

#[test]
fn completion_result_dialog_scrolls_and_open_task_click_opens_output() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let answer = numbered_plan_lines(80).replace("plan body", "ask answer");
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Long answer", &answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 18);
    let body = app
        .layout
        .completion_result_body_hit
        .clone()
        .expect("completion body hit");
    assert!(body.max_scroll > 0);
    assert!(body.row_count > body.viewport_height as usize);
    assert!(
        text.contains(&format!(
            "Ask 1-{}/{}",
            body.viewport_height, body.row_count
        )),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_completion_result_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        body.content_area.x,
        body.content_area.y,
    ));
    let scroll_after_mouse = app
        .pending_completion_result_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_mouse > scroll_after_key);
    render_to_buffer(&mut app, 200, 130);
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        0
    );
    render_to_buffer(&mut app, 100, 18);
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        scroll_after_mouse
    );

    render_to_text(&mut app, 100, 18);
    let open = completion_result_button_hit(&app, CompletionResultDialogButton::OpenRun);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        open.area.x,
        open.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
}

#[tokio::test]
async fn resume_ignores_background_task_tab() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let output_tab_id = app.active_pane_tab_id().unwrap();
    app.open_core_tab(MainView::Dashboard);
    let dashboard_tab_id = app.active_pane_tab_id().unwrap();
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_tab_id));
    assert!(matches!(
        app.tab_by_id(output_tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(task_id))
        .expect("resumed run");
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
}

#[test]
fn task_tab_titles_truncate_only_the_task_title_portion() {
    let (_temp, root) = temp_root();
    let hidden_tail = "hidden tab title tail";
    let long_title = format!(
        "Implement a very long transcript tab title that exceeds sixty display columns {hidden_tail}"
    );
    let run = dashboard_recent_task(&root, &long_title, TaskStatus::Completed);
    fs::create_dir_all(&run.task_dir).unwrap();
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let title = app.tab_title(&app.tabs[app.active_tab]);
    assert_eq!(
        title
            .strip_prefix("Artifacts: ")
            .map(UnicodeWidthStr::width),
        Some(60)
    );
    assert!(title.contains('…'));
    assert!(!title.contains(hidden_tail));

    let (task_key, tab_id) = seed_active_task_tab(&mut app, &long_title);
    let running_title = app.tab_title(app.tabs.iter().find(|tab| tab.id == tab_id).unwrap());
    assert_eq!(
        running_title
            .strip_prefix("Running: ")
            .map(UnicodeWidthStr::width),
        Some(60)
    );
    assert!(running_title.contains('…'));
    assert!(!running_title.contains(hidden_tail));

    app.recent_tasks[0]
        .metadata
        .input
        .as_mut()
        .unwrap()
        .user_prompt = long_title;
    app.active_tasks.get_mut(&task_key).unwrap().task_id = Some(task_id);
    let tab = app.tabs.iter_mut().find(|tab| tab.id == tab_id).unwrap();
    if let MainTabKind::ActiveTask(active_tab) = &mut tab.kind {
        active_tab.task_id = Some(task_id);
    }
    let completed_title = app.tab_title(app.tabs.iter().find(|tab| tab.id == tab_id).unwrap());
    assert_eq!(
        completed_title
            .strip_prefix("Task: ")
            .map(UnicodeWidthStr::width),
        Some(60)
    );
    assert!(completed_title.contains('…'));
    assert!(!completed_title.contains(hidden_tail));
}

#[test]
fn footer_task_status_uses_task_delivery_queue_presentation() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "footer queued", TaskStatus::Completed);
    let task_id = run.metadata.id;
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Failed);
    let mut app = test_app(root);
    app.refresh_queue();
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    assert_eq!(
        app.footer_task_status(),
        Some(("queue-blocked".to_owned(), FooterTone::Error))
    );
}

#[test]
fn active_task_tab_with_empty_terminal_renders_starting_placeholder() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    seed_active_task_tab(&mut app, "test");

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
}

#[test]
fn active_task_tab_with_control_only_terminal_renders_starting_placeholder() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "\x1b[2J\x1b[H".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
}

#[test]
fn active_task_chunks_before_render_are_parsed_on_next_render() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    for chunk in ["first chunk\r\n", "second chunk\r\n"] {
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
            task_key,
            event: crate::task_runner::TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::Stdout {
                    step_id: "plan".to_owned(),
                    chunk: chunk.to_owned(),
                },
            ),
        }));
    }

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(!active.terminal.pending_bytes().is_empty());
    assert!(!active.terminal.screen().contents().contains("second chunk"));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("first chunk"));
    assert!(text.contains("second chunk"));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.terminal.pending_bytes().is_empty());
    assert!(active.terminal.screen().contents().contains("second chunk"));
}

#[test]
fn active_task_cursor_redraw_shows_final_terminal_state_after_deferred_parse() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "Thinking\rDone\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Done"));
    assert!(!text.contains("Thinking"));
}

#[test]
fn active_task_resize_rebuild_includes_pending_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "pending before resize\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 120, 26);

    assert!(text.contains("pending before resize"));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.terminal.pending_bytes().is_empty());
    assert!(!active.terminal.parser_dirty());
}

#[test]
fn detached_active_task_bounds_pending_bytes_and_recovers_on_reopen() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_detached_active_task(&mut app, &root, "test");
    let chunk = format!(
        "{}\r\nbounded pending marker\r\n",
        "x".repeat(ACTIVE_TASK_RAW_BUFFER_LIMIT + 1024)
    );
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk,
            },
        ),
    }));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.terminal.pending_bytes().is_empty());
    assert!(active.terminal.parser_dirty());
    assert!(active.terminal.raw_bytes().len() <= ACTIVE_TASK_RAW_BUFFER_LIMIT);

    app.open_or_focus_active_task_output(task_key);
    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("bounded pending marker"));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(active.terminal.pending_bytes().is_empty());
    assert!(!active.terminal.parser_dirty());
}

#[test]
fn live_user_question_answer_sends_to_active_task_channel_without_resume() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    send_rate_limit(&mut app, task_key, "plan", Some(Instant::now()));
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![
            UserQuestionOption {
                label: "Update now".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Skip".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );
    assert!(app.active_tasks[&task_key].rate_limit_started_at.is_none());
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "review".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Choose next.".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Continue".to_owned(),
                        description: String::new(),
                        recommended: true,
                    }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));

    assert!(app.pending_user_question_dialog().is_some());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.try_recv().is_err());
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        1
    );
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed live answer")
        .deadline;
    assert!(
        !app.service_pending_user_question_submission(
            deadline - Duration::from_millis(1),
            &app_tx,
            &log_tx,
        )
        .unwrap()
    );
    assert!(answer_rx.try_recv().is_err());
    assert!(
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Skip");
    assert_eq!(answer.notes, None);
    assert!(app.active_tasks.contains_key(&task_key));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(
        active
            .pending_live_question
            .as_ref()
            .map(|question| question.step_id.as_str()),
        Some("review")
    );
    assert!(active.queued_live_questions.is_empty());
}

#[test]
fn default_footer_omits_harness_when_active_task_has_executor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "test");
    let task_dir = task_root(&root, task_id);
    let metadata_path = task_metadata_path(&task_dir);
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.steps[0].harness = Some(HarnessKind::Codex);
    write_json(&metadata_path, &metadata).unwrap();
    send_step_started(&mut app, task_key, task_id);

    assert_eq!(
        app.footer_field(FooterField::Harness).unwrap(),
        ("Codex".to_owned(), FooterTone::Muted)
    );

    let text = render_to_text(&mut app, 90, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains("running 1"));
    assert_eq!(footer.matches("Codex").count(), 1);
    assert!(footer.contains("Codex loading"));
}

#[test]
fn queued_run_base_comes_from_task_dir_not_tui_base() {
    let (_app_temp, app_root) = temp_root();
    let (_target_temp, target_root) = temp_root();
    let mut app = test_app(app_root);
    let run = queued_recent_task(&target_root, "workflow", OffsetDateTime::UNIX_EPOCH);
    let task_key = app.allocate_task_key();
    app.active_tasks.insert(
        task_key,
        ActiveTask::queued(
            run.metadata.id,
            run.task_dir.clone(),
            run.metadata.workflow_id.clone(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    assert_eq!(
        super::super::scheduler::task_base_from_task_dir(&run.task_dir, run.metadata.id).unwrap(),
        target_root
    );
    app.stop_queued_run(task_key).unwrap();

    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(!app.active_tasks.contains_key(&task_key));
}

#[test]
fn command_palette_displays_truncated_task_titles_but_matches_full_titles() {
    let (_temp, root) = temp_root();
    let recent_tail = "palette hidden recent tail";
    let recent = dashboard_recent_task(
        &root,
        &format!(
            "Implement a very long recent run title that exceeds sixty display columns {recent_tail}"
        ),
        TaskStatus::Completed,
    );
    let waiting_tail = "palette hidden checkpoint tail";
    let mut waiting_metadata = TaskMetadata::new(
        "waiting",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: format!(
                "Implement a very long checkpoint run title that exceeds sixty display columns {waiting_tail}"
            ),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    waiting_metadata.status = TaskStatus::WaitingForUser;
    waiting_metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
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
    record_test_step_executions(&mut waiting_metadata);
    let waiting_store = ArtifactStore::create(&root, &waiting_metadata).unwrap();
    waiting_store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": waiting_metadata.id,
                "step_id": "plan",
                "question": "Continue?",
                "presentation": {"kind": "plan_approval", "plan_step": "plan"},
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    let waiting = RecentTask {
        metadata: waiting_store.read_metadata().unwrap(),
        task_dir: waiting_store.root().to_path_buf(),
    };
    let mut app = test_app(root);
    app.recent_tasks = vec![recent, waiting];

    let recent_entry = app
        .palette_entries(recent_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::RecentTask(_)))
        .expect("recent run entry");
    assert!(recent_entry.label.starts_with("Task: "));
    assert!(recent_entry.label.contains('…'));
    assert!(!recent_entry.label.contains(recent_tail));

    let waiting_entry = app
        .palette_entries(waiting_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("waiting checkpoint entry");
    assert!(waiting_entry.label.starts_with("Plan checkpoint: "));
    assert!(waiting_entry.label.contains('…'));
    assert!(!waiting_entry.label.contains(waiting_tail));

    seed_active_task_tab(&mut app, "active task");
    let active_waiting_entry = app
        .palette_entries(waiting_tail)
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("waiting checkpoint entry");
    assert!(active_waiting_entry.label.starts_with("Plan: "));
    assert!(!active_waiting_entry.label.starts_with("Plan checkpoint: "));
}

#[test]
fn command_palette_matches_and_displays_task_labels() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "labeled run", TaskStatus::Completed);
    run.metadata.labels = vec!["review".to_owned(), "blocked".to_owned()];
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let entry = app
        .palette_entries("#blocked")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::RecentTask(_)))
        .expect("recent run matched by label");

    assert!(entry.label.contains("#review"));
    assert!(entry.label.contains("#blocked"));
}

#[test]
fn confirming_quit_after_abort_cancels_active_tasks_and_waits() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    let queued = queued_recent_task(&root, "queued run", OffsetDateTime::UNIX_EPOCH);
    let queued_key = app.allocate_task_key();
    let queued_task_id = queued.metadata.id;
    let queued_task_dir = queued.task_dir.clone();
    app.active_tasks.insert(
        queued_key,
        ActiveTask::queued(
            queued_task_id,
            queued_task_dir.clone(),
            queued.metadata.workflow_id.clone(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    assert!(!app.request_quit());
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(app.active_tasks.contains_key(&task_key));
    assert!(!app.active_tasks.contains_key(&queued_key));
    assert!(app.pending_quit.is_some());
    assert!(!app.pending_quit_should_exit(Instant::now()));
    let queued_metadata: TaskMetadata = read_json(task_metadata_path(&queued_task_dir)).unwrap();
    assert_eq!(queued_metadata.status, TaskStatus::Stopped);
}

#[test]
fn q_confirmation_with_active_task_aborts_and_waits() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.focus_pane = FocusPane::Main;

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("[!] Confirmation waiting"), "{text}");
    app.handle_key(ctrl_key('d'), &app_tx, &log_tx).unwrap();
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(running_token.is_cancelled());
    assert!(app.pending_quit.is_some());
}

#[test]
fn q_from_non_quit_confirmation_with_active_task_prompts_quit_after_abort() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let running_token = app.active_tasks[&task_key].cancellation_token.clone();
    app.confirmation = Some((
        "Prune idle worktrees?".to_owned(),
        ConfirmAction::PruneIdleWorktrees,
    ));
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);

    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(!running_token.is_cancelled());
    assert!(app.active_tasks.contains_key(&task_key));
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::QuitAfterAbortAllTasks)
    ));
}

#[test]
fn pending_quit_exits_when_last_active_task_finishes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "active task");
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "active task", TaskStatus::Stopped);
    let task_dir = task_root(&root, task_id);
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir.clone());

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(!app.pending_quit_should_exit(Instant::now()));

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Stopped);

    assert!(app.active_tasks.is_empty());
    assert!(app.pending_quit_should_exit(Instant::now()));
}

#[test]
fn confirming_quit_after_abort_stops_waiting_active_tasks_synchronously() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "waiting task", TaskStatus::WaitingForUser);
    let task_dir = task_root(&root, task_id);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "waiting task");
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir.clone());
    active.live_answer_sender = None;

    assert!(!app.request_quit());
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(should_quit);
    assert!(app.active_tasks.is_empty());
    assert!(app.pending_quit.is_none());
    let metadata: TaskMetadata = read_json(task_metadata_path(&task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(matches!(
        app.tab_by_id(tab_id).map(|tab| &tab.kind),
        Some(MainTabKind::Task(run)) if run.task_id == task_id
    ));
}

#[test]
fn abort_confirmation_handles_all_active_task_phases() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let queued = queued_recent_task(&root, "queued abort", OffsetDateTime::UNIX_EPOCH);
    let queued_key = insert_scheduler_task(
        &mut app,
        &queued,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let waiting_id = uuid::Uuid::new_v4();
    write_task_with_id(
        &root,
        waiting_id,
        "waiting abort",
        TaskStatus::WaitingForUser,
    );
    let waiting_dir = task_root(&root, waiting_id);
    let (waiting_key, _) = seed_active_task_tab(&mut app, "waiting abort");
    let waiting_active = app.active_tasks.get_mut(&waiting_key).unwrap();
    waiting_active.task_id = Some(waiting_id);
    waiting_active.task_dir = Some(waiting_dir.clone());
    waiting_active.live_answer_sender = None;
    let (running_key, _) = seed_active_task_tab(&mut app, "running abort");
    let running_token = app.active_tasks[&running_key].cancellation_token.clone();

    for task_key in [queued_key, waiting_key] {
        assert!(
            !app.execute_confirmed(
                ConfirmAction::AbortTask {
                    task_key,
                    suppress_step_failure_dialog_on_finish: false,
                },
                &app_tx,
                &log_tx,
            )
            .unwrap()
        );
        assert!(!app.active_tasks.contains_key(&task_key));
    }
    assert_eq!(
        read_json::<TaskMetadata>(&task_metadata_path(&queued.task_dir))
            .unwrap()
            .status,
        TaskStatus::Stopped
    );
    assert_eq!(
        read_json::<TaskMetadata>(&task_metadata_path(&waiting_dir))
            .unwrap()
            .status,
        TaskStatus::Stopped
    );

    assert!(
        !app.execute_confirmed(
            ConfirmAction::AbortTask {
                task_key: running_key,
                suppress_step_failure_dialog_on_finish: true,
            },
            &app_tx,
            &log_tx,
        )
        .unwrap()
    );
    assert!(running_token.is_cancelled());
    assert!(app.active_tasks.contains_key(&running_key));
    assert!(app.active_tasks[&running_key].suppress_step_failure_dialog_on_finish);
    assert_eq!(app.status_message.as_deref(), Some("abort requested"));

    assert!(
        !app.execute_confirmed(
            ConfirmAction::AbortTask {
                task_key: 999_999,
                suppress_step_failure_dialog_on_finish: false,
            },
            &app_tx,
            &log_tx,
        )
        .unwrap()
    );
    assert_eq!(
        app.error_message.as_deref(),
        Some("task is no longer active")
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
fn closing_active_task_tab_in_split_detaches_and_removes_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "implement-review");
    render_to_text(&mut app, 140, 30);
    app.split_active_pane_right();
    render_to_text(&mut app, 140, 30);
    let run_pane = app.pane_tree.pane_for_tab(tab_id).unwrap();
    app.focus_pane(run_pane);

    app.close_active_tab();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn close_pane_detaches_active_task_without_cancelling() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let (task_key, _) = seed_active_task_tab(&mut app, "implement-review");

    app.close_active_pane();

    let active = app.active_tasks.get(&task_key).unwrap();
    assert!(app.tabs.is_empty());
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    assert!(!active.cancellation_token.is_cancelled());
}

#[test]
fn pending_task_delivery_queue_items_do_not_animate() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "queued redraw", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    app.recent_tasks = vec![run];
    let now = Instant::now();

    assert!(app.active_tasks.is_empty());
    assert_eq!(app.next_animation_redraw_at(now), None);

    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Pending);
    app.refresh_queue();

    assert!(app.active_tasks.is_empty());
    assert_eq!(app.next_animation_redraw_at(now), None);
    app.open_core_tab(MainView::Dashboard);
    assert_eq!(app.next_animation_redraw_at(now), None);
}

#[test]
fn activity_rail_icons_fit_compact_widths_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Git);
    for palette in [app.palette, ThemePalette::high_contrast()] {
        app.palette = palette;
        for (mode, marker, icons) in [
            (IconMode::Ascii, "|", ["E", "G", "B", "A", "C", "S"]),
            (IconMode::Unicode, "▎", ["◫", "⑂", "≡", "▤", "◔", "⚙︎"]),
            (IconMode::Nerd, "▎", ["", "", "", "", "", ""]),
        ] {
            app.icon_mode = mode;
            for width in 1..=3 {
                let mut terminal = Terminal::new(TestBackend::new(width, 7)).unwrap();
                let _guard = super::super::guarded_fs::forbid_io();
                for _ in 0..2 {
                    let frame = terminal
                        .draw(|f| app.render_activity_rail(f, f.area()))
                        .unwrap();
                    for (y, icon) in icons.iter().enumerate() {
                        assert_eq!(super::super::display_width(icon), 1);
                        let active = y == 1;
                        let fg = if active {
                            palette.accent
                        } else {
                            palette.muted
                        };
                        for x in 0..width {
                            let cell = &frame.buffer[(x, y as u16)];
                            let expected = if x == u16::from(width > 1) {
                                *icon
                            } else if x == 0 && active {
                                marker
                            } else {
                                " "
                            };
                            assert_eq!(cell.symbol(), expected);
                            assert_eq!(cell.bg, Color::Reset);
                            assert!(cell.modifier.is_empty());
                            if expected != " " {
                                assert_eq!(cell.fg, fg);
                            }
                        }
                    }
                }
            }
        }
    }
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

#[test]
fn activity_rail_click_opens_and_highlights_main_view() {
    for (item, view) in [
        (ActivityRailItem::ArchivedTasks, MainView::ArchivedTasks),
        (ActivityRailItem::Charts, MainView::Charts),
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.reveal_side_panel(SidePanel::Git);
        render_to_text(&mut app, 100, 20);
        let hit = app
            .layout
            .activity_rail_hits
            .iter()
            .find(|hit| hit.item == item)
            .unwrap()
            .clone();

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            app.layout.activity_rail.unwrap().x,
            hit.y,
        ));

        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Core(actual)) if *actual == view
        ));
        assert_eq!(app.focus_pane, FocusPane::Main, "{item:?}");
        assert!(app.side_panel_visible);
        assert_eq!(app.active_side_panel, SidePanel::Git);

        let buffer = render_to_buffer(&mut app, 100, 20);
        assert!(activity_rail_item_is_active(&app, &buffer, item));
        assert!(!activity_rail_item_is_active(
            &app,
            &buffer,
            ActivityRailItem::Settings
        ));
    }
}

#[test]
fn activity_rail_same_visible_side_panel_click_toggles_visibility() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Explorer);

    click_activity_rail_item(&mut app, ActivityRailItem::Explorer);

    assert!(!app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Main);

    click_activity_rail_item(&mut app, ActivityRailItem::Explorer);

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
    assert_eq!(app.active_side_panel, SidePanel::Explorer);
    assert_eq!(app.focus_pane, FocusPane::Side);
}

#[test]
fn activity_rail_different_visible_side_panel_click_switches_panels() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.reveal_side_panel(SidePanel::Explorer);

    click_activity_rail_item(&mut app, ActivityRailItem::Git);

    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Side);
}

#[test]
fn activity_rail_same_panel_click_hides_with_main_focus_highlight() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.reveal_side_panel(SidePanel::Git);
    app.focus_pane = FocusPane::Main;

    let buffer = render_to_buffer(&mut app, 100, 20);
    assert!(activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Settings
    ));
    assert!(!activity_rail_item_is_active(
        &app,
        &buffer,
        ActivityRailItem::Git
    ));

    click_activity_rail_item(&mut app, ActivityRailItem::Git);

    assert!(!app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Settings))
    ));
}

#[test]
fn split_panes_limit_agent_progress_hits_to_workflow_task_tabs() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    let (_temp, root) = temp_root();
    let (mut app, _tx, _log) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
    let (key, task_id) = seed_detached_active_task(&mut app, &root, "implement");
    {
        let progress = &mut app.active_tasks.get_mut(&key).unwrap().progress;
        progress.apply(Update::Context(Some(Context {
            used: 42,
            capacity: Some(100),
        })));
        progress.apply(Update::Checklist(vec![Entry {
            status: Status::Active,
            text: "Workflow step".into(),
        }]));
    }
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let chat_id = app.active_pane_tab_id().unwrap();
    app.codex_session_tab_mut_by_id(chat_id)
        .unwrap()
        .progress
        .apply(Update::Checklist(vec![Entry {
            status: Status::Active,
            text: "Chat step".into(),
        }]));
    app.codex_session_tab_mut_by_id(chat_id)
        .unwrap()
        .progress
        .context = Some(Context {
        used: 42,
        capacity: Some(100),
    });
    render_to_text(&mut app, 220, 45);
    app.split_active_pane_right();
    let chat_pane_id = app.active_pane_id;
    render_to_text(&mut app, 220, 45);
    let other_pane_id = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id != chat_pane_id)
        .unwrap()
        .id;
    app.focus_pane(other_pane_id);
    let workflow_tab_id = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(task_id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(workflow_tab_id);
    app.activate_tab_by_id(workflow_tab_id);
    for width in [220, 140] {
        let buffer = render_to_buffer(&mut app, width, 45);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Workflow step"), "{text}");
        assert!(text.contains("Chat step"), "{text}");
        assert!(
            app.layout
                .progress_hits
                .iter()
                .all(|(_, owner)| *owner == workflow_tab_id),
            "{:?}",
            app.layout.progress_hits
        );
        assert!(
            app.layout
                .progress_hits
                .iter()
                .any(|(_, owner)| *owner == workflow_tab_id)
        );
    }
    assert!(
        app.palette_entries("progress")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    app.focus_pane(chat_pane_id);
    let buffer = render_to_buffer(&mut app, 220, 45);
    assert_eq!(app.active_pane_tab_id(), Some(chat_id));
    assert!(
        !app.palette_entries("progress")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    assert!(
        app.layout
            .progress_hits
            .iter()
            .all(|(_, owner)| *owner == workflow_tab_id)
    );
    let chat_area = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == chat_pane_id)
        .unwrap()
        .area;
    let (chat_progress_x, chat_progress_y) =
        text_position_in_area(&buffer, chat_area, "Chat step").expect("chat progress line");
    app.focus_pane = FocusPane::Composer;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        chat_progress_x,
        chat_progress_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.progress_dialog.is_none());
    let area = app.layout.composer.unwrap();
    let (context_x, context_y) =
        text_position_in_row(&buffer, "Ctx 42%", area.y).expect("chat context in composer header");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        context_x,
        context_y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(app.progress_dialog.is_none());
    let workflow_hit = app
        .layout
        .progress_hits
        .iter()
        .find_map(|(hit, owner)| (*owner == workflow_tab_id).then_some(*hit))
        .expect("workflow progress hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        workflow_hit.x,
        workflow_hit.y,
    ));
    assert_eq!(app.progress_dialog, Some((workflow_tab_id, 0)));
    assert!(render_to_text(&mut app, 220, 45).contains("Agent Progress"));
}
